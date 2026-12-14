use crate::{
    config::{FLASH, HAIKU, RikuganConfig},
    http_client::{HttpClient, generation, payload},
    prompt_injector::load_prompt_template,
};
use anyhow::{Result, bail};
use serde_json::json;
use std::sync::Arc;

#[derive(Default, Debug)]
pub struct TranslationResult {
    pub korean: String,
    pub ttft_ms: f64,
    pub total_ms: f64,
    pub backend: String,
}
#[derive(Clone)]
pub struct StreamingTranslator {
    client: HttpClient,
    cfg: Arc<RikuganConfig>,
    system: String,
}
impl StreamingTranslator {
    pub fn new(client: HttpClient, cfg: Arc<RikuganConfig>) -> Result<Self> {
        let system = if cfg.asr_language == "ko" {
            "You are a simultaneous Korean-to-English interpreter for a live software engineering meeting. Translate ONLY Korean text inside <src>...</src> into natural spoken English. Never echo tags, explain or use em-dashes.".into()
        } else {
            load_prompt_template("translate_ko.md")?
        };
        Ok(Self {
            client,
            cfg,
            system,
        })
    }
    pub async fn translate_stream(
        &self,
        text: &str,
        mut delta: impl FnMut(&str),
    ) -> Result<TranslationResult> {
        let c = &self.cfg;
        let text = text.trim();
        if text.is_empty() {
            return Ok(TranslationResult {
                backend: "noop".into(),
                ..Default::default()
            });
        }
        let tag = if c.asr_language == "ko" { "src" } else { "en" };
        let user = format!("<{tag}>{text}</{tag}>");
        let google = c.translate_provider == "gemini";
        if c.google_auth.is_valid() && (google || !c.anthropic_auth.is_valid()) {
            let model = if google { &c.translate_model } else { FLASH };
            let body = payload(&self.system, &user, generation(model, 220, 0.1));
            match self
                .client
                .stream(&c.google_auth, model, body, 15, |s, _| delta(s))
                .await
            {
                Ok(r) => {
                    return Ok(TranslationResult {
                        korean: r.text.trim().into(),
                        ttft_ms: r.ttft,
                        total_ms: r.total,
                        backend: format!("gemini:{model}"),
                    });
                }
                Err(e) if !c.anthropic_auth.is_valid() => return Err(e),
                Err(_) => (),
            }
        }
        if !c.anthropic_auth.is_valid() {
            bail!("No live Google or Anthropic credentials configured for translation")
        }
        let model = if google { HAIKU } else { &c.translate_model };
        let body = json!({"model":model,"max_tokens":180,"stream":true,"thinking":{"type":"disabled"},"system":self.system,"messages":[{"role":"user","content":user}]});
        let r = self
            .client
            .stream(&c.anthropic_auth, model, body, 15, |s, _| delta(s))
            .await?;
        Ok(TranslationResult {
            korean: r.text.trim().into(),
            ttft_ms: r.ttft,
            total_ms: r.total,
            backend: format!("anthropic:{model}"),
        })
    }
}
