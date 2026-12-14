use crate::{
    asr_engine::clean_asr_text,
    auth::{AuthCredential, GOOGLE_LIVE_WS_URL, OPENAI_LIVE_WS_URL},
    config::RikuganConfig,
    elapsed_ms,
};
use anyhow::{Context, Result, anyhow, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use std::{
    collections::{HashSet, VecDeque},
    time::{Duration, Instant},
};
use tokio::sync::{mpsc, oneshot};
use tokio_tungstenite::{
    connect_async,
    tungstenite::{
        Message,
        client::IntoClientRequest,
        http::{HeaderName, HeaderValue},
    },
};
use tokio_util::task::AbortOnDropHandle;

/// Proactive idle close duration (well below Gemini Live's 120s WS 1008 timeout).
pub const DEFAULT_WS_IDLE_CLOSE: Duration = Duration::from_secs(20);
const PCM_BATCH_SAMPLES: usize = 1600; // 100ms at 16 kHz = 3,200 bytes PCM16
const WS_WRITE_TIMEOUT: Duration = Duration::from_secs(2);
const WS_CLOSE_TIMEOUT: Duration = Duration::from_secs(1);
const TURN_FINAL_WAIT: Duration = Duration::from_millis(950);

/// Converts normalized Float32 PCM (`[-1.0, 1.0]`) to signed 16-bit little-endian bytes.
pub fn pcm_f32_to_i16_le_bytes(samples: &[f32]) -> Vec<u8> {
    let mut out = Vec::with_capacity(samples.len() * 2);
    for x in samples {
        let s = (x.clamp(-1.0, 1.0) * 32767.0) as i16;
        out.extend_from_slice(&s.to_le_bytes());
    }
    out
}

/// Linear-interpolation 16 kHz → 24 kHz resampler (exact 3:2 ratio) for OpenAI Realtime PCM16.
pub fn resample_16k_to_24k(samples: &[f32]) -> Vec<f32> {
    if samples.is_empty() {
        return Vec::new();
    }
    let out_len = (samples.len() * 3).div_ceil(2);
    let mut out = Vec::with_capacity(out_len);
    for i in 0..out_len {
        let pos = (i as f64) * (2.0 / 3.0);
        let idx = pos.floor() as usize;
        let frac = (pos - idx as f64) as f32;
        let s0 = samples[idx.min(samples.len() - 1)];
        let s1 = samples[(idx + 1).min(samples.len() - 1)];
        out.push(s0 + (s1 - s0) * frac);
    }
    out
}

/// Reconciles incremental or cumulative provider transcripts without duplicating prefixes.
pub fn reconcile_transcript(prev: &str, incoming: &str) -> String {
    let p = prev.trim();
    let inc = incoming.trim();
    if inc.is_empty() {
        return p.to_owned();
    }
    if p.is_empty() {
        return inc.to_owned();
    }
    let p_low = p.to_ascii_lowercase();
    let inc_low = inc.to_ascii_lowercase();
    if inc_low.starts_with(&p_low) {
        return inc.to_owned();
    }
    if p_low.ends_with(&inc_low) {
        return p.to_owned();
    }
    // Check suffix-prefix word overlap (e.g., cumulative sliding window)
    let p_words: Vec<&str> = p.split_whitespace().collect();
    let inc_words: Vec<&str> = inc.split_whitespace().collect();
    let max_ov = p_words.len().min(inc_words.len());
    for ov in (1..=max_ov).rev() {
        let suffix_matches = p_words[p_words.len() - ov..]
            .iter()
            .zip(&inc_words[..ov])
            .all(|(a, b)| a.eq_ignore_ascii_case(b));
        if suffix_matches {
            let mut merged = p.to_owned();
            for w in &inc_words[ov..] {
                merged.push(' ');
                merged.push_str(w);
            }
            return merged;
        }
    }
    format!("{p} {inc}")
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LiveSttEvent {
    Interim(String),
    Final {
        text: String,
        item_id: Option<String>,
    },
    Committed {
        item_id: String,
    },
    GoAway(Option<String>),
    Error(String),
}

#[derive(Clone, Debug)]
pub struct LiveTurnTranscript {
    pub text: String,
    pub backend: String,
    pub decode_ms: f64,
}

#[derive(Clone)]
pub enum LiveSttProvider {
    Gemini {
        auth: AuthCredential,
        model: String,
        ws_url: String,
        language: String,
    },
    OpenAI {
        auth: AuthCredential,
        model: String,
        ws_url: String,
        language: String,
    },
}

impl LiveSttProvider {
    pub fn from_config(cfg: &RikuganConfig) -> Option<Self> {
        match cfg.asr_backend.as_str() {
            "gemini-live" if cfg.google_auth.is_valid() => Some(Self::Gemini {
                auth: cfg.google_auth.clone(),
                model: cfg.live_transcribe_model.clone(),
                ws_url: cfg
                    .live_ws_url
                    .clone()
                    .unwrap_or_else(|| GOOGLE_LIVE_WS_URL.to_owned()),
                language: cfg.asr_language.clone(),
            }),
            "openai-live" if cfg.openai_auth.is_valid() => Some(Self::OpenAI {
                auth: cfg.openai_auth.clone(),
                model: crate::config::OPENAI_LIVE_TRANSCRIBE.to_owned(),
                ws_url: cfg
                    .live_ws_url
                    .clone()
                    .unwrap_or_else(|| OPENAI_LIVE_WS_URL.to_owned()),
                language: cfg.asr_language.clone(),
            }),
            _ => None,
        }
    }

    pub fn backend_label(&self) -> String {
        match self {
            Self::Gemini { model, .. } => format!("gemini-live:{model}"),
            Self::OpenAI { model, .. } => format!("openai-live:{model}"),
        }
    }

    fn auth_and_url(&self) -> (&AuthCredential, &str) {
        match self {
            Self::Gemini { auth, ws_url, .. } | Self::OpenAI { auth, ws_url, .. } => (auth, ws_url),
        }
    }

    pub fn redact(&self, text: &str) -> String {
        self.auth_and_url().0.redact_text(text)
    }

    pub fn setup_message(&self) -> Value {
        match self {
            Self::Gemini { model, .. } => {
                let full_model = if model.starts_with("models/") {
                    model.clone()
                } else {
                    format!("models/{model}")
                };
                // Use VERBATIM mode so finalized utterances are preserved across turns without
                // SMART-mode cumulative session rewriting.
                json!({
                    "setup": {
                        "model": full_model,
                        "generationConfig": { "responseModalities": ["TEXT"] },
                        "inputAudioTranscription": { "mode": "verbatim" }
                    }
                })
            }
            Self::OpenAI {
                model, language, ..
            } => {
                let mut tr = json!({ "model": model });
                if language != "auto" && !language.is_empty() {
                    tr["language"] = json!(language);
                }
                json!({
                    "type": "session.update",
                    "session": {
                        "type": "transcription",
                        "audio": {
                            "input": {
                                "format": { "type": "audio/pcm", "rate": 24000 },
                                "transcription": tr,
                                "turn_detection": null
                            }
                        }
                    }
                })
            }
        }
    }

    fn audio_message(&self, samples_16k: &[f32]) -> Value {
        match self {
            Self::Gemini { .. } => {
                let data = STANDARD.encode(pcm_f32_to_i16_le_bytes(samples_16k));
                json!({
                    "realtimeInput": {
                        "audio": {
                            "mimeType": "audio/pcm;rate=16000",
                            "data": data
                        }
                    }
                })
            }
            Self::OpenAI { .. } => {
                let resampled = resample_16k_to_24k(samples_16k);
                let data = STANDARD.encode(pcm_f32_to_i16_le_bytes(&resampled));
                json!({
                    "type": "input_audio_buffer.append",
                    "audio": data
                })
            }
        }
    }

    fn end_turn_message(&self) -> Value {
        match self {
            Self::Gemini { .. } => json!({
                "realtimeInput": { "audioStreamEnd": true }
            }),
            Self::OpenAI { .. } => json!({
                "type": "input_audio_buffer.commit"
            }),
        }
    }

    fn clear_buffer_message(&self) -> Value {
        match self {
            Self::Gemini { .. } => json!({
                "realtimeInput": { "audioStreamEnd": true }
            }),
            Self::OpenAI { .. } => json!({
                "type": "input_audio_buffer.clear"
            }),
        }
    }
}

/// Parses a Gemini Live (`BidiGenerateContent`) server JSON payload into a streaming STT event.
pub fn parse_gemini_live_event(v: &Value) -> Option<LiveSttEvent> {
    if let Some(err) = v.get("error") {
        let msg = err
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or("Gemini Live server error");
        return Some(LiveSttEvent::Error(msg.to_owned()));
    }
    if let Some(go_away) = v.get("goAway") {
        let left = go_away
            .get("timeLeft")
            .and_then(Value::as_str)
            .map(ToOwned::to_owned);
        return Some(LiveSttEvent::GoAway(left));
    }
    let sc = v.get("serverContent")?;
    if let Some(text) = sc
        .get("inputTranscription")
        .and_then(|t| t.get("text"))
        .and_then(Value::as_str)
    {
        let clean = clean_asr_text(text);
        if !clean.is_empty() {
            return Some(LiveSttEvent::Final {
                text: clean,
                item_id: None,
            });
        }
    }
    if let Some(text) = sc
        .get("interimInputTranscription")
        .and_then(|t| t.get("text"))
        .and_then(Value::as_str)
    {
        let clean = clean_asr_text(text);
        if !clean.is_empty() {
            return Some(LiveSttEvent::Interim(clean));
        }
    }
    None
}

/// Parses an OpenAI Realtime transcription server JSON payload into a streaming STT event.
pub fn parse_openai_live_event(v: &Value) -> Option<LiveSttEvent> {
    match v.get("type").and_then(Value::as_str)? {
        "input_audio_buffer.committed" => {
            let id = v.get("item_id").and_then(Value::as_str)?.to_owned();
            Some(LiveSttEvent::Committed { item_id: id })
        }
        "conversation.item.input_audio_transcription.delta" => {
            let clean = clean_asr_text(v.get("delta").and_then(Value::as_str).unwrap_or_default());
            (!clean.is_empty()).then_some(LiveSttEvent::Interim(clean))
        }
        "conversation.item.input_audio_transcription.completed" => {
            let clean = clean_asr_text(
                v.get("transcript")
                    .and_then(Value::as_str)
                    .unwrap_or_default(),
            );
            let item_id = v
                .get("item_id")
                .and_then(Value::as_str)
                .map(ToOwned::to_owned);
            (!clean.is_empty()).then_some(LiveSttEvent::Final {
                text: clean,
                item_id,
            })
        }
        "error" => {
            let msg = v
                .get("error")
                .and_then(|e| e.get("message"))
                .and_then(Value::as_str)
                .unwrap_or("OpenAI Realtime error");
            Some(LiveSttEvent::Error(msg.to_owned()))
        }
        _ => None,
    }
}

fn decode_ws_json(msg: Message) -> Option<Value> {
    match msg {
        Message::Text(t) => serde_json::from_str(&t).ok(),
        Message::Binary(b) => serde_json::from_slice(&b).ok(),
        _ => None,
    }
}

fn build_ws_request(
    auth: &AuthCredential,
    base_ws_url: &str,
) -> Result<tokio_tungstenite::tungstenite::http::Request<()>> {
    let (url, headers) = auth.ws_url_and_headers(base_ws_url)?;
    let mut req = url.into_client_request()?;
    for (k, v) in headers {
        let name = HeaderName::from_bytes(k.as_bytes())?;
        let mut val = HeaderValue::from_str(&v)?;
        if k.eq_ignore_ascii_case("authorization") || k.eq_ignore_ascii_case("x-goog-api-key") {
            val.set_sensitive(true);
        }
        req.headers_mut().insert(name, val);
    }
    Ok(req)
}

async fn send_ws_text(stream: &mut WsStream, text: String) -> Result<()> {
    tokio::time::timeout(WS_WRITE_TIMEOUT, stream.send(Message::Text(text.into())))
        .await
        .context("WebSocket write timeout")??;
    Ok(())
}

async fn close_ws_bounded(mut stream: WsStream) {
    let _ = tokio::time::timeout(WS_CLOSE_TIMEOUT, stream.close(None)).await;
}

struct AudioCmd {
    turn_id: u64,
    speaker: String,
    samples: Vec<f32>,
}

enum CtrlCmd {
    MarkIncomplete(u64),
    EndOfTurn {
        turn_id: u64,
        tail_samples: Vec<f32>,
        reply: oneshot::Sender<Option<LiveTurnTranscript>>,
    },
    DiscardTurn(u64),
    Reset,
}

#[derive(Clone, Debug)]
pub struct LiveInterimUpdate {
    pub turn_id: u64,
    pub speaker: String,
    pub text: String,
}

/// Cloneable command client separating reliable control signals (`EndOfTurn`, `DiscardTurn`)
/// from bounded audio transport so audio backpressure never blocks turn finalization.
#[derive(Clone)]
pub struct LiveSttClient {
    audio_tx: mpsc::Sender<AudioCmd>,
    ctrl_tx: mpsc::UnboundedSender<CtrlCmd>,
}

impl LiveSttClient {
    /// Streams newly buffered 16 kHz Float32 samples for `turn_id`.
    /// If the bounded audio channel is full, marks `turn_id` incomplete on the reliable control
    /// channel so the turn falls back to unary ASR using the complete VAD audio buffer.
    pub fn push_audio(&self, turn_id: u64, speaker: &str, samples: &[f32]) {
        if samples.is_empty() {
            return;
        }
        let cmd = AudioCmd {
            turn_id,
            speaker: speaker.to_owned(),
            samples: samples.to_vec(),
        };
        if self.audio_tx.try_send(cmd).is_err() {
            let _ = self.ctrl_tx.send(CtrlCmd::MarkIncomplete(turn_id));
        }
    }

    /// Signals VAD end-of-turn directly at the VAD boundary and returns a per-turn oneshot
    /// receiver bound exclusively to `turn_id`.
    pub fn end_turn(
        &self,
        turn_id: u64,
        tail_samples: Vec<f32>,
    ) -> oneshot::Receiver<Option<LiveTurnTranscript>> {
        let (tx, rx) = oneshot::channel();
        if self
            .ctrl_tx
            .send(CtrlCmd::EndOfTurn {
                turn_id,
                tail_samples,
                reply: tx,
            })
            .is_err()
        {
            // Worker already exited; dropped sender resolves receiver immediately as Err -> None.
        }
        rx
    }

    /// Convenience helper combining `end_turn` + an absolute end-to-end deadline.
    pub async fn finish_turn(&self, turn_id: u64, wait: Duration) -> Option<LiveTurnTranscript> {
        let rx = self.end_turn(turn_id, Vec::new());
        tokio::time::timeout(wait, rx)
            .await
            .ok()
            .and_then(Result::ok)
            .flatten()
    }

    pub fn discard_turn(&self, turn_id: u64) {
        let _ = self.ctrl_tx.send(CtrlCmd::DiscardTurn(turn_id));
    }

    pub fn reset(&self) {
        let _ = self.ctrl_tx.send(CtrlCmd::Reset);
    }
}

/// Persistent non-blocking Live WebSocket STT session with per-turn ownership,
/// lazy connect with exponential backoff, 20s idle close, and graceful `GoAway` rollover.
pub struct LiveSttHandle {
    client: LiveSttClient,
    pub interim_rx: mpsc::UnboundedReceiver<LiveInterimUpdate>,
    _worker: AbortOnDropHandle<()>,
}

impl LiveSttHandle {
    pub fn spawn(provider: LiveSttProvider, idle_close: Duration) -> Self {
        let (audio_tx, audio_rx) = mpsc::channel(64);
        let (ctrl_tx, ctrl_rx) = mpsc::unbounded_channel();
        let (interim_tx, interim_rx) = mpsc::unbounded_channel();
        let worker = AbortOnDropHandle::new(tokio::spawn(run_worker(
            provider, idle_close, audio_rx, ctrl_rx, interim_tx,
        )));
        Self {
            client: LiveSttClient { audio_tx, ctrl_tx },
            interim_rx,
            _worker: worker,
        }
    }

    pub fn client(&self) -> LiveSttClient {
        self.client.clone()
    }

    pub fn push_audio(&self, turn_id: u64, speaker: &str, samples: &[f32]) {
        self.client.push_audio(turn_id, speaker, samples);
    }

    pub fn end_turn(
        &self,
        turn_id: u64,
        tail_samples: Vec<f32>,
    ) -> oneshot::Receiver<Option<LiveTurnTranscript>> {
        self.client.end_turn(turn_id, tail_samples)
    }

    pub async fn finish_turn(&self, turn_id: u64, wait: Duration) -> Option<LiveTurnTranscript> {
        self.client.finish_turn(turn_id, wait).await
    }

    pub fn discard_turn(&self, turn_id: u64) {
        self.client.discard_turn(turn_id);
    }

    pub fn reset(&self) {
        self.client.reset();
    }
}

type WsStream =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

async fn connect_provider(provider: &LiveSttProvider) -> Result<WsStream> {
    let (auth, ws_url) = provider.auth_and_url();
    let req = build_ws_request(auth, ws_url)?;
    let (mut ws, _) = tokio::time::timeout(Duration::from_secs(5), connect_async(req))
        .await
        .context("Live STT WebSocket connect timeout")?
        .map_err(|e| anyhow!("{}", auth.redact_text(&e.to_string())))?;
    let setup = provider.setup_message().to_string();
    send_ws_text(&mut ws, setup).await?;

    let setup_wait = tokio::time::timeout(Duration::from_secs(6), async {
        while let Some(msg) = ws.next().await {
            let msg = msg.map_err(|e| anyhow!("{}", auth.redact_text(&e.to_string())))?;
            if let Some(v) = decode_ws_json(msg) {
                match provider {
                    LiveSttProvider::Gemini { .. } => {
                        if v.get("setupComplete").is_some() {
                            return Ok::<(), anyhow::Error>(());
                        }
                        if let Some(LiveSttEvent::Error(e)) = parse_gemini_live_event(&v) {
                            return Err(anyhow!("Gemini Live setup failed: {e}"));
                        }
                    }
                    LiveSttProvider::OpenAI { .. } => {
                        let ty = v.get("type").and_then(Value::as_str).unwrap_or_default();
                        if matches!(ty, "session.updated" | "transcription_session.updated") {
                            return Ok::<(), anyhow::Error>(());
                        }
                        if let Some(LiveSttEvent::Error(e)) = parse_openai_live_event(&v) {
                            return Err(anyhow!("OpenAI Realtime setup failed: {e}"));
                        }
                    }
                }
            }
        }
        Err(anyhow!("WebSocket closed before setup acknowledgment"))
    })
    .await
    .context("Live STT setup timeout")?;
    setup_wait?;
    Ok(ws)
}

struct PendingTurn {
    turn_id: u64,
    started: Instant,
    audio_complete: bool,
    accumulated: String,
    openai_item_id: Option<String>,
    reply: oneshot::Sender<Option<LiveTurnTranscript>>,
}

fn fail_all_pending(pending: &mut VecDeque<PendingTurn>) {
    while let Some(turn) = pending.pop_front() {
        let _ = turn.reply.send(None);
    }
}

async fn run_worker(
    provider: LiveSttProvider,
    idle_close: Duration,
    mut audio_rx: mpsc::Receiver<AudioCmd>,
    mut ctrl_rx: mpsc::UnboundedReceiver<CtrlCmd>,
    interim_tx: mpsc::UnboundedSender<LiveInterimUpdate>,
) {
    let backend = provider.backend_label();
    let mut ws: Option<WsStream> = None;
    let mut pcm_batch: Vec<f32> = Vec::with_capacity(PCM_BATCH_SAMPLES * 2);
    let mut staged_audio: VecDeque<AudioCmd> = VecDeque::new();
    let mut active_turn_id: Option<u64> = None;
    let mut active_speaker = String::from("Interviewer");
    let mut active_audio_complete = true;
    let mut active_interim = String::new();
    let mut active_finalized = String::new();
    let mut incomplete_turns: HashSet<u64> = HashSet::new();
    let mut pending_turns: VecDeque<PendingTurn> = VecDeque::new();
    let mut last_activity = Instant::now();
    let mut go_away_pending = false;
    let mut connect_failures: u32 = 0;
    let mut next_connect_allowed = Instant::now();

    let mut tick = tokio::time::interval(Duration::from_millis(80));

    loop {
        // Flush queued audio strictly for the current turn (never preempt an unfinalized turn
        // with a newer turn's audio before EndOfTurn/DiscardTurn runs).
        if let Some(stream) = ws.as_mut()
            && staged_audio
                .front()
                .is_some_and(|a| active_turn_id.is_none() || active_turn_id == Some(a.turn_id))
            && let Some(aud) = staged_audio.pop_front()
        {
            last_activity = Instant::now();
            if active_turn_id != Some(aud.turn_id) {
                active_turn_id = Some(aud.turn_id);
                active_speaker = aud.speaker;
                active_audio_complete = !incomplete_turns.contains(&aud.turn_id);
                active_interim.clear();
                active_finalized.clear();
                pcm_batch.clear();
            }
            if active_audio_complete {
                pcm_batch.extend_from_slice(&aud.samples);
                let mut failed = false;
                while pcm_batch.len() >= PCM_BATCH_SAMPLES {
                    let chunk: Vec<f32> = pcm_batch.drain(..PCM_BATCH_SAMPLES).collect();
                    if send_ws_text(stream, provider.audio_message(&chunk).to_string())
                        .await
                        .is_err()
                    {
                        failed = true;
                        break;
                    }
                }
                if failed {
                    active_audio_complete = false;
                    incomplete_turns.insert(aud.turn_id);
                    pcm_batch.clear();
                    if let Some(s) = ws.take() {
                        close_ws_bounded(s).await;
                    }
                    fail_all_pending(&mut pending_turns);
                }
            }
            continue;
        }

        if let Some(stream) = ws.as_mut() {
            tokio::select! {
                biased;
                ctrl = ctrl_rx.recv() => {
                    let Some(ctrl) = ctrl else { break };
                    match ctrl {
                        CtrlCmd::MarkIncomplete(tid) => {
                            incomplete_turns.insert(tid);
                            if active_turn_id == Some(tid) {
                                active_audio_complete = false;
                            }
                            for p in &mut pending_turns {
                                if p.turn_id == tid {
                                    p.audio_complete = false;
                                }
                            }
                        }
                        CtrlCmd::EndOfTurn { turn_id, tail_samples, reply } => {
                            last_activity = Instant::now();
                            while let Ok(aud) = audio_rx.try_recv() {
                                staged_audio.push_back(aud);
                            }
                            // Pull ONLY audio chunks belonging to `turn_id`; keep future turns queued intact.
                            let mut remaining = VecDeque::with_capacity(staged_audio.len());
                            while let Some(aud) = staged_audio.pop_front() {
                                if aud.turn_id == turn_id {
                                    if active_turn_id != Some(turn_id) {
                                        active_turn_id = Some(turn_id);
                                        active_speaker = aud.speaker;
                                        active_audio_complete = !incomplete_turns.contains(&turn_id);
                                        active_interim.clear();
                                        active_finalized.clear();
                                        pcm_batch.clear();
                                    }
                                    pcm_batch.extend_from_slice(&aud.samples);
                                } else {
                                    remaining.push_back(aud);
                                }
                            }
                            staged_audio = remaining;
                            if active_turn_id != Some(turn_id) && !tail_samples.is_empty() {
                                active_turn_id = Some(turn_id);
                                active_audio_complete = !incomplete_turns.contains(&turn_id);
                                active_interim.clear();
                                active_finalized.clear();
                                pcm_batch.clear();
                            }
                            if active_turn_id == Some(turn_id) {
                                pcm_batch.extend_from_slice(&tail_samples);
                            }
                            let is_complete = active_turn_id == Some(turn_id)
                                && active_audio_complete
                                && !incomplete_turns.remove(&turn_id);
                            if !is_complete {
                                if active_turn_id == Some(turn_id) {
                                    active_turn_id = None;
                                    active_interim.clear();
                                    active_finalized.clear();
                                    pcm_batch.clear();
                                    if send_ws_text(stream, provider.clear_buffer_message().to_string()).await.is_err()
                                        && let Some(s) = ws.take()
                                    {
                                        close_ws_bounded(s).await;
                                        fail_all_pending(&mut pending_turns);
                                    }
                                }
                                let _ = reply.send(None);
                                continue;
                            }
                            let mut send_failed = false;
                            while pcm_batch.len() >= PCM_BATCH_SAMPLES {
                                let chunk: Vec<f32> = pcm_batch.drain(..PCM_BATCH_SAMPLES).collect();
                                if send_ws_text(stream, provider.audio_message(&chunk).to_string()).await.is_err() {
                                    send_failed = true;
                                    break;
                                }
                            }
                            if !send_failed && !pcm_batch.is_empty() {
                                let chunk = std::mem::take(&mut pcm_batch);
                                if send_ws_text(stream, provider.audio_message(&chunk).to_string()).await.is_err() {
                                    send_failed = true;
                                }
                            }
                            if !send_failed
                                && send_ws_text(stream, provider.end_turn_message().to_string()).await.is_err()
                            {
                                send_failed = true;
                            }
                            let accumulated = std::mem::take(&mut active_finalized);
                            active_interim.clear();
                            active_turn_id = None;
                            active_audio_complete = true;
                            if send_failed {
                                if let Some(s) = ws.take() {
                                    close_ws_bounded(s).await;
                                }
                                let _ = reply.send(None);
                                fail_all_pending(&mut pending_turns);
                                continue;
                            }
                            pending_turns.push_back(PendingTurn {
                                turn_id,
                                started: Instant::now(),
                                audio_complete: true,
                                accumulated,
                                openai_item_id: None,
                                reply,
                            });
                        }
                        CtrlCmd::DiscardTurn(tid) => {
                            incomplete_turns.remove(&tid);
                            staged_audio.retain(|a| a.turn_id != tid);
                            if active_turn_id == Some(tid) {
                                active_turn_id = None;
                                active_audio_complete = true;
                                active_interim.clear();
                                active_finalized.clear();
                                pcm_batch.clear();
                                if send_ws_text(stream, provider.clear_buffer_message().to_string()).await.is_err()
                                    && let Some(s) = ws.take()
                                {
                                    close_ws_bounded(s).await;
                                    fail_all_pending(&mut pending_turns);
                                }
                            }
                        }
                        CtrlCmd::Reset => {
                            active_turn_id = None;
                            active_audio_complete = true;
                            active_interim.clear();
                            active_finalized.clear();
                            pcm_batch.clear();
                            staged_audio.clear();
                            incomplete_turns.clear();
                            fail_all_pending(&mut pending_turns);
                        }
                    }
                }
                aud = audio_rx.recv() => {
                    let Some(aud) = aud else { break };
                    staged_audio.push_back(aud);
                }
                msg = stream.next() => {
                    match msg {
                        Some(Ok(Message::Ping(p))) => {
                            let _ = tokio::time::timeout(WS_WRITE_TIMEOUT, stream.send(Message::Pong(p))).await;
                        }
                        Some(Ok(m)) => {
                            if let Some(v) = decode_ws_json(m) {
                                let ev = match &provider {
                                    LiveSttProvider::Gemini { .. } => parse_gemini_live_event(&v),
                                    LiveSttProvider::OpenAI { .. } => parse_openai_live_event(&v),
                                };
                                match ev {
                                    Some(LiveSttEvent::Committed { item_id }) => {
                                        last_activity = Instant::now();
                                        if let Some(p) = pending_turns.iter_mut().find(|p| p.openai_item_id.is_none()) {
                                            p.openai_item_id = Some(item_id);
                                        }
                                    }
                                    Some(LiveSttEvent::Interim(text)) => {
                                        last_activity = Instant::now();
                                        if let Some(tid) = active_turn_id {
                                            active_interim = if matches!(&provider, LiveSttProvider::OpenAI { .. }) {
                                                reconcile_transcript(&active_interim, &text)
                                            } else {
                                                text
                                            };
                                            let combined = reconcile_transcript(&active_finalized, &active_interim);
                                            let _ = interim_tx.send(LiveInterimUpdate {
                                                turn_id: tid,
                                                speaker: active_speaker.clone(),
                                                text: combined,
                                            });
                                        }
                                    }
                                    Some(LiveSttEvent::Final { text, item_id }) => {
                                        last_activity = Instant::now();
                                        // Strict item_id correlation for OpenAI: discard unmatched/expired completions
                                        let matched_idx = if let Some(id) = item_id.as_deref() {
                                            pending_turns
                                                .iter()
                                                .position(|p| p.openai_item_id.as_deref() == Some(id))
                                        } else {
                                            (!pending_turns.is_empty()).then_some(0)
                                        };
                                        if let Some(idx) = matched_idx
                                            && let Some(turn) = pending_turns.remove(idx)
                                        {
                                            let merged = reconcile_transcript(&turn.accumulated, &text);
                                            let res = (turn.audio_complete && !merged.is_empty()).then(|| {
                                                LiveTurnTranscript {
                                                    text: merged,
                                                    backend: backend.clone(),
                                                    decode_ms: elapsed_ms(turn.started),
                                                }
                                            });
                                            let _ = turn.reply.send(res);
                                            if go_away_pending && active_turn_id.is_none() && pending_turns.is_empty()
                                                && let Some(s) = ws.take()
                                            {
                                                close_ws_bounded(s).await;
                                                go_away_pending = false;
                                            }
                                        } else if item_id.is_none()
                                            && let Some(tid) = active_turn_id
                                        {
                                            active_finalized = reconcile_transcript(&active_finalized, &text);
                                            active_interim.clear();
                                            let _ = interim_tx.send(LiveInterimUpdate {
                                                turn_id: tid,
                                                speaker: active_speaker.clone(),
                                                text: active_finalized.clone(),
                                            });
                                        }
                                    }
                                    Some(LiveSttEvent::GoAway(_)) => {
                                        go_away_pending = true;
                                        if active_turn_id.is_none() && pending_turns.is_empty()
                                            && let Some(s) = ws.take()
                                        {
                                            close_ws_bounded(s).await;
                                            go_away_pending = false;
                                        }
                                    }
                                    Some(LiveSttEvent::Error(e)) => {
                                        eprintln!("Live STT server error: {}", provider.redact(&e));
                                        if let Some(tid) = active_turn_id {
                                            active_audio_complete = false;
                                            incomplete_turns.insert(tid);
                                        }
                                        if let Some(s) = ws.take() {
                                            close_ws_bounded(s).await;
                                        }
                                        fail_all_pending(&mut pending_turns);
                                    }
                                    None => {}
                                }
                            }
                        }
                        Some(Err(e)) => {
                            eprintln!(
                                "Live STT WebSocket disconnected ({}); falling back cleanly",
                                provider.redact(&e.to_string())
                            );
                            if let Some(tid) = active_turn_id {
                                active_audio_complete = false;
                                incomplete_turns.insert(tid);
                            }
                            ws = None;
                            fail_all_pending(&mut pending_turns);
                        }
                        None => {
                            if let Some(tid) = active_turn_id {
                                active_audio_complete = false;
                                incomplete_turns.insert(tid);
                            }
                            ws = None;
                            fail_all_pending(&mut pending_turns);
                        }
                    }
                }
                _ = tick.tick() => {
                    while let Some(front) = pending_turns.front() {
                        if front.started.elapsed() < TURN_FINAL_WAIT {
                            break;
                        }
                        if let Some(turn) = pending_turns.pop_front() {
                            // Never return unfinalized partial text on timeout; fall back cleanly to unary VAD audio.
                            let _ = turn.reply.send(None);
                        }
                    }
                    if active_turn_id.is_none()
                        && pending_turns.is_empty()
                        && staged_audio.is_empty()
                        && last_activity.elapsed() >= idle_close
                        && let Some(s) = ws.take()
                    {
                        close_ws_bounded(s).await;
                        go_away_pending = false;
                    }
                }
            }
        } else {
            // Disconnected: accept either audio or control; if EndOfTurn arrives with staged audio
            // for that turn, lazily connect and flush it instead of dropping it.
            tokio::select! {
                aud = audio_rx.recv() => {
                    let Some(aud) = aud else { break };
                    if Instant::now() < next_connect_allowed {
                        incomplete_turns.insert(aud.turn_id);
                        continue;
                    }
                    staged_audio.push_back(aud);
                    match connect_provider(&provider).await {
                        Ok(stream) => {
                            connect_failures = 0;
                            last_activity = Instant::now();
                            go_away_pending = false;
                            ws = Some(stream);
                        }
                        Err(e) => {
                            connect_failures = connect_failures.saturating_add(1);
                            let backoff_ms = 500u64.saturating_mul(1u64 << connect_failures.min(3));
                            next_connect_allowed = Instant::now() + Duration::from_millis(backoff_ms);
                            eprintln!(
                                "Live STT connect failed ({}); retrying after {backoff_ms}ms (unary fallback active)",
                                provider.redact(&e.to_string())
                            );
                            for a in staged_audio.drain(..) {
                                incomplete_turns.insert(a.turn_id);
                            }
                        }
                    }
                }
                ctrl = ctrl_rx.recv() => {
                    let Some(ctrl) = ctrl else { break };
                    match ctrl {
                        CtrlCmd::MarkIncomplete(tid) => {
                            incomplete_turns.insert(tid);
                        }
                        CtrlCmd::EndOfTurn { turn_id, tail_samples, reply } => {
                            while let Ok(aud) = audio_rx.try_recv() {
                                staged_audio.push_back(aud);
                            }
                            let has_turn_audio = !tail_samples.is_empty()
                                || staged_audio.iter().any(|a| a.turn_id == turn_id);
                            if !has_turn_audio
                                || incomplete_turns.remove(&turn_id)
                                || Instant::now() < next_connect_allowed
                            {
                                staged_audio.retain(|a| a.turn_id != turn_id);
                                let _ = reply.send(None);
                                continue;
                            }
                            match connect_provider(&provider).await {
                                Ok(mut stream) => {
                                    connect_failures = 0;
                                    last_activity = Instant::now();
                                    go_away_pending = false;
                                    let mut samples = Vec::new();
                                    let mut remaining = VecDeque::with_capacity(staged_audio.len());
                                    while let Some(aud) = staged_audio.pop_front() {
                                        if aud.turn_id == turn_id {
                                            samples.extend_from_slice(&aud.samples);
                                        } else {
                                            remaining.push_back(aud);
                                        }
                                    }
                                    staged_audio = remaining;
                                    samples.extend_from_slice(&tail_samples);
                                    let mut send_failed = false;
                                    for chunk in samples.chunks(PCM_BATCH_SAMPLES) {
                                        if send_ws_text(&mut stream, provider.audio_message(chunk).to_string()).await.is_err() {
                                            send_failed = true;
                                            break;
                                        }
                                    }
                                    if !send_failed
                                        && send_ws_text(&mut stream, provider.end_turn_message().to_string()).await.is_err()
                                    {
                                        send_failed = true;
                                    }
                                    if send_failed {
                                        close_ws_bounded(stream).await;
                                        let _ = reply.send(None);
                                    } else {
                                        pending_turns.push_back(PendingTurn {
                                            turn_id,
                                            started: Instant::now(),
                                            audio_complete: true,
                                            accumulated: String::new(),
                                            openai_item_id: None,
                                            reply,
                                        });
                                        ws = Some(stream);
                                    }
                                }
                                Err(e) => {
                                    connect_failures = connect_failures.saturating_add(1);
                                    let backoff_ms = 500u64.saturating_mul(1u64 << connect_failures.min(3));
                                    next_connect_allowed = Instant::now() + Duration::from_millis(backoff_ms);
                                    eprintln!(
                                        "Live STT connect failed ({}); retrying after {backoff_ms}ms (unary fallback active)",
                                        provider.redact(&e.to_string())
                                    );
                                    staged_audio.retain(|a| a.turn_id != turn_id);
                                    let _ = reply.send(None);
                                }
                            }
                        }
                        CtrlCmd::DiscardTurn(tid) => {
                            incomplete_turns.remove(&tid);
                            staged_audio.retain(|a| a.turn_id != tid);
                            if active_turn_id == Some(tid) {
                                active_turn_id = None;
                            }
                            pcm_batch.clear();
                        }
                        CtrlCmd::Reset => {
                            active_turn_id = None;
                            pcm_batch.clear();
                            staged_audio.clear();
                            incomplete_turns.clear();
                            fail_all_pending(&mut pending_turns);
                        }
                    }
                }
            }
        }
    }
    fail_all_pending(&mut pending_turns);
    if let Some(stream) = ws {
        close_ws_bounded(stream).await;
    }
}

/// Verifies a single live WebSocket transcription turn end-to-end against `provider`.
pub async fn probe_live_transcribe(
    provider: &LiveSttProvider,
    pcm_f32: &[f32],
) -> Result<(Vec<String>, String, f64)> {
    ensure!(pcm_f32.len() >= 1600, "Need >=100ms of audio for probe");
    let start = Instant::now();
    let mut ws = connect_provider(provider).await?;
    for chunk in pcm_f32.chunks(PCM_BATCH_SAMPLES) {
        send_ws_text(&mut ws, provider.audio_message(chunk).to_string()).await?;
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    send_ws_text(&mut ws, provider.end_turn_message().to_string()).await?;
    let mut interims = Vec::new();
    let mut final_text = String::new();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(6);
    while tokio::time::Instant::now() < deadline {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        match tokio::time::timeout(remaining, ws.next()).await {
            Ok(Some(Ok(Message::Ping(p)))) => {
                let _ = tokio::time::timeout(WS_WRITE_TIMEOUT, ws.send(Message::Pong(p))).await;
            }
            Ok(Some(Ok(msg))) => {
                if let Some(v) = decode_ws_json(msg) {
                    let ev = match provider {
                        LiveSttProvider::Gemini { .. } => parse_gemini_live_event(&v),
                        LiveSttProvider::OpenAI { .. } => parse_openai_live_event(&v),
                    };
                    match ev {
                        Some(LiveSttEvent::Interim(t)) => interims.push(t),
                        Some(LiveSttEvent::Final { text, .. }) => {
                            final_text = reconcile_transcript(&final_text, &text);
                            break;
                        }
                        Some(LiveSttEvent::GoAway(_)) | Some(LiveSttEvent::Error(_)) => break,
                        Some(LiveSttEvent::Committed { .. }) | None => {}
                    }
                }
            }
            _ => break,
        }
    }
    close_ws_bounded(ws).await;
    Ok((interims, final_text, elapsed_ms(start)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::net::TcpListener;

    async fn bind_loopback() -> Option<TcpListener> {
        match TcpListener::bind("127.0.0.1:0").await {
            Ok(l) => Some(l),
            Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => None,
            Err(e) => panic!("Unexpected loopback bind error: {e}"),
        }
    }

    #[test]
    fn parse_gemini_and_openai_events_and_reconcile_cumulative_text() {
        let interim =
            json!({"serverContent":{"interimInputTranscription":{"text":"How would you"}}});
        assert_eq!(
            parse_gemini_live_event(&interim),
            Some(LiveSttEvent::Interim("How would you".into()))
        );
        let fin = json!({"serverContent":{"inputTranscription":{"text":"How would you design an agent?"}}});
        assert_eq!(
            parse_gemini_live_event(&fin),
            Some(LiveSttEvent::Final {
                text: "How would you design an agent?".into(),
                item_id: None
            })
        );
        let go_away = json!({"goAway":{"timeLeft":"45s"}});
        assert_eq!(
            parse_gemini_live_event(&go_away),
            Some(LiveSttEvent::GoAway(Some("45s".into())))
        );
        let oai_commit = json!({"type":"input_audio_buffer.committed","item_id":"item_1"});
        assert_eq!(
            parse_openai_live_event(&oai_commit),
            Some(LiveSttEvent::Committed {
                item_id: "item_1".into()
            })
        );
        let oai_done = json!({
            "type":"conversation.item.input_audio_transcription.completed",
            "item_id":"item_1",
            "transcript":"Design an idempotent agent."
        });
        assert_eq!(
            parse_openai_live_event(&oai_done),
            Some(LiveSttEvent::Final {
                text: "Design an idempotent agent.".into(),
                item_id: Some("item_1".into())
            })
        );
        // Cumulative prefix & sliding overlap never duplicate text
        assert_eq!(
            reconcile_transcript("How would you", "How would you design this?"),
            "How would you design this?"
        );
        assert_eq!(
            reconcile_transcript("How would you design", "design this refund agent?"),
            "How would you design this refund agent?"
        );
        assert_eq!(
            reconcile_transcript("Design this?", "Design this?"),
            "Design this?"
        );
    }

    #[test]
    fn pcm16_and_24k_resample_and_secret_redaction() {
        let bytes = pcm_f32_to_i16_le_bytes(&[0.0, 1.5, -1.5]);
        assert_eq!(bytes.len(), 6);
        assert_eq!(i16::from_le_bytes([bytes[0], bytes[1]]), 0);
        assert_eq!(i16::from_le_bytes([bytes[2], bytes[3]]), 32767);
        assert_eq!(i16::from_le_bytes([bytes[4], bytes[5]]), -32767);

        let resampled = resample_16k_to_24k(&[0.0; 1600]);
        assert_eq!(resampled.len(), 2400);

        let provider = LiveSttProvider::Gemini {
            auth: AuthCredential::new("google", "https://example.invalid").with_secret(
                "api_key",
                "SYNTHETIC_SECRET_XYZ".into(),
                "test",
            ),
            model: "gemini-3.5-transcribe-live".into(),
            ws_url: "wss://example.invalid/ws".into(),
            language: "en".into(),
        };
        let sanitized = provider.redact("Handshake failed on wss://host?key=SYNTHETIC_SECRET_XYZ");
        assert!(!sanitized.contains("SYNTHETIC_SECRET_XYZ"));
        assert!(sanitized.contains("[redacted]"));
    }

    #[tokio::test]
    async fn three_consecutive_turns_preserve_exact_turn_ownership_and_idle_close() {
        let Some(listener) = bind_loopback().await else {
            return;
        };
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let mut ws = tokio_tungstenite::accept_async(stream).await.unwrap();
            let setup: Value = decode_ws_json(ws.next().await.unwrap().unwrap()).unwrap();
            assert_eq!(setup["setup"]["model"], "models/gemini-3.5-transcribe-live");
            assert_eq!(
                setup["setup"]["inputAudioTranscription"]["mode"],
                "verbatim"
            );
            ws.send(Message::Text(
                json!({"setupComplete":{}}).to_string().into(),
            ))
            .await
            .unwrap();

            let mut flush_count = 0usize;
            let replies = [
                "First question about architecture?",
                "Second question about retries?",
                "Third question about latency?",
            ];
            let mut saw_close = false;
            while let Some(Ok(msg)) = ws.next().await {
                if matches!(msg, Message::Close(_)) {
                    saw_close = true;
                    break;
                }
                if let Some(v) = decode_ws_json(msg)
                    && v["realtimeInput"]["audioStreamEnd"] == true
                {
                    let text = replies[flush_count];
                    flush_count += 1;
                    let fin = json!({"serverContent":{"inputTranscription":{"text":text}}});
                    ws.send(Message::Binary(fin.to_string().into_bytes().into()))
                        .await
                        .unwrap();
                }
            }
            assert_eq!(flush_count, 3);
            assert!(saw_close, "worker must proactively close idle socket");
        });

        let provider = LiveSttProvider::Gemini {
            auth: AuthCredential::new("google", "https://example.invalid").with_secret(
                "api_key",
                "test-key".into(),
                "test",
            ),
            model: "gemini-3.5-transcribe-live".into(),
            ws_url: format!("ws://{addr}"),
            language: "en".into(),
        };
        let handle = LiveSttHandle::spawn(provider, Duration::from_millis(220));
        // Enqueue 3 turns back-to-back BEFORE awaiting any of them (simulating delayed answers)
        handle.push_audio(1, "Lead", &vec![0.1; 1600]);
        let rx1 = handle.end_turn(1, vec![]);
        handle.push_audio(2, "Lead", &vec![0.1; 1600]);
        let rx2 = handle.end_turn(2, vec![]);
        handle.push_audio(3, "Lead", &vec![0.1; 1600]);
        let rx3 = handle.end_turn(3, vec![]);

        let r1 = tokio::time::timeout(Duration::from_secs(2), rx1)
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        let r2 = tokio::time::timeout(Duration::from_secs(2), rx2)
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        let r3 = tokio::time::timeout(Duration::from_secs(2), rx3)
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        assert_eq!(r1.text, "First question about architecture?");
        assert_eq!(r2.text, "Second question about retries?");
        assert_eq!(r3.text, "Third question about latency?");

        tokio::time::timeout(Duration::from_secs(2), server)
            .await
            .unwrap()
            .unwrap();
    }

    #[tokio::test]
    async fn openai_live_uses_session_update_24khz_and_correlates_item_id() {
        let Some(listener) = bind_loopback().await else {
            return;
        };
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let mut ws = tokio_tungstenite::accept_async(stream).await.unwrap();
            let setup: Value = decode_ws_json(ws.next().await.unwrap().unwrap()).unwrap();
            assert_eq!(setup["type"], "session.update");
            assert_eq!(setup["session"]["type"], "transcription");
            assert_eq!(setup["session"]["audio"]["input"]["format"]["rate"], 24000);
            ws.send(Message::Text(
                json!({"type":"session.updated"}).to_string().into(),
            ))
            .await
            .unwrap();

            while let Some(Ok(msg)) = ws.next().await {
                if let Some(v) = decode_ws_json(msg) {
                    if v["type"] == "input_audio_buffer.append" {
                        let bytes = STANDARD.decode(v["audio"].as_str().unwrap()).unwrap();
                        // 1600 samples @ 16kHz resampled -> 2400 samples @ 24kHz = 4800 PCM16 bytes
                        assert_eq!(bytes.len(), 4800);
                    }
                    if v["type"] == "input_audio_buffer.commit" {
                        ws.send(Message::Text(
                            json!({"type":"input_audio_buffer.committed","item_id":"item_42"})
                                .to_string()
                                .into(),
                        ))
                        .await
                        .unwrap();
                        ws.send(Message::Text(
                            json!({
                                "type":"conversation.item.input_audio_transcription.completed",
                                "item_id":"item_42",
                                "transcript":"OpenAI 24kHz verified."
                            })
                            .to_string()
                            .into(),
                        ))
                        .await
                        .unwrap();
                        break;
                    }
                }
            }
            let _ = ws.close(None).await;
        });

        let provider = LiveSttProvider::OpenAI {
            auth: AuthCredential::new("openai", "https://example.invalid").with_secret(
                "bearer",
                "sk-test".into(),
                "test",
            ),
            model: "gpt-live-transcribe".into(),
            ws_url: format!("ws://{addr}"),
            language: "en".into(),
        };
        let handle = LiveSttHandle::spawn(provider, Duration::from_secs(5));
        handle.push_audio(7, "Lead", &vec![0.05; 1600]);
        let res = handle
            .finish_turn(7, Duration::from_secs(2))
            .await
            .expect("expected OpenAI live transcript");
        assert_eq!(res.text, "OpenAI 24kHz verified.");
        server.await.unwrap();
    }
}
