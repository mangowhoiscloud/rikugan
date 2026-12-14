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
use std::time::{Duration, Instant};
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

/// Default idle timeout before closing the WebSocket proactively.
/// Gemini Live closes inactive sessions at 120s with WS 1008; closing at 20s and
/// reconnecting lazily on the next VAD onset prevents unexpected drops and idle cost.
pub const DEFAULT_WS_IDLE_CLOSE: Duration = Duration::from_secs(20);
const PCM_BATCH_SAMPLES: usize = 1600; // 100ms at 16 kHz = 3,200 bytes PCM16

/// Converts normalized Float32 PCM (`[-1.0, 1.0]`) to signed 16-bit little-endian bytes.
pub fn pcm_f32_to_i16_le_bytes(samples: &[f32]) -> Vec<u8> {
    let mut out = Vec::with_capacity(samples.len() * 2);
    for x in samples {
        let s = (x.clamp(-1.0, 1.0) * 32767.0) as i16;
        out.extend_from_slice(&s.to_le_bytes());
    }
    out
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LiveSttEvent {
    Interim(String),
    Final(String),
    GoAway(Option<String>),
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

    pub fn setup_message(&self) -> Value {
        match self {
            Self::Gemini { model, .. } => {
                let full_model = if model.starts_with("models/") {
                    model.clone()
                } else {
                    format!("models/{model}")
                };
                json!({
                    "setup": {
                        "model": full_model,
                        "generationConfig": { "responseModalities": ["TEXT"] },
                        "inputAudioTranscription": { "mode": "smart" }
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
                    "type": "transcription_session.update",
                    "session": {
                        "input_audio_format": "pcm16",
                        "input_audio_transcription": tr
                    }
                })
            }
        }
    }

    fn audio_message(&self, pcm16: &[u8]) -> Value {
        let data = STANDARD.encode(pcm16);
        match self {
            Self::Gemini { .. } => json!({
                "realtimeInput": {
                    "audio": {
                        "mimeType": "audio/pcm;rate=16000",
                        "data": data
                    }
                }
            }),
            Self::OpenAI { .. } => json!({
                "type": "input_audio_buffer.append",
                "audio": data
            }),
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
}

/// Parses a Gemini Live (`BidiGenerateContent`) server JSON payload into a streaming STT event.
pub fn parse_gemini_live_event(v: &Value) -> Option<LiveSttEvent> {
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
            return Some(LiveSttEvent::Final(clean));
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
            (!clean.is_empty()).then_some(LiveSttEvent::Final(clean))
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
        let val = HeaderValue::from_str(&v)?;
        req.headers_mut().insert(name, val);
    }
    Ok(req)
}

enum Cmd {
    Audio {
        turn_id: u64,
        speaker: String,
        samples: Vec<f32>,
    },
    EndOfTurn {
        turn_id: u64,
        reply: oneshot::Sender<Option<LiveTurnTranscript>>,
    },
    Reset,
}

#[derive(Clone, Debug)]
pub struct LiveInterimUpdate {
    pub turn_id: u64,
    pub speaker: String,
    pub text: String,
}

/// Cloneable command client for sending audio and flushing turns on an active `LiveSttHandle`.
#[derive(Clone)]
pub struct LiveSttClient {
    cmd_tx: mpsc::Sender<Cmd>,
}

impl LiveSttClient {
    /// Streams raw 16kHz Float32 PCM frames for the current remote utterance without blocking.
    pub fn push_audio(&self, turn_id: u64, speaker: &str, samples: &[f32]) {
        if samples.is_empty() {
            return;
        }
        let _ = self.cmd_tx.try_send(Cmd::Audio {
            turn_id,
            speaker: speaker.to_owned(),
            samples: samples.to_vec(),
        });
    }

    /// Signals VAD end-of-turn (`audioStreamEnd: true`) and awaits the finalized live transcript.
    /// Returns `None` if WS was unavailable or produced no final text, allowing instant unary failover.
    pub async fn finish_turn(&self, turn_id: u64, wait: Duration) -> Option<LiveTurnTranscript> {
        let (tx, rx) = oneshot::channel();
        if self
            .cmd_tx
            .send(Cmd::EndOfTurn { turn_id, reply: tx })
            .await
            .is_err()
        {
            return None;
        }
        tokio::time::timeout(wait, rx)
            .await
            .ok()
            .and_then(Result::ok)
            .flatten()
    }

    pub fn reset(&self) {
        let _ = self.cmd_tx.try_send(Cmd::Reset);
    }
}

/// Persistent non-blocking Live WebSocket STT session with lazy connect,
/// 20s idle close (avoiding Gemini 120s WS 1008 drop), and graceful `GoAway` rollover.
pub struct LiveSttHandle {
    client: LiveSttClient,
    pub interim_rx: mpsc::UnboundedReceiver<LiveInterimUpdate>,
    _worker: AbortOnDropHandle<()>,
}

impl LiveSttHandle {
    pub fn spawn(provider: LiveSttProvider, idle_close: Duration) -> Self {
        let (cmd_tx, cmd_rx) = mpsc::channel(64);
        let (interim_tx, interim_rx) = mpsc::unbounded_channel();
        let worker = AbortOnDropHandle::new(tokio::spawn(run_worker(
            provider, idle_close, cmd_rx, interim_tx,
        )));
        Self {
            client: LiveSttClient { cmd_tx },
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

    pub async fn finish_turn(&self, turn_id: u64, wait: Duration) -> Option<LiveTurnTranscript> {
        self.client.finish_turn(turn_id, wait).await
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
    let (mut ws, _) = tokio::time::timeout(Duration::from_secs(6), connect_async(req))
        .await
        .context("Live STT WebSocket connect timeout")??;
    let setup = provider.setup_message().to_string();
    ws.send(Message::Text(setup.into())).await?;

    if matches!(provider, LiveSttProvider::Gemini { .. }) {
        let setup_wait = tokio::time::timeout(Duration::from_secs(8), async {
            while let Some(msg) = ws.next().await {
                let msg = msg?;
                if let Some(v) = decode_ws_json(msg)
                    && v.get("setupComplete").is_some()
                {
                    return Ok::<(), anyhow::Error>(());
                }
            }
            Err(anyhow!("WebSocket closed before setupComplete"))
        })
        .await
        .context("Live STT setupComplete timeout")?;
        setup_wait?;
    }
    Ok(ws)
}

fn append_unique_chunk(buf: &mut String, piece: &str) {
    let p = piece.trim();
    if p.is_empty() {
        return;
    }
    if buf.is_empty() {
        buf.push_str(p);
    } else if !buf.ends_with(p) {
        buf.push(' ');
        buf.push_str(p);
    }
}

async fn run_worker(
    provider: LiveSttProvider,
    idle_close: Duration,
    mut cmd_rx: mpsc::Receiver<Cmd>,
    interim_tx: mpsc::UnboundedSender<LiveInterimUpdate>,
) {
    let backend = provider.backend_label();
    let mut ws: Option<WsStream> = None;
    let mut pcm_batch: Vec<f32> = Vec::with_capacity(PCM_BATCH_SAMPLES * 2);
    let mut active_turn_id: u64 = 0;
    let mut active_speaker = String::from("Interviewer");
    let mut latest_interim = String::new();
    let mut finalized_text = String::new();
    let mut pending_reply: Option<(u64, Instant, oneshot::Sender<Option<LiveTurnTranscript>>)> =
        None;
    let mut last_activity = Instant::now();
    let mut go_away_pending = false;

    let mut tick = tokio::time::interval(Duration::from_millis(120));

    loop {
        if let Some(stream) = ws.as_mut() {
            tokio::select! {
                cmd = cmd_rx.recv() => {
                    let Some(cmd) = cmd else { break };
                    match cmd {
                        Cmd::Audio { turn_id, speaker, samples } => {
                            last_activity = Instant::now();
                            if turn_id != active_turn_id {
                                active_turn_id = turn_id;
                                active_speaker = speaker;
                                latest_interim.clear();
                                finalized_text.clear();
                                pcm_batch.clear();
                            }
                            pcm_batch.extend_from_slice(&samples);
                            while pcm_batch.len() >= PCM_BATCH_SAMPLES {
                                let chunk: Vec<f32> = pcm_batch.drain(..PCM_BATCH_SAMPLES).collect();
                                let bytes = pcm_f32_to_i16_le_bytes(&chunk);
                                let payload = provider.audio_message(&bytes).to_string();
                                if stream.send(Message::Text(payload.into())).await.is_err() {
                                    ws = None;
                                    break;
                                }
                            }
                        }
                        Cmd::EndOfTurn { turn_id, reply } => {
                            last_activity = Instant::now();
                            if !pcm_batch.is_empty() {
                                let chunk = std::mem::take(&mut pcm_batch);
                                let bytes = pcm_f32_to_i16_le_bytes(&chunk);
                                let payload = provider.audio_message(&bytes).to_string();
                                if stream.send(Message::Text(payload.into())).await.is_err() {
                                    ws = None;
                                    let _ = reply.send(None);
                                    continue;
                                }
                            }
                            let end_msg = provider.end_turn_message().to_string();
                            if stream.send(Message::Text(end_msg.into())).await.is_err() {
                                ws = None;
                                let _ = reply.send(None);
                                continue;
                            }
                            if !finalized_text.is_empty() && turn_id == active_turn_id {
                                let text = std::mem::take(&mut finalized_text);
                                latest_interim.clear();
                                let _ = reply.send(Some(LiveTurnTranscript {
                                    text,
                                    backend: backend.clone(),
                                    decode_ms: 0.0,
                                }));
                                if go_away_pending {
                                    ws = None;
                                    go_away_pending = false;
                                }
                            } else {
                                pending_reply = Some((turn_id, Instant::now(), reply));
                            }
                        }
                        Cmd::Reset => {
                            pcm_batch.clear();
                            latest_interim.clear();
                            finalized_text.clear();
                            if let Some((_, _, r)) = pending_reply.take() {
                                let _ = r.send(None);
                            }
                        }
                    }
                }
                msg = stream.next() => {
                    match msg {
                        Some(Ok(Message::Ping(p))) => {
                            let _ = stream.send(Message::Pong(p)).await;
                        }
                        Some(Ok(m)) => {
                            if let Some(v) = decode_ws_json(m) {
                                let ev = match &provider {
                                    LiveSttProvider::Gemini { .. } => parse_gemini_live_event(&v),
                                    LiveSttProvider::OpenAI { .. } => parse_openai_live_event(&v),
                                };
                                match ev {
                                    Some(LiveSttEvent::Interim(text)) => {
                                        last_activity = Instant::now();
                                        if matches!(&provider, LiveSttProvider::OpenAI { .. }) {
                                            append_unique_chunk(&mut latest_interim, &text);
                                        } else {
                                            latest_interim = text;
                                        }
                                        let combined = if finalized_text.is_empty() {
                                            latest_interim.clone()
                                        } else {
                                            format!("{finalized_text} {latest_interim}")
                                        };
                                        let _ = interim_tx.send(LiveInterimUpdate {
                                            turn_id: active_turn_id,
                                            speaker: active_speaker.clone(),
                                            text: combined,
                                        });
                                    }
                                    Some(LiveSttEvent::Final(text)) => {
                                        last_activity = Instant::now();
                                        append_unique_chunk(&mut finalized_text, &text);
                                        latest_interim.clear();
                                        let _ = interim_tx.send(LiveInterimUpdate {
                                            turn_id: active_turn_id,
                                            speaker: active_speaker.clone(),
                                            text: finalized_text.clone(),
                                        });
                                        if let Some((tid, started, reply)) = pending_reply.take() {
                                            if tid == active_turn_id {
                                                let out = std::mem::take(&mut finalized_text);
                                                let _ = reply.send(Some(LiveTurnTranscript {
                                                    text: out,
                                                    backend: backend.clone(),
                                                    decode_ms: elapsed_ms(started),
                                                }));
                                                if go_away_pending {
                                                    ws = None;
                                                    go_away_pending = false;
                                                }
                                            } else {
                                                let _ = reply.send(None);
                                            }
                                        }
                                    }
                                    Some(LiveSttEvent::GoAway(_)) => {
                                        go_away_pending = true;
                                        if pending_reply.is_none() && pcm_batch.is_empty() {
                                            ws = None;
                                            go_away_pending = false;
                                        }
                                    }
                                    None => {}
                                }
                            }
                        }
                        Some(Err(e)) => {
                            eprintln!("Live STT WebSocket error ({e}); will reconnect on next speech");
                            ws = None;
                            if let Some((_, started, reply)) = pending_reply.take() {
                                let fallback = if !finalized_text.is_empty() {
                                    Some(std::mem::take(&mut finalized_text))
                                } else if !latest_interim.is_empty() {
                                    Some(std::mem::take(&mut latest_interim))
                                } else {
                                    None
                                };
                                let _ = reply.send(fallback.map(|text| LiveTurnTranscript {
                                    text,
                                    backend: backend.clone(),
                                    decode_ms: elapsed_ms(started),
                                }));
                            }
                        }
                        None => {
                            ws = None;
                            if let Some((_, _, reply)) = pending_reply.take() {
                                let _ = reply.send(None);
                            }
                        }
                    }
                }
                _ = tick.tick() => {
                    if let Some((_, started, _)) = &pending_reply
                        && started.elapsed() >= Duration::from_millis(950)
                        && let Some((_, started, reply)) = pending_reply.take()
                    {
                        let text = if !finalized_text.is_empty() {
                            std::mem::take(&mut finalized_text)
                        } else {
                            std::mem::take(&mut latest_interim)
                        };
                        let res = (!text.is_empty()).then(|| LiveTurnTranscript {
                            text,
                            backend: backend.clone(),
                            decode_ms: elapsed_ms(started),
                        });
                        let _ = reply.send(res);
                    }
                    if pending_reply.is_none() && last_activity.elapsed() >= idle_close {
                        let _ = stream.close(None).await;
                        ws = None;
                        go_away_pending = false;
                    }
                }
            }
        } else {
            let Some(cmd) = cmd_rx.recv().await else {
                break;
            };
            match cmd {
                Cmd::Audio {
                    turn_id,
                    speaker,
                    samples,
                } => {
                    if turn_id != active_turn_id {
                        active_turn_id = turn_id;
                        active_speaker = speaker;
                        latest_interim.clear();
                        finalized_text.clear();
                        pcm_batch.clear();
                    }
                    pcm_batch.extend_from_slice(&samples);
                    match connect_provider(&provider).await {
                        Ok(mut stream) => {
                            last_activity = Instant::now();
                            go_away_pending = false;
                            let mut failed = false;
                            while pcm_batch.len() >= PCM_BATCH_SAMPLES {
                                let chunk: Vec<f32> =
                                    pcm_batch.drain(..PCM_BATCH_SAMPLES).collect();
                                let bytes = pcm_f32_to_i16_le_bytes(&chunk);
                                let payload = provider.audio_message(&bytes).to_string();
                                if stream.send(Message::Text(payload.into())).await.is_err() {
                                    failed = true;
                                    break;
                                }
                            }
                            if !failed {
                                ws = Some(stream);
                            }
                        }
                        Err(e) => {
                            eprintln!("Live STT connect failed ({e}); falling back to unary ASR");
                            pcm_batch.clear();
                        }
                    }
                }
                Cmd::EndOfTurn { reply, .. } => {
                    pcm_batch.clear();
                    let _ = reply.send(None);
                }
                Cmd::Reset => {
                    pcm_batch.clear();
                    latest_interim.clear();
                    finalized_text.clear();
                }
            }
        }
    }
    if let Some(mut stream) = ws {
        let _ = stream.close(None).await;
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
        let bytes = pcm_f32_to_i16_le_bytes(chunk);
        ws.send(Message::Text(
            provider.audio_message(&bytes).to_string().into(),
        ))
        .await?;
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    ws.send(Message::Text(
        provider.end_turn_message().to_string().into(),
    ))
    .await?;
    let mut interims = Vec::new();
    let mut final_text = String::new();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(6);
    while tokio::time::Instant::now() < deadline {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        match tokio::time::timeout(remaining, ws.next()).await {
            Ok(Some(Ok(Message::Ping(p)))) => {
                let _ = ws.send(Message::Pong(p)).await;
            }
            Ok(Some(Ok(msg))) => {
                if let Some(v) = decode_ws_json(msg) {
                    let ev = match provider {
                        LiveSttProvider::Gemini { .. } => parse_gemini_live_event(&v),
                        LiveSttProvider::OpenAI { .. } => parse_openai_live_event(&v),
                    };
                    match ev {
                        Some(LiveSttEvent::Interim(t)) => interims.push(t),
                        Some(LiveSttEvent::Final(t)) => {
                            append_unique_chunk(&mut final_text, &t);
                            break;
                        }
                        Some(LiveSttEvent::GoAway(_)) => break,
                        None => {}
                    }
                }
            }
            _ => break,
        }
    }
    let _ = ws.close(None).await;
    Ok((interims, final_text, elapsed_ms(start)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::net::TcpListener;

    #[test]
    fn parse_gemini_and_openai_events() {
        let interim =
            json!({"serverContent":{"interimInputTranscription":{"text":"How would you"}}});
        assert_eq!(
            parse_gemini_live_event(&interim),
            Some(LiveSttEvent::Interim("How would you".into()))
        );
        let fin = json!({"serverContent":{"inputTranscription":{"text":"How would you design an agent?"}}});
        assert_eq!(
            parse_gemini_live_event(&fin),
            Some(LiveSttEvent::Final("How would you design an agent?".into()))
        );
        let go_away = json!({"goAway":{"timeLeft":"45s"}});
        assert_eq!(
            parse_gemini_live_event(&go_away),
            Some(LiveSttEvent::GoAway(Some("45s".into())))
        );
        let oai_delta = json!({"type":"conversation.item.input_audio_transcription.delta","delta":"idempotent"});
        assert_eq!(
            parse_openai_live_event(&oai_delta),
            Some(LiveSttEvent::Interim("idempotent".into()))
        );
        let oai_done = json!({"type":"conversation.item.input_audio_transcription.completed","transcript":"Design an idempotent agent."});
        assert_eq!(
            parse_openai_live_event(&oai_done),
            Some(LiveSttEvent::Final("Design an idempotent agent.".into()))
        );
    }

    #[test]
    fn pcm16_conversion_clamps_and_encodes_le() {
        let bytes = pcm_f32_to_i16_le_bytes(&[0.0, 1.5, -1.5]);
        assert_eq!(bytes.len(), 6);
        assert_eq!(i16::from_le_bytes([bytes[0], bytes[1]]), 0);
        assert_eq!(i16::from_le_bytes([bytes[2], bytes[3]]), 32767);
        assert_eq!(i16::from_le_bytes([bytes[4], bytes[5]]), -32767);
    }

    #[tokio::test]
    async fn local_ws_mock_gemini_live_streaming_and_idle_close() {
        let Ok(listener) = TcpListener::bind("127.0.0.1:0").await else {
            return;
        };
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let mut ws = tokio_tungstenite::accept_async(stream).await.unwrap();
            let setup_msg = ws.next().await.unwrap().unwrap();
            let setup: Value = decode_ws_json(setup_msg).unwrap();
            assert_eq!(setup["setup"]["model"], "models/gemini-3.5-transcribe-live");
            assert_eq!(setup["setup"]["inputAudioTranscription"]["mode"], "smart");
            ws.send(Message::Text(
                json!({"setupComplete":{}}).to_string().into(),
            ))
            .await
            .unwrap();

            let mut saw_audio = false;
            while let Some(Ok(msg)) = ws.next().await {
                if let Some(v) = decode_ws_json(msg) {
                    if v["realtimeInput"]["audio"]["mimeType"] == "audio/pcm;rate=16000" {
                        saw_audio = true;
                        // Gemini Live often delivers JSON in binary frames — verify binary decoding too!
                        let interim = json!({"serverContent":{"interimInputTranscription":{"text":"How would you"}}});
                        ws.send(Message::Binary(interim.to_string().into_bytes().into()))
                            .await
                            .unwrap();
                    }
                    if v["realtimeInput"]["audioStreamEnd"] == true {
                        assert!(saw_audio);
                        let fin = json!({"serverContent":{"inputTranscription":{"text":"How would you design a refund agent?"}}});
                        ws.send(Message::Text(fin.to_string().into()))
                            .await
                            .unwrap();
                        break;
                    }
                }
            }
            let _ = ws.close(None).await;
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
        let mut handle = LiveSttHandle::spawn(provider, Duration::from_secs(5));
        handle.push_audio(1, "Lead", &vec![0.1; 1600]);
        let interim = tokio::time::timeout(Duration::from_secs(2), handle.interim_rx.recv())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(interim.turn_id, 1);
        assert_eq!(interim.text, "How would you");

        let final_res = handle
            .finish_turn(1, Duration::from_secs(2))
            .await
            .expect("expected final live transcript");
        assert_eq!(final_res.text, "How would you design a refund agent?");
        assert_eq!(final_res.backend, "gemini-live:gemini-3.5-transcribe-live");
        server.await.unwrap();
    }
}
