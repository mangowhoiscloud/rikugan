use crate::{auth::AuthCredential, elapsed_ms};
use anyhow::{Result, ensure};
use reqwest::{Client, Response, header::HeaderMap};
use serde_json::{Value, json};
use std::time::{Duration, Instant};

#[cfg(test)]
pub(crate) type Mock = std::sync::Arc<dyn Fn(wiremock::Request) -> Response + Send + Sync>;

/// Clones share reqwest's HTTP/2 pool. No cross-origin redirects with provider headers.
#[derive(Clone)]
pub struct HttpClient {
    client: Client,
    #[cfg(test)]
    pub(crate) mock: Option<Mock>,
}
impl HttpClient {
    pub fn new() -> Result<Self> {
        Ok(Self {
            client: Client::builder()
                .use_rustls_tls()
                .redirect(reqwest::redirect::Policy::none())
                .connect_timeout(Duration::from_secs(4))
                .pool_max_idle_per_host(16)
                .build()?,
            #[cfg(test)]
            mock: None,
        })
    }
    pub(crate) async fn post(
        &self,
        url: String,
        headers: HeaderMap,
        body: Value,
        seconds: u64,
    ) -> Result<Response> {
        let req = self
            .client
            .post(url)
            .headers(headers)
            .json(&body)
            .timeout(Duration::from_secs(seconds))
            .build()
            .map_err(reqwest::Error::without_url)?;
        #[cfg(test)]
        if let Some(mock) = &self.mock {
            let request = wiremock::Request {
                url: req.url().clone(),
                method: req.method().clone(),
                headers: req.headers().clone(),
                body: req
                    .body()
                    .and_then(|b| b.as_bytes())
                    .unwrap_or_default()
                    .to_vec(),
            };
            tokio::task::yield_now().await;
            return Ok(mock(request).error_for_status()?);
        }
        Ok(self
            .client
            .execute(req)
            .await
            .and_then(Response::error_for_status)
            .map_err(reqwest::Error::without_url)?)
    }
    pub(crate) async fn generate(
        &self,
        auth: &AuthCredential,
        model: &str,
        body: Value,
        seconds: u64,
    ) -> Result<String> {
        let res = self
            .post(
                format!("{}/models/{model}:generateContent", auth.base_url),
                auth.google_headers()?,
                body,
                seconds,
            )
            .await?;
        Ok(gemini_text(&res.json().await?))
    }
    pub(crate) async fn stream(
        &self,
        auth: &AuthCredential,
        model: &str,
        body: Value,
        seconds: u64,
        mut delta: impl FnMut(&str, f64),
    ) -> Result<StreamResult> {
        let start = Instant::now();
        let google = auth.provider == "google";
        let (url, headers) = if google {
            (
                format!(
                    "{}/models/{model}:streamGenerateContent?alt=sse",
                    auth.base_url
                ),
                auth.google_headers()?,
            )
        } else {
            (
                format!("{}/messages", auth.base_url),
                auth.anthropic_headers()?,
            )
        };
        let mut res = self.post(url, headers, body, seconds).await?;
        let mut out = StreamResult::default();
        let mut buf = Vec::new();
        'stream: loop {
            match res.chunk().await.map_err(reqwest::Error::without_url)? {
                Some(chunk) => buf.extend_from_slice(&chunk),
                None if buf.is_empty() => break,
                None => buf.push(b'\n'),
            }
            ensure!(buf.len() <= 4_000_000, "SSE line exceeds limit");
            let mut consumed = 0;
            for line in buf.split_inclusive(|b| *b == b'\n') {
                if !line.ends_with(b"\n") {
                    break;
                }
                consumed += line.len();
                let Some(data) = std::str::from_utf8(line)?
                    .strip_prefix("data:")
                    .map(str::trim)
                else {
                    continue;
                };
                if data == "[DONE]" {
                    break 'stream;
                }
                let Ok(event) = serde_json::from_str::<Value>(data) else {
                    continue;
                };
                ensure!(
                    event.get("error").is_none(),
                    "Provider returned a streaming error"
                );
                let piece = if google {
                    if let Some(n) = event["usageMetadata"]["cachedContentTokenCount"].as_u64() {
                        out.read = n
                    }
                    gemini_text(&event)
                } else if event["type"] == "message_start" {
                    let usage = &event["message"]["usage"];
                    out.read = usage["cache_read_input_tokens"]
                        .as_u64()
                        .unwrap_or_default();
                    out.created = usage["cache_creation_input_tokens"]
                        .as_u64()
                        .unwrap_or_default();
                    continue;
                } else if event["type"] == "content_block_delta"
                    && event["delta"]["type"] == "text_delta"
                {
                    event["delta"]["text"].as_str().unwrap_or_default().into()
                } else {
                    continue;
                };
                if !piece.is_empty() {
                    let ms = elapsed_ms(start);
                    if out.text.is_empty() {
                        out.ttft = ms
                    }
                    out.text.push_str(&piece);
                    ensure!(out.text.len() <= 1_000_000, "Stream exceeds limit");
                    delta(out.text.trim(), ms);
                }
            }
            buf.drain(..consumed);
        }
        ensure!(!out.text.trim().is_empty(), "No text in provider stream");
        out.total = elapsed_ms(start);
        Ok(out)
    }
}
#[derive(Default)]
pub(crate) struct StreamResult {
    pub text: String,
    pub ttft: f64,
    pub total: f64,
    pub read: u64,
    pub created: u64,
}
fn gemini_text(v: &Value) -> String {
    v["candidates"]
        .as_array()
        .into_iter()
        .flatten()
        .flat_map(|c| c["content"]["parts"].as_array().into_iter().flatten())
        .filter(|p| p["thought"] != true)
        .filter_map(|p| p["text"].as_str())
        .collect()
}
pub(crate) fn generation(model: &str, max: u32, temp: f32) -> Value {
    let mut v = json!({"temperature":temp,"maxOutputTokens":max});
    let m = model.to_ascii_lowercase();
    if ["neon", "hydrogen", "carbon", "gemini-4"]
        .iter()
        .any(|s| m.contains(s))
    {
        v["thinkingConfig"] = json!({"thinkingLevel":"LOW"})
    } else if m.contains("lite") {
        v["thinkingConfig"] = json!({"thinkingLevel":"MINIMAL"})
    } else if m.contains("flash") {
        v["thinkingConfig"] = json!({"thinkingBudget":0})
    }
    v
}
pub(crate) fn payload(system: &str, user: &str, config: Value) -> Value {
    payload_with_image(system, user, None, config)
}

pub(crate) fn payload_with_image(
    system: &str,
    user: &str,
    image_jpeg: Option<&[u8]>,
    config: Value,
) -> Value {
    let mut parts = vec![json!({"text": user})];
    if let Some(jpeg) = image_jpeg
        && !jpeg.is_empty()
    {
        use base64::{Engine, engine::general_purpose::STANDARD};
        parts.push(json!({
            "inlineData": {
                "mimeType": "image/jpeg",
                "data": STANDARD.encode(jpeg)
            }
        }));
    }
    json!({
        "systemInstruction": {"parts": [{"text": system}]},
        "contents": [{"role": "user", "parts": parts}],
        "generationConfig": config
    })
}
