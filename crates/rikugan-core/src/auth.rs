use anyhow::Result;
use reqwest::header::{AUTHORIZATION, CONTENT_TYPE, HeaderMap, HeaderValue};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    time::Duration,
};
use tokio::process::Command;

pub const GOOGLE_URL: &str = "https://generativelanguage.googleapis.com/v1beta";
pub const GOOGLE_LIVE_WS_URL: &str = "wss://generativelanguage.googleapis.com/ws/google.ai.generativelanguage.v1beta.GenerativeService.BidiGenerateContent";
pub const ANTHROPIC_URL: &str = "https://api.anthropic.com/v1";
pub const OPENAI_URL: &str = "https://api.openai.com/v1";
pub const OPENAI_LIVE_WS_URL: &str = "wss://api.openai.com/v1/realtime?intent=transcription";
pub const GEMINI_OAUTH_SCOPES: &str = "https://www.googleapis.com/auth/cloud-platform,https://www.googleapis.com/auth/generative-language.retriever";

#[derive(Clone)]
pub struct AuthCredential {
    pub provider: &'static str,
    pub mode: &'static str,
    secret: String,
    pub base_url: String,
    pub source: String,
    pub account: String,
    pub extra_headers: HeaderMap,
    pub expires_at: f64,
    pub notes: String,
}
impl AuthCredential {
    pub fn new(provider: &'static str, base_url: &str) -> Self {
        Self {
            provider,
            mode: "none",
            secret: String::new(),
            base_url: base_url.trim_end_matches('/').into(),
            source: "unconfigured".into(),
            account: String::new(),
            extra_headers: HeaderMap::new(),
            expires_at: 0.,
            notes: String::new(),
        }
    }
    pub fn with_secret(mut self, mode: &'static str, secret: String, source: &str) -> Self {
        self.mode = mode;
        self.secret = secret;
        self.source = source.into();
        self
    }
    pub fn is_valid(&self) -> bool {
        !self.secret.is_empty()
            && matches!(self.mode, "api_key" | "bearer")
            && (self.expires_at == 0. || self.expires_at > crate::now())
    }
    fn headers(&self, google: bool) -> Result<HeaderMap> {
        let mut headers = self.extra_headers.clone();
        headers.insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
        if !google {
            headers.insert("anthropic-version", HeaderValue::from_static("2023-06-01"));
        }
        if self.is_valid() {
            let (key, mut value) = if self.mode == "bearer" {
                (
                    AUTHORIZATION,
                    HeaderValue::from_str(&format!("Bearer {}", self.secret))?,
                )
            } else {
                (
                    reqwest::header::HeaderName::from_static(if google {
                        "x-goog-api-key"
                    } else {
                        "x-api-key"
                    }),
                    HeaderValue::from_str(&self.secret)?,
                )
            };
            value.set_sensitive(true);
            headers.insert(key, value);
        }
        Ok(headers)
    }
    pub fn google_headers(&self) -> Result<HeaderMap> {
        self.headers(true)
    }
    pub fn anthropic_headers(&self) -> Result<HeaderMap> {
        self.headers(false)
    }
    pub fn ws_url_and_headers(&self, base_ws_url: &str) -> Result<(String, Vec<(String, String)>)> {
        anyhow::ensure!(
            self.is_valid(),
            "No live {} credentials configured for WebSocket",
            self.provider
        );
        let mut url = reqwest::Url::parse(base_ws_url)?;
        let mut headers = Vec::new();
        match self.provider {
            "google" => {
                if self.mode == "api_key" {
                    url.query_pairs_mut().append_pair("key", &self.secret);
                } else {
                    headers.push(("Authorization".into(), format!("Bearer {}", self.secret)));
                    if let Some(proj) = self
                        .extra_headers
                        .get("x-goog-user-project")
                        .and_then(|v| v.to_str().ok())
                    {
                        headers.push(("x-goog-user-project".into(), proj.to_owned()));
                    }
                }
            }
            "openai" => {
                headers.push(("Authorization".into(), format!("Bearer {}", self.secret)));
                headers.push(("OpenAI-Beta".into(), "realtime=v1".into()));
            }
            _ => {
                headers.push(("Authorization".into(), format!("Bearer {}", self.secret)));
            }
        }
        Ok((url.into(), headers))
    }
    pub fn redact_text(&self, text: &str) -> String {
        let mut out = if self.secret.is_empty() {
            text.to_owned()
        } else {
            text.replace(&self.secret, "[redacted]")
        };
        if out.contains("key=") {
            out = re!(r"(?i)([?&]key=)[^&\s]+")
                .replace_all(&out, "${1}[redacted]")
                .into_owned();
        }
        out
    }
    pub fn redacted_summary(&self) -> Value {
        let safe = |s: &str| {
            if self.secret.is_empty() {
                s.to_string()
            } else {
                s.replace(&self.secret, "[redacted]")
            }
        };
        let base = reqwest::Url::parse(&self.base_url)
            .ok()
            .map(|mut u| {
                let _ = u.set_username("");
                let _ = u.set_password(None);
                u.set_query(None);
                u.set_fragment(None);
                safe(u.as_str().trim_end_matches('/'))
            })
            .unwrap_or_default();
        json!({
            "provider": self.provider, "mode": self.mode,
            "configured": if self.is_valid() { "yes" } else { "no" },
            "source": safe(&self.source),
            "account": if self.account.is_empty() { "-".to_owned() } else { safe(&self.account) },
            "base_url": base, "notes": safe(&self.notes)
        })
    }
}

const KEYCHAIN_SERVICE_PREFIX: &str = "app.rikugan";
const LEGACY_KEYCHAIN_SERVICE_PREFIX: &str = "ai.mangowhois.rikugan";

fn service(provider: &str) -> String {
    format!("{KEYCHAIN_SERVICE_PREFIX}.{provider}")
}
fn legacy_service(provider: &str) -> String {
    format!("{LEGACY_KEYCHAIN_SERVICE_PREFIX}.{provider}")
}
async fn output(program: &str, args: &[&str], secs: u64) -> Option<String> {
    let out = tokio::time::timeout(
        Duration::from_secs(secs),
        Command::new(program).args(args).kill_on_drop(true).output(),
    )
    .await
    .ok()?
    .ok()?;
    let s = String::from_utf8(out.stdout).ok()?.trim().to_owned();
    (out.status.success() && !s.is_empty() && s != "(unset)").then_some(s)
}
pub async fn read_keychain_secret(provider: &str) -> Option<String> {
    if !cfg!(target_os = "macos") {
        return None;
    }
    for svc in [service(provider), legacy_service(provider)] {
        if let Some(secret) = output(
            "/usr/bin/security",
            &["find-generic-password", "-s", &svc, "-w"],
            8,
        )
        .await
        {
            return Some(secret);
        }
    }
    None
}
/// Keep -w last so security prompts on the terminal without putting a secret in argv.
pub async fn save_keychain_secret(provider: &str) -> Result<()> {
    let status = Command::new("/usr/bin/security")
        .args([
            "add-generic-password",
            "-U",
            "-a",
            "default",
            "-s",
            &service(provider),
            "-w",
        ])
        .status()
        .await?;
    anyhow::ensure!(status.success(), "Failed to write macOS Keychain");
    Ok(())
}
pub async fn delete_keychain_secret(provider: &str) -> Result<bool> {
    let mut removed = false;
    for svc in [service(provider), legacy_service(provider)] {
        let ok = Command::new("/usr/bin/security")
            .args(["delete-generic-password", "-s", &svc])
            .output()
            .await?
            .status
            .success();
        removed |= ok;
    }
    Ok(removed)
}
type Env = HashMap<String, String>;
fn var<'a>(env: &'a Env, key: &str) -> Option<&'a str> {
    env.get(key).map(|v| v.trim()).filter(|s| !s.is_empty())
}
fn read_json(p: &Path) -> Option<Value> {
    serde_json::from_slice(&std::fs::read(p).ok()?).ok()
}
fn keyring(mut c: AuthCredential, env: &Env, file: Option<&Path>, name: &str) -> AuthCredential {
    let path = file.or_else(|| var(env, "RIKUGAN_KEYRING_PATH").map(Path::new));
    if let Some(v) = path.and_then(|p| read_json(&crate::expand_home(p))) {
        let entry = &v["providers"][name];
        if let Some(key) = entry["apiKey"]
            .as_str()
            .map(str::trim)
            .filter(|k| !k.is_empty())
        {
            if let Some(url) = entry["baseUrl"].as_str().filter(|u| !u.trim().is_empty()) {
                c.base_url = url.trim().trim_end_matches('/').into()
            }
            return c.with_secret("api_key", key.into(), "keyring-file");
        }
    }
    c
}
fn cli_oauth(mut c: AuthCredential, home: PathBuf) -> Option<AuthCredential> {
    let dir = home.join(".gemini");
    let data = read_json(&dir.join("oauth_creds.json"))?;
    let token = data["access_token"].as_str()?.trim();
    c.expires_at = data["expiry_date"].as_f64().unwrap_or(0.) / 1000.;
    if token.is_empty() || c.expires_at > 0. && c.expires_at < crate::now() + 30. {
        return None;
    }
    c.account = read_json(&dir.join("google_accounts.json"))
        .and_then(|v| v["active"].as_str().map(String::from))
        .unwrap_or_default();
    Some(c.with_secret("bearer", token.into(), "google-oauth:gemini-cli"))
}
async fn adc(mut c: AuthCredential, env: &Env, vertex: bool) -> Option<AuthCredential> {
    let token = output(
        "gcloud",
        &["auth", "application-default", "print-access-token"],
        8,
    )
    .await?;
    c.account = output("gcloud", &["config", "get-value", "account"], 4)
        .await
        .unwrap_or_default();
    let project = match var(env, "GOOGLE_CLOUD_PROJECT") {
        Some(s) => Some(s.into()),
        None => output("gcloud", &["config", "get-value", "project"], 4).await,
    };
    if let Some(p) = project {
        if vertex {
            let loc = var(env, "GOOGLE_CLOUD_LOCATION").unwrap_or("global");
            c.base_url = format!(
                "https://aiplatform.googleapis.com/v1/projects/{p}/locations/{loc}/publishers/google"
            );
            c.notes = format!("Vertex AI ADC (project={p})");
        } else {
            c.extra_headers
                .insert("x-goog-user-project", HeaderValue::from_str(&p).ok()?);
        }
    }
    c.expires_at = crate::now() + 3000.;
    Some(c.with_secret("bearer", token, "google-oauth:gcloud-adc"))
}
pub async fn resolve_google_auth(
    env: &Env,
    file: Option<&Path>,
    mode: Option<&str>,
) -> AuthCredential {
    let mode = mode
        .or_else(|| var(env, "RIKUGAN_GOOGLE_AUTH"))
        .unwrap_or("auto")
        .trim()
        .to_ascii_lowercase();
    let mut c = AuthCredential::new("google", var(env, "GEMINI_BASE_URL").unwrap_or(GOOGLE_URL));
    if mode == "auto" {
        for key in ["GEMINI_API_KEY", "GOOGLE_API_KEY"] {
            if let Some(s) = var(env, key) {
                return c.with_secret("api_key", s.into(), &format!("env:{key}"));
            }
        }
        if file.is_some() {
            let kr = keyring(c.clone(), env, file, "gemini");
            if kr.is_valid() {
                return kr;
            }
        }
    }
    if matches!(mode.as_str(), "auto" | "keychain")
        && let Some(k) = read_keychain_secret("google").await
    {
        return c.with_secret("api_key", k, "keychain:rikugan.google");
    }
    if mode == "auto" {
        let env_kr = keyring(c.clone(), env, None, "gemini");
        if env_kr.is_valid() {
            return env_kr;
        }
    }
    if mode != "keychain" {
        if matches!(mode.as_str(), "auto" | "oauth" | "adc")
            && let Some(o) = std::env::home_dir().and_then(|home| cli_oauth(c.clone(), home))
        {
            return o;
        }
        if let Some(o) = adc(c.clone(), env, mode == "vertex").await {
            return o;
        }
    }
    if mode == "auto" {
        return keyring(c, env, file, "gemini");
    }
    c.source = format!("missing:{mode}");
    c.notes = "Run rikugan auth login google".into();
    c
}
pub async fn resolve_anthropic_auth(env: &Env, file: Option<&Path>) -> AuthCredential {
    let c = AuthCredential::new(
        "anthropic",
        var(env, "ANTHROPIC_BASE_URL").unwrap_or(ANTHROPIC_URL),
    );
    if let Some(s) = var(env, "ANTHROPIC_API_KEY") {
        return c.with_secret("api_key", s.into(), "env:ANTHROPIC_API_KEY");
    }
    if let Some(k) = read_keychain_secret("anthropic").await {
        return c.with_secret("api_key", k, "keychain:rikugan.anthropic");
    }
    keyring(c, env, file, "anthropic")
}
pub async fn resolve_openai_auth(env: &Env, file: Option<&Path>) -> AuthCredential {
    let c = AuthCredential::new("openai", var(env, "OPENAI_BASE_URL").unwrap_or(OPENAI_URL));
    if let Some(s) = var(env, "OPENAI_API_KEY") {
        return c.with_secret("bearer", s.into(), "env:OPENAI_API_KEY");
    }
    if let Some(k) = read_keychain_secret("openai").await {
        return c.with_secret("bearer", k, "keychain:rikugan.openai");
    }
    let mut kr = keyring(c, env, file, "openai");
    if kr.is_valid() {
        kr.mode = "bearer";
    }
    kr
}
#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn google_env_precedence() {
        let env = Env::from([
            ("GOOGLE_API_KEY".into(), "second".into()),
            ("GEMINI_API_KEY".into(), "first".into()),
        ]);
        let c = resolve_google_auth(&env, None, None).await;
        assert!(c.is_valid());
        assert_eq!(c.source, "env:GEMINI_API_KEY");
        assert_eq!(c.google_headers().unwrap()["x-goog-api-key"], "first");
    }
    #[test]
    fn keyring_fallback() {
        let path = tempfile::NamedTempFile::new().unwrap();
        std::fs::write(
            path.path(),
            json!({"providers":{"gemini":{"apiKey":"local","baseUrl":"http://localhost/"}}})
                .to_string(),
        )
        .unwrap();
        let c = keyring(
            AuthCredential::new("google", GOOGLE_URL),
            &Env::new(),
            Some(path.path()),
            "gemini",
        );
        assert_eq!(c.source, "keyring-file");
        assert_eq!(c.base_url, "http://localhost");
        assert_eq!(c.secret, "local");
    }
}
