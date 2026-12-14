use crate::{
    asr_engine::clean_asr_text,
    auth::{AuthCredential, GOOGLE_LIVE_WS_URL},
    config::RikuganConfig,
    live_ws::pcm_f32_to_i16_le_bytes,
    vad_segmenter::dbfs,
};
use anyhow::{Context, Result, anyhow};
use base64::{Engine, engine::general_purpose::STANDARD};
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use std::{
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};
use tokio::sync::{mpsc, watch};
use tokio_tungstenite::{
    connect_async,
    tungstenite::{
        Message,
        client::IntoClientRequest,
        http::{HeaderName, HeaderValue},
    },
};
use tokio_util::task::AbortOnDropHandle;

const PCM_BATCH_SAMPLES: usize = 1600; // 100ms at 16 kHz
const DEFAULT_TRANSLATE_IDLE_CLOSE: Duration = Duration::from_secs(45);
const WS_WRITE_TIMEOUT: Duration = Duration::from_secs(2);
const WS_CLOSE_TIMEOUT: Duration = Duration::from_secs(1);

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LiveTranslateEvent {
    InputTranscript(String),
    OutputTranscript(String),
    AudioPcm24k(Vec<u8>),
    GoAway(Option<String>),
}

#[derive(Clone)]
pub struct LiveTranslateConfig {
    pub auth: AuthCredential,
    pub model: String,
    pub ws_url: String,
    pub target_language: String,
    pub glossary_terms: Vec<String>,
    pub volume: f32,
}

impl LiveTranslateConfig {
    pub fn from_config(cfg: &RikuganConfig, glossary_terms: Vec<String>) -> Option<Self> {
        if !cfg.ear_translate_enabled || !cfg.google_auth.is_valid() {
            return None;
        }
        Some(Self {
            auth: cfg.google_auth.clone(),
            model: cfg.live_translate_model.clone(),
            ws_url: cfg
                .live_translate_ws_url
                .clone()
                .unwrap_or_else(|| GOOGLE_LIVE_WS_URL.to_owned()),
            target_language: cfg.ear_translate_target.clone(),
            glossary_terms,
            volume: cfg.ear_tts_volume,
        })
    }

    pub fn setup_message(&self) -> Value {
        let full_model = if self.model.starts_with("models/") {
            self.model.clone()
        } else {
            format!("models/{}", self.model)
        };
        let mut setup = json!({
            "model": full_model,
            "generationConfig": {
                "responseModalities": ["AUDIO"],
                "translationConfig": {
                    "targetLanguageCode": self.target_language,
                    "echoTargetLanguage": false
                }
            },
            "inputAudioTranscription": {},
            "outputAudioTranscription": {}
        });
        if !self.glossary_terms.is_empty() {
            let terms = self
                .glossary_terms
                .iter()
                .take(35)
                .cloned()
                .collect::<Vec<_>>()
                .join(", ");
            setup["systemInstruction"] = json!({
                "parts": [{
                    "text": format!(
                        "Preserve exact technical terms and proper nouns verbatim when translating: {terms}."
                    )
                }]
            });
        }
        json!({ "setup": setup })
    }
}

/// Parses a `gemini-4-live-translate` server JSON payload into audio and dual-transcript events.
pub fn parse_live_translate_events(v: &Value) -> Vec<LiveTranslateEvent> {
    let mut out = Vec::new();
    if let Some(go_away) = v.get("goAway") {
        let left = go_away
            .get("timeLeft")
            .and_then(Value::as_str)
            .map(ToOwned::to_owned);
        out.push(LiveTranslateEvent::GoAway(left));
    }
    let Some(sc) = v.get("serverContent") else {
        return out;
    };
    if let Some(text) = sc
        .get("inputTranscription")
        .and_then(|t| t.get("text"))
        .and_then(Value::as_str)
    {
        let clean = clean_asr_text(text);
        if !clean.is_empty() {
            out.push(LiveTranslateEvent::InputTranscript(clean));
        }
    }
    if let Some(text) = sc
        .get("outputTranscription")
        .and_then(|t| t.get("text"))
        .and_then(Value::as_str)
    {
        let clean = clean_asr_text(text);
        if !clean.is_empty() {
            out.push(LiveTranslateEvent::OutputTranscript(clean));
        }
    }
    if let Some(parts) = sc
        .get("modelTurn")
        .and_then(|m| m.get("parts"))
        .and_then(Value::as_array)
    {
        for part in parts {
            if let Some(b64) = part
                .get("inlineData")
                .and_then(|d| d.get("data"))
                .and_then(Value::as_str)
                && let Ok(pcm) = STANDARD.decode(b64)
                && !pcm.is_empty()
            {
                out.push(LiveTranslateEvent::AudioPcm24k(pcm));
            }
        }
    }
    out
}

/// Wraps raw 24kHz mono 16-bit LE PCM bytes into a playable WAV container.
pub fn pcm24k_i16_to_wav_bytes(pcm: &[u8]) -> Result<Vec<u8>> {
    let size = u32::try_from(pcm.len())?;
    let mut buf = Vec::with_capacity(44 + pcm.len());
    buf.extend_from_slice(b"RIFF");
    buf.extend_from_slice(&(size.saturating_add(36)).to_le_bytes());
    buf.extend_from_slice(b"WAVEfmt ");
    buf.extend_from_slice(&16u32.to_le_bytes());
    buf.extend_from_slice(&1u16.to_le_bytes()); // PCM
    buf.extend_from_slice(&1u16.to_le_bytes()); // mono
    buf.extend_from_slice(&24000u32.to_le_bytes()); // 24 kHz
    buf.extend_from_slice(&48000u32.to_le_bytes()); // byte rate
    buf.extend_from_slice(&2u16.to_le_bytes()); // block align
    buf.extend_from_slice(&16u16.to_le_bytes()); // bits per sample
    buf.extend_from_slice(b"data");
    buf.extend_from_slice(&size.to_le_bytes());
    buf.extend_from_slice(pcm);
    Ok(buf)
}

pub struct LiveTranslateHandle {
    audio_tx: mpsc::Sender<Vec<f32>>,
    muted_tx: watch::Sender<bool>,
    playback_gen: Arc<AtomicU64>,
    _worker: AbortOnDropHandle<()>,
}

impl LiveTranslateHandle {
    /// Spawns a bounded-memory `gemini-4-live-translate` worker.
    /// Pass `event_tx: None` in production playback mode so translated PCM packets are
    /// never duplicated into an unread channel.
    pub fn spawn(
        cfg: LiveTranslateConfig,
        play_local_audio: bool,
        event_tx: Option<mpsc::Sender<LiveTranslateEvent>>,
    ) -> Self {
        let (audio_tx, audio_rx) = mpsc::channel(64);
        let (muted_tx, muted_rx) = watch::channel(false);
        let playback_gen = Arc::new(AtomicU64::new(0));
        let worker = AbortOnDropHandle::new(tokio::spawn(run_translate_worker(
            cfg,
            play_local_audio,
            audio_rx,
            muted_rx,
            playback_gen.clone(),
            event_tx,
        )));
        Self {
            audio_tx,
            muted_tx,
            playback_gen,
            _worker: worker,
        }
    }

    pub fn push_audio(&self, samples: &[f32]) {
        if !samples.is_empty() {
            let _ = self.audio_tx.try_send(samples.to_vec());
        }
    }

    /// Reliably updates mute state via `watch<bool>` and immediately increments the
    /// playback generation so active and queued `afplay` audio cancels on barge-in.
    pub fn set_muted(&self, muted: bool) {
        if muted {
            self.playback_gen.fetch_add(1, Ordering::SeqCst);
        }
        let _ = self.muted_tx.send(muted);
    }

    pub fn current_generation(&self) -> u64 {
        self.playback_gen.load(Ordering::SeqCst)
    }
}

fn decode_ws_json(msg: Message) -> Option<Value> {
    match msg {
        Message::Text(t) => serde_json::from_str(&t).ok(),
        Message::Binary(b) => serde_json::from_slice(&b).ok(),
        _ => None,
    }
}

type WsStream =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

async fn connect_translate(cfg: &LiveTranslateConfig) -> Result<WsStream> {
    let (url, headers) = cfg.auth.ws_url_and_headers(&cfg.ws_url)?;
    let mut req = url.into_client_request()?;
    for (k, v) in headers {
        let mut val = HeaderValue::from_str(&v)?;
        if k.eq_ignore_ascii_case("authorization") || k.eq_ignore_ascii_case("x-goog-api-key") {
            val.set_sensitive(true);
        }
        req.headers_mut()
            .insert(HeaderName::from_bytes(k.as_bytes())?, val);
    }
    let (mut ws, _) = tokio::time::timeout(Duration::from_secs(5), connect_async(req))
        .await
        .context("Live Translate WebSocket connect timeout")?
        .map_err(|e| anyhow!("{}", cfg.auth.redact_text(&e.to_string())))?;
    tokio::time::timeout(
        WS_WRITE_TIMEOUT,
        ws.send(Message::Text(cfg.setup_message().to_string().into())),
    )
    .await
    .context("Live Translate setup write timeout")??;
    let wait = tokio::time::timeout(Duration::from_secs(6), async {
        while let Some(msg) = ws.next().await {
            let msg = msg.map_err(|e| anyhow!("{}", cfg.auth.redact_text(&e.to_string())))?;
            if let Some(v) = decode_ws_json(msg)
                && v.get("setupComplete").is_some()
            {
                return Ok::<(), anyhow::Error>(());
            }
        }
        Err(anyhow!("Live Translate closed before setupComplete"))
    })
    .await
    .context("Live Translate setupComplete timeout")?;
    wait?;
    Ok(ws)
}

async fn play_pcm24k_wav_interruptible(
    pcm: Vec<u8>,
    volume: f32,
    mut muted_rx: watch::Receiver<bool>,
) {
    if *muted_rx.borrow() {
        return;
    }
    let Ok(wav) = pcm24k_i16_to_wav_bytes(&pcm) else {
        return;
    };
    let Ok(dir) = tempfile::tempdir() else {
        return;
    };
    let path = dir.path().join("ear_translate.wav");
    if tokio::fs::write(&path, wav).await.is_err() {
        return;
    }
    let Ok(mut child) = tokio::process::Command::new("afplay")
        .args(["-v", &volume.clamp(0.05, 1.0).to_string()])
        .arg(&path)
        .kill_on_drop(true)
        .spawn()
    else {
        return;
    };
    tokio::select! {
        _ = child.wait() => {}
        _ = async {
            while muted_rx.changed().await.is_ok() {
                if *muted_rx.borrow() {
                    break;
                }
            }
        } => {
            let _ = child.kill().await;
        }
    }
}

async fn flush_batch(stream: &mut WsStream, pcm_batch: &mut Vec<f32>) -> bool {
    while pcm_batch.len() >= PCM_BATCH_SAMPLES {
        let chunk: Vec<f32> = pcm_batch.drain(..PCM_BATCH_SAMPLES).collect();
        let data = STANDARD.encode(pcm_f32_to_i16_le_bytes(&chunk));
        let msg = json!({
            "realtimeInput": {
                "audio": {
                    "mimeType": "audio/pcm;rate=16000",
                    "data": data
                }
            }
        });
        if !matches!(
            tokio::time::timeout(
                WS_WRITE_TIMEOUT,
                stream.send(Message::Text(msg.to_string().into())),
            )
            .await,
            Ok(Ok(()))
        ) {
            return false;
        }
    }
    true
}

async fn run_translate_worker(
    cfg: LiveTranslateConfig,
    play_local_audio: bool,
    mut audio_rx: mpsc::Receiver<Vec<f32>>,
    mut muted_rx: watch::Receiver<bool>,
    playback_gen: Arc<AtomicU64>,
    event_tx: Option<mpsc::Sender<LiveTranslateEvent>>,
) {
    let mut ws: Option<WsStream> = None;
    let mut pcm_batch: Vec<f32> = Vec::with_capacity(PCM_BATCH_SAMPLES * 2);
    let mut out_audio_buf: Vec<u8> = Vec::new();
    let mut last_speech_in = Instant::now();
    let mut last_audio_out: Option<Instant> = None;
    let mut connect_failures: u32 = 0;
    let mut next_connect_allowed = Instant::now();
    let mut tick = tokio::time::interval(Duration::from_millis(150));

    let (play_tx, mut play_rx) = mpsc::channel::<(u64, Vec<u8>)>(4);
    let vol = cfg.volume;
    let player_gen = playback_gen.clone();
    let player_muted = muted_rx.clone();
    let _player = play_local_audio.then(|| {
        AbortOnDropHandle::new(tokio::spawn(async move {
            while let Some((epoch, chunk)) = play_rx.recv().await {
                if *player_muted.borrow() || epoch != player_gen.load(Ordering::SeqCst) {
                    continue;
                }
                play_pcm24k_wav_interruptible(chunk, vol, player_muted.clone()).await;
            }
        }))
    });

    loop {
        if let Some(stream) = ws.as_mut() {
            tokio::select! {
                biased;
                changed = muted_rx.changed() => {
                    if changed.is_err() { break; }
                    if *muted_rx.borrow() {
                        out_audio_buf.clear();
                        last_audio_out = None;
                    }
                }
                samples = audio_rx.recv() => {
                    let Some(samples) = samples else { break };
                    if dbfs(&samples) > -48.0 {
                        last_speech_in = Instant::now();
                    }
                    pcm_batch.extend_from_slice(&samples);
                    if !flush_batch(stream, &mut pcm_batch).await {
                        if let Some(mut s) = ws.take() {
                            let _ = tokio::time::timeout(WS_CLOSE_TIMEOUT, s.close(None)).await;
                        }
                        pcm_batch.clear();
                    }
                }
                msg = stream.next() => {
                    match msg {
                        Some(Ok(Message::Ping(p))) => {
                            let _ = tokio::time::timeout(WS_WRITE_TIMEOUT, stream.send(Message::Pong(p))).await;
                        }
                        Some(Ok(m)) => {
                            if let Some(v) = decode_ws_json(m) {
                                for ev in parse_live_translate_events(&v) {
                                    let muted = *muted_rx.borrow();
                                    match &ev {
                                        LiveTranslateEvent::AudioPcm24k(pcm) if play_local_audio && !muted => {
                                            last_audio_out = Some(Instant::now());
                                            out_audio_buf.extend_from_slice(pcm);
                                            if out_audio_buf.len() >= 57_600 {
                                                let chunk = std::mem::take(&mut out_audio_buf);
                                                let epoch = playback_gen.load(Ordering::SeqCst);
                                                let _ = play_tx.try_send((epoch, chunk));
                                            }
                                        }
                                        LiveTranslateEvent::GoAway(_) => {
                                            if let Some(mut s) = ws.take() {
                                                let _ = tokio::time::timeout(WS_CLOSE_TIMEOUT, s.close(None)).await;
                                            }
                                        }
                                        _ => {}
                                    }
                                    if let Some(tx) = &event_tx {
                                        let _ = tx.try_send(ev);
                                    }
                                }
                            }
                        }
                        Some(Err(_)) | None => {
                            out_audio_buf.clear();
                            last_audio_out = None;
                            ws = None;
                        }
                    }
                }
                _ = tick.tick() => {
                    let muted = *muted_rx.borrow();
                    if play_local_audio
                        && !muted
                        && !out_audio_buf.is_empty()
                        && last_audio_out.is_some_and(|t| t.elapsed() >= Duration::from_millis(600))
                    {
                        let chunk = std::mem::take(&mut out_audio_buf);
                        last_audio_out = None;
                        let epoch = playback_gen.load(Ordering::SeqCst);
                        let _ = play_tx.try_send((epoch, chunk));
                    }
                    let output_idle = last_audio_out.is_none_or(|t| t.elapsed() >= DEFAULT_TRANSLATE_IDLE_CLOSE);
                    if last_speech_in.elapsed() >= DEFAULT_TRANSLATE_IDLE_CLOSE
                        && output_idle
                        && let Some(mut s) = ws.take()
                    {
                        let _ = tokio::time::timeout(WS_CLOSE_TIMEOUT, s.close(None)).await;
                    }
                }
            }
        } else {
            tokio::select! {
                biased;
                changed = muted_rx.changed() => {
                    if changed.is_err() { break; }
                    if *muted_rx.borrow() {
                        out_audio_buf.clear();
                        last_audio_out = None;
                    }
                }
                samples = audio_rx.recv() => {
                    let Some(samples) = samples else { break };
                    if dbfs(&samples) <= -48.0 || Instant::now() < next_connect_allowed {
                        continue;
                    }
                    last_speech_in = Instant::now();
                    pcm_batch.extend_from_slice(&samples);
                    match connect_translate(&cfg).await {
                        Ok(mut stream) => {
                            connect_failures = 0;
                            if flush_batch(&mut stream, &mut pcm_batch).await {
                                ws = Some(stream);
                            } else {
                                let _ = tokio::time::timeout(WS_CLOSE_TIMEOUT, stream.close(None)).await;
                                pcm_batch.clear();
                            }
                        }
                        Err(e) => {
                            connect_failures = connect_failures.saturating_add(1);
                            let backoff_ms = 500u64.saturating_mul(1u64 << connect_failures.min(3));
                            next_connect_allowed = Instant::now() + Duration::from_millis(backoff_ms);
                            eprintln!(
                                "Live Translate connect failed ({}); backing off {backoff_ms}ms",
                                cfg.auth.redact_text(&e.to_string())
                            );
                            pcm_batch.clear();
                        }
                    }
                }
            }
        }
    }
    if let Some(mut s) = ws {
        let _ = tokio::time::timeout(WS_CLOSE_TIMEOUT, s.close(None)).await;
    }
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
    fn parse_live_translate_payloads() {
        let pcm = vec![1u8, 2, 3, 4];
        let v = json!({
            "serverContent": {
                "inputTranscription": { "text": "Hello world" },
                "outputTranscription": { "text": "안녕하세요" },
                "modelTurn": {
                    "parts": [{
                        "inlineData": { "mimeType": "audio/pcm;rate=24000", "data": STANDARD.encode(&pcm) }
                    }]
                }
            }
        });
        let events = parse_live_translate_events(&v);
        assert_eq!(
            events,
            vec![
                LiveTranslateEvent::InputTranscript("Hello world".into()),
                LiveTranslateEvent::OutputTranscript("안녕하세요".into()),
                LiveTranslateEvent::AudioPcm24k(pcm),
            ]
        );
        let wav = pcm24k_i16_to_wav_bytes(&[0u8; 48]).unwrap();
        assert_eq!(&wav[..4], b"RIFF");
        assert_eq!(u32::from_le_bytes(wav[24..28].try_into().unwrap()), 24000);
    }

    #[tokio::test]
    async fn local_ws_mock_live_translate_roundtrip_and_mute_generation() {
        let Some(listener) = bind_loopback().await else {
            return;
        };
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let mut ws = tokio_tungstenite::accept_async(stream).await.unwrap();
            let setup: Value = decode_ws_json(ws.next().await.unwrap().unwrap()).unwrap();
            assert_eq!(setup["setup"]["model"], "models/gemini-4-live-translate");
            assert_eq!(
                setup["setup"]["generationConfig"]["translationConfig"]["targetLanguageCode"],
                "ko"
            );
            assert!(
                setup["setup"]["systemInstruction"]["parts"][0]["text"]
                    .as_str()
                    .unwrap()
                    .contains("LangGraph")
            );
            ws.send(Message::Text(
                json!({"setupComplete":{}}).to_string().into(),
            ))
            .await
            .unwrap();
            let _ = ws.next().await; // receive audio
            let reply = json!({
                "serverContent": {
                    "outputTranscription": { "text": "환불 에이전트를 어떻게 설계하시나요?" },
                    "modelTurn": { "parts": [{ "inlineData": { "data": STANDARD.encode([0u8; 16]) } }] }
                }
            });
            ws.send(Message::Text(reply.to_string().into()))
                .await
                .unwrap();
            let _ = ws.close(None).await;
        });

        let cfg = LiveTranslateConfig {
            auth: AuthCredential::new("google", "https://example.invalid").with_secret(
                "api_key",
                "k".into(),
                "test",
            ),
            model: "gemini-4-live-translate".into(),
            ws_url: format!("ws://{addr}"),
            target_language: "ko".into(),
            glossary_terms: vec!["LangGraph".into(), "Idempotency".into()],
            volume: 0.3,
        };
        let (tx, mut rx) = mpsc::channel(16);
        let handle = LiveTranslateHandle::spawn(cfg, false, Some(tx));
        assert_eq!(handle.current_generation(), 0);
        handle.push_audio(&vec![0.08; 1600]);
        let ev1 = tokio::time::timeout(Duration::from_secs(2), rx.recv())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            ev1,
            LiveTranslateEvent::OutputTranscript("환불 에이전트를 어떻게 설계하시나요?".into())
        );
        let ev2 = tokio::time::timeout(Duration::from_secs(2), rx.recv())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(ev2, LiveTranslateEvent::AudioPcm24k(vec![0u8; 16]));
        // Barge-in mute must bump playback generation immediately even under saturation
        handle.set_muted(true);
        assert_eq!(handle.current_generation(), 1);
        server.await.unwrap();
    }
}
