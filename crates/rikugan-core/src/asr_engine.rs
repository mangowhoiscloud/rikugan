use crate::{
    auth::AuthCredential,
    config::RikuganConfig,
    elapsed_ms, head,
    http_client::{HttpClient, generation},
};
use anyhow::{Result, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::{Value, json};
use std::time::Instant;

pub fn pcm_float32_to_wav_bytes(audio: &[f32]) -> Result<Vec<u8>> {
    let n = u32::try_from(audio.len())?;
    ensure!(n <= (u32::MAX - 36) / 2, "PCM exceeds RIFF size");
    let size = n * 2;
    let mut buf = Vec::with_capacity(44 + size as usize);
    buf.extend_from_slice(b"RIFF");
    buf.extend_from_slice(&(size + 36).to_le_bytes());
    buf.extend_from_slice(b"WAVEfmt ");
    // PCM format, one channel, 16 kHz, two bytes per sample.
    buf.extend_from_slice(&16u32.to_le_bytes());
    buf.extend_from_slice(&1u16.to_le_bytes());
    buf.extend_from_slice(&1u16.to_le_bytes());
    buf.extend_from_slice(&16000u32.to_le_bytes());
    buf.extend_from_slice(&32000u32.to_le_bytes());
    buf.extend_from_slice(&2u16.to_le_bytes());
    buf.extend_from_slice(&16u16.to_le_bytes());
    buf.extend_from_slice(b"data");
    buf.extend_from_slice(&size.to_le_bytes());
    for x in audio {
        buf.extend_from_slice(&((x.clamp(-1., 1.) * 32767.) as i16).to_le_bytes())
    }
    Ok(buf)
}

pub fn clean_asr_text(text: &str) -> String {
    let s = re!(r"(?i)</?(?:en|ko|transcript|translation)\s*>").replace_all(text, "");
    let s = s.split_whitespace().collect::<Vec<_>>().join(" ");
    let silence = re!(
        r"(?i)^(?:thank you(?: for watching)?|thanks for watching|please subscribe|subtitles by|amara\.org|you\.?|bye\.?|okay\.?|\.+|\[silence\]|\[inaudible\])$"
    );
    if silence.is_match(&s) {
        String::new()
    } else {
        s
    }
}
#[derive(Default, Debug)]
pub struct ASRResult {
    pub text: String,
    pub translated_text: String,
    pub backend: String,
    pub decode_ms: f64,
}
#[derive(Clone)]
pub struct GeminiAudioASREngine {
    client: HttpClient,
    auth: AuthCredential,
    pub model: String,
    pub language: String,
    pub vocabulary_hints: Vec<String>,
}
impl GeminiAudioASREngine {
    pub fn new(client: HttpClient, c: &RikuganConfig, hints: Vec<String>) -> Self {
        Self {
            client,
            auth: c.google_auth.clone(),
            model: c.asr_model.clone(),
            language: c.asr_language.clone(),
            vocabulary_hints: hints,
        }
    }
    pub async fn transcribe(&self, audio: &[f32], prompt: &str) -> Result<ASRResult> {
        self.call(audio, prompt, false).await
    }
    pub async fn transcribe_and_translate(&self, audio: &[f32], prompt: &str) -> Result<ASRResult> {
        self.call(audio, prompt, true).await
    }
    async fn call(&self, audio: &[f32], prompt: &str, translate: bool) -> Result<ASRResult> {
        let mut out = ASRResult {
            backend: format!("gemini-audio:{}", self.model),
            ..Default::default()
        };
        if audio.len() < 1600 {
            return Ok(out);
        }
        ensure!(
            self.auth.is_valid(),
            "No live Google credentials configured for Gemini Audio ASR"
        );
        let start = Instant::now();
        let lang = match self.language.as_str() {
            "en" => "English",
            "ko" => "Korean",
            _ => "the spoken language (English or Korean)",
        };
        let vocab = self
            .vocabulary_hints
            .iter()
            .map(String::as_str)
            .chain(std::iter::once(head(prompt, 300)).filter(|s| !s.is_empty()))
            .take(40)
            .collect::<Vec<_>>()
            .join(", ");
        let hints = if vocab.is_empty() {
            String::new()
        } else {
            format!(" Domain terms & proper nouns that may appear: {vocab}.")
        };
        let mut cfg = generation(&self.model, if translate { 240 } else { 160 }, 0.);
        if !self.model.to_lowercase().contains("lite") {
            cfg["thinkingConfig"] = json!({"thinkingBudget":0})
        }
        let instruction = if translate {
            cfg["responseMimeType"] = json!("application/json");
            let target = if self.language == "ko" {
                "English"
            } else {
                "natural spoken Korean (해요체)"
            };
            format!(
                "Listen to this {lang} meeting audio clip.{hints} Output compact JSON ONLY with exact keys: {{\"transcript\":\"<exact verbatim transcript>\",\"translation\":\"<{target} translation>\"}}. If silence, noise or unintelligible, return empty strings."
            )
        } else {
            format!(
                "Transcribe this {lang} meeting audio verbatim.{hints} Output ONLY the clean transcript text with proper punctuation and NO commentary or XML tags. If the audio is silence or non-speech noise, output an empty string."
            )
        };
        let data = STANDARD.encode(pcm_float32_to_wav_bytes(audio)?);
        let body = json!({"contents":[{"role":"user","parts":[{"text":instruction},{"inlineData":{"mimeType":"audio/wav","data":data}}]}],"generationConfig":cfg});
        let raw = self
            .client
            .generate(&self.auth, &self.model, body, 12)
            .await?;
        out.decode_ms = elapsed_ms(start);
        if translate && let Ok(v) = serde_json::from_str::<Value>(&raw) {
            out.text = clean_asr_text(v["transcript"].as_str().unwrap_or_default());
            out.translated_text = clean_asr_text(v["translation"].as_str().unwrap_or_default());
        } else {
            out.text = clean_asr_text(&raw)
        }
        Ok(out)
    }
}
pub fn parse_kixlab_realtime_event(event: &Value) -> (Option<&str>, Option<&str>) {
    let d = event["delta"].as_str();
    match event["type"].as_str() {
        Some("session.input_transcript.delta") => (d, None),
        Some("session.output_transcript.delta") => (None, d),
        _ => (None, None),
    }
}
pub async fn create_openai_realtime_translation_secret(
    client: &HttpClient,
    key: &str,
    base_url: &str,
    model: &str,
    input_model: &str,
    target: &str,
) -> Result<Value> {
    ensure!(!key.is_empty(), "OPENAI_API_KEY required");
    let auth =
        AuthCredential::new("openai", base_url).with_secret("bearer", key.into(), "explicit");
    let body = json!({"session":{"model":model,"audio":{"input":{"transcription":{"model":input_model}},"output":{"language":target}}}});
    Ok(client
        .post(
            format!("{}/realtime/translations/client_secrets", auth.base_url),
            auth.google_headers()?,
            body,
            15,
        )
        .await?
        .json()
        .await?)
}
