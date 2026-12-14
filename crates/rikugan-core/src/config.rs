use crate::auth::*;
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
};
pub const FLASH: &str = "gemini-3.6-flash";
pub const NEON: &str = "gemini-4-neon";
pub const HAIKU: &str = "claude-haiku-5-5";
#[derive(Clone)]
pub struct RikuganConfig {
    pub google_auth: AuthCredential,
    pub anthropic_auth: AuthCredential,
    pub asr_backend: String,
    pub asr_language: String,
    pub asr_model: String,
    pub translate_provider: String,
    pub translate_model: String,
    pub answer_provider: String,
    pub fast_answer_model: String,
    pub answer_model: String,
    pub enable_refine: bool,
    pub enable_speculative: bool,
    pub always_answer: bool,
    pub relay_url: String,
    pub context_paths: Vec<PathBuf>,
    pub show_hud: bool,
    pub allow_capture: bool,
    pub zoom_app_bundle: String,
    pub audio_source: String,
    pub audio_backend: String,
    pub pull_mode: bool,
    pub ear_tts_enabled: bool,
    pub ear_tts_voice: String,
    pub ear_tts_rate: u32,
    pub ear_tts_volume: f32,
    pub save_dir: Option<PathBuf>,
}
impl Default for RikuganConfig {
    fn default() -> Self {
        Self {
            google_auth: AuthCredential::new("google", GOOGLE_URL),
            anthropic_auth: AuthCredential::new("anthropic", ANTHROPIC_URL),
            asr_backend: "gemini-audio".into(),
            asr_language: "en".into(),
            asr_model: "gemini-3.6-flash".into(),
            translate_provider: "gemini".into(),
            translate_model: "gemini-3.6-flash".into(),
            answer_provider: "gemini".into(),
            fast_answer_model: "gemini-3.6-flash".into(),
            answer_model: "gemini-4-neon".into(),
            enable_refine: true,
            enable_speculative: true,
            always_answer: false,
            relay_url: "http://127.0.0.1:9220".into(),
            context_paths: vec![],
            show_hud: false,
            allow_capture: false,
            zoom_app_bundle: "us.zoom.xos".into(),
            audio_source: "both".into(),
            audio_backend: "tap".into(),
            pull_mode: true,
            ear_tts_enabled: true,
            ear_tts_voice: "Daniel".into(),
            ear_tts_rate: 168,
            ear_tts_volume: 0.36,
            save_dir: None,
        }
    }
}

pub fn load_dotenv(path: &Path) -> HashMap<String, String> {
    let mut env: HashMap<_, _> = std::env::vars_os()
        .filter_map(|(k, v)| Some((k.into_string().ok()?, v.into_string().ok()?)))
        .collect();
    if let Ok(data) = std::fs::read_to_string(path) {
        for line in data.lines().map(str::trim).filter(|s| !s.starts_with('#')) {
            if let Some((key, value)) = line.split_once('=') {
                let value = value.trim().trim_matches(['"', '\'']);
                if !key.trim().is_empty() && !value.is_empty() {
                    env.entry(key.trim().into()).or_insert_with(|| value.into());
                }
            }
        }
    }
    env
}
impl RikuganConfig {
    pub async fn load(env_file: Option<&Path>, keyring: Option<&Path>, mode: Option<&str>) -> Self {
        let env = load_dotenv(env_file.unwrap_or(Path::new(".env")));
        let (google_auth, anthropic_auth) = tokio::join!(
            resolve_google_auth(&env, keyring, mode),
            resolve_anthropic_auth(&env, keyring)
        );
        let get =
            |key: &str, default: &str| env.get(key).cloned().unwrap_or_else(|| default.into());
        let provider = if !google_auth.is_valid() && anthropic_auth.is_valid() {
            "anthropic"
        } else {
            "gemini"
        };
        let translate_provider = get("RIKUGAN_TRANSLATE_PROVIDER", provider);
        let answer_provider = get("RIKUGAN_ANSWER_PROVIDER", provider);
        Self {
            google_auth,
            anthropic_auth,
            asr_backend: get("RIKUGAN_ASR_BACKEND", "gemini-audio"),
            asr_model: get("RIKUGAN_ASR_MODEL", FLASH),
            translate_model: get(
                "RIKUGAN_TRANSLATE_MODEL",
                if translate_provider == "gemini" {
                    FLASH
                } else {
                    HAIKU
                },
            ),
            translate_provider,
            answer_model: get(
                "RIKUGAN_ANSWER_MODEL",
                if answer_provider == "gemini" {
                    NEON
                } else {
                    HAIKU
                },
            ),
            answer_provider,
            fast_answer_model: get("RIKUGAN_FAST_ANSWER_MODEL", FLASH),
            relay_url: get("RIKUGAN_RELAY_URL", "http://127.0.0.1:9220"),
            ..Self::default()
        }
    }
}
