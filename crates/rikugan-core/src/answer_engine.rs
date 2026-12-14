static CHITCHAT: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
    regex::Regex::new(r#"(?i)^(?:okay|ok|sure|yeah|yes|no|right|got it|makes sense|sounds good|thank you|thanks|alright|all right|uh-huh|mm-hmm|great|cool|awesome|perfect|one second|hold on)[.!?\s]*$"#).expect("static pattern")
});
static QUESTION_CUE: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
    regex::Regex::new(r#"(?i)\?|\b(?:how|what|why|when|where|which|can you|could you|tell me|walk me through|describe|explain|share|give me an example|have you ever|what was|how did you|how would you|talk about|experience with|conflict|challenge|example|balance|prevent|design|prove|seed|leverage)\b"#).expect("static pattern")
});
use crate::{
    config::{FLASH, HAIKU, RikuganConfig},
    context_harvester::{ContextHarvester, HotContext, tokenize},
    elapsed_ms,
    http_client::{HttpClient, generation, payload, payload_with_image},
    prompt_injector::*,
    protocol::{ParsedAnswer, RecommendedBranch, parse_speak_first},
    tail,
};
use anyhow::{Result, ensure};
use serde_json::json;
use std::{collections::HashSet, sync::Arc, time::Instant};
use tokio::{sync::watch, task::AbortHandle};
use tokio_util::task::AbortOnDropHandle;

pub fn is_answerable_turn(s: &str) -> bool {
    s.split_whitespace().nth(3).is_some()
        && !CHITCHAT.is_match(s.trim())
        && !is_thinking_pause_or_backchannel(s)
}
pub fn is_speculative_candidate(s: &str) -> bool {
    s.split_whitespace().nth(5).is_some()
        && QUESTION_CUE.is_match(s)
        && !is_thinking_pause_or_backchannel(s)
}

/// Checks whether the current interviewer utterance matches the previous turn's
/// predicted `next_q` with >=65% lexical overlap (rejecting polarity/pivot cues).
pub fn match_predicted_next_q(prev_next_q: &str, current_q: &str) -> bool {
    let low = current_q.to_ascii_lowercase();
    if ["instead", "except", "not ", "never", "without", "actually"]
        .iter()
        .any(|p| low.contains(p) && !prev_next_q.to_ascii_lowercase().contains(p))
    {
        return false;
    }
    let a: HashSet<_> = tokenize(prev_next_q).into_iter().collect();
    let b: HashSet<_> = tokenize(current_q).into_iter().collect();
    if a.len() < 3 || b.len() < 3 {
        return false;
    }
    let overlap = a.intersection(&b).count();
    let denom = a.len().min(b.len());
    overlap * 100 >= denom * 65 && overlap * 100 >= b.len() * 50
}
pub fn speculative_matches_final(spec: &str, question: &str) -> bool {
    let tail = question
        .chars()
        .skip(spec.chars().count())
        .collect::<String>()
        .to_lowercase();
    if ["instead", "except", "not ", "never", "without", "actually"]
        .iter()
        .any(|p| tail.contains(p))
    {
        return false;
    }
    let a: HashSet<_> = tokenize(spec).into_iter().collect();
    let b: HashSet<_> = tokenize(question).into_iter().collect();
    !b.is_empty() && a.intersection(&b).count() * 100 >= b.len() * 72
}
#[derive(Debug, Default)]
pub struct AnswerResult {
    pub parsed: ParsedAnswer,
    pub ttft_ms: f64,
    pub total_ms: f64,
    pub speculative_hit: bool,
    pub cache_read_tokens: u64,
    pub cache_creation_tokens: u64,
    pub backend: String,
    pub tier: String,
}
pub struct AnswerInput<'a> {
    pub question: &'a str,
    pub hot: &'a HotContext,
    pub turns: &'a [String],
    pub speaker: &'a str,
    pub context: &'a ContextHarvester,
    pub force_card: bool,
    pub vision_jpeg: Option<&'a [u8]>,
}
type Task = AbortOnDropHandle<Result<AnswerResult>>;
struct Slot {
    query: String,
    fast: Task,
    refine: Option<Task>,
    updates: watch::Receiver<Option<ParsedAnswer>>,
}
pub struct AnswerEngine {
    cfg: Arc<RikuganConfig>,
    client: HttpClient,
    system: Arc<str>,
    pub fast_model: String,
    pub refine_model: Option<String>,
    spec: Option<Slot>,
    refinement: Option<AbortHandle>,
    pub recent_openers: Vec<String>,
}
impl Drop for AnswerEngine {
    fn drop(&mut self) {
        self.cancel_refinement()
    }
}
impl AnswerEngine {
    pub fn new(client: HttpClient, cfg: Arc<RikuganConfig>) -> Result<Self> {
        let model = &cfg.answer_model;
        let reasoning = ["neon", "hydrogen", "carbon", "pro", "sonnet"]
            .iter()
            .any(|s| model.to_lowercase().contains(s));
        let fast_model =
            if cfg.answer_provider == "gemini" && reasoning && !cfg.fast_answer_model.is_empty() {
                cfg.fast_answer_model.clone()
            } else {
                model.clone()
            };
        let refine_model = (cfg.enable_refine && fast_model != *model).then(|| model.clone());
        Ok(Self {
            cfg,
            client,
            fast_model,
            refine_model,
            system: load_prompt_template("answer_aws_star.md")?.into(),
            spec: None,
            refinement: None,
            recent_openers: vec![],
        })
    }
    pub fn cancel_refinement(&mut self) {
        if let Some(h) = self.refinement.take() {
            h.abort()
        }
    }
    pub fn cancel_speculative(&mut self) {
        self.spec = None
    }
    pub fn record_opener(&mut self, s: &str) {
        let lower = s.trim().to_lowercase();
        let markers = [
            "honestly",
            "actually",
            "you know",
            "to be fair",
            "to be honest",
            "looking back",
            "fair point",
            "good question",
            "got it",
            "i see",
            "well",
            "right",
            "so",
        ];
        let opener = if let Some(marker) = markers.into_iter().find(|m| lower.starts_with(m)) {
            marker
                .split_whitespace()
                .map(|s| format!("{}{}", s[..1].to_uppercase(), &s[1..]))
                .collect::<Vec<_>>()
                .join(" ")
        } else {
            s.split_whitespace()
                .take(2)
                .collect::<Vec<_>>()
                .join(" ")
                .trim_end_matches([',', '!', '.', '?'])
                .into()
        };
        if !opener.is_empty()
            && !self
                .recent_openers
                .iter()
                .any(|o| o.eq_ignore_ascii_case(&opener))
        {
            if self.recent_openers.len() == 16 {
                self.recent_openers.remove(0);
            }
            self.recent_openers.push(opener)
        }
    }
    fn start(&self, input: &AnswerInput<'_>, refine: bool) -> Slot {
        let AnswerInput {
            question: q,
            hot,
            turns,
            speaker,
            context,
            force_card,
            vision_jpeg,
        } = *input;
        let lock = detect_active_project(turns, q, &context.harness);
        let stage = detect_interview_stage(turns, q, lock.as_ref());
        let mut message = build_structured_answer_user_message(
            q,
            hot,
            turns,
            speaker,
            force_card,
            &self.recent_openers,
            &context.harness,
        );
        if vision_jpeg.is_some() {
            message.push_str("\n\n[LIVE SCREEN / WHITEBOARD FRAME ATTACHED]\nInspect the attached image of the active whiteboard, code editor, or slide deck and reference exact visible symbols, architecture blocks, or constraints where relevant.");
        }
        let banned = if self.recent_openers.is_empty() {
            "Got it, Honestly".into()
        } else {
            tail(&self.recent_openers, 8).join(", ")
        };
        let short = format!(
            "{}\n\n[HOT EVIDENCE]\n{}\n\n[RECENT (last 10 turns)]\n{}\n\n[BANNED OPENERS]\n{banned}\n\n[CURRENT {speaker} UTTERANCE]\n{q}",
            message
                .split("[HOT CONTEXT EVIDENCE]")
                .next()
                .unwrap_or_default(),
            hot.format_for_prompt(1000),
            tail(turns, 10).join("\n")
        );
        let request = Arc::new(Request {
            client: self.client.clone(),
            cfg: self.cfg.clone(),
            system: self.system.clone(),
            facts: format!("[PINNED FACT SHEET]\n{}", context.pinned_fact_sheet),
            speaker: speaker.into(),
            stage,
            message,
            short,
            vision_jpeg: vision_jpeg.map(|b| Arc::new(b.to_vec())),
        });
        let (tx, updates) = watch::channel(None);
        let spawn = |model: String, tx: Option<watch::Sender<_>>, deep: bool| {
            let request = request.clone();
            AbortOnDropHandle::new(tokio::spawn(async move {
                request.run(&model, tx.as_ref(), deep).await
            }))
        };
        let fast = spawn(self.fast_model.clone(), Some(tx), false);
        let refine = self
            .refine_model
            .as_ref()
            .filter(|_| refine)
            .map(|m| spawn(m.clone(), None, true));
        Slot {
            query: q.into(),
            fast,
            refine,
            updates,
        }
    }
    pub fn start_speculative(&mut self, input: AnswerInput<'_>) {
        if !self.cfg.enable_speculative
            || !(self.cfg.google_auth.is_valid() || self.cfg.anthropic_auth.is_valid())
            || !is_speculative_candidate(input.question)
            || self
                .spec
                .as_ref()
                .is_some_and(|s| speculative_matches_final(&s.query, input.question))
        {
            return;
        }
        self.spec = Some(self.start(&input, true));
    }
    pub async fn commit_answer(
        &mut self,
        input: AnswerInput<'_>,
        mut partial: impl FnMut(&ParsedAnswer, f64),
        refined: Option<tokio::sync::oneshot::Sender<AnswerResult>>,
    ) -> Result<AnswerResult> {
        self.cancel_refinement();
        ensure!(
            self.cfg.google_auth.is_valid() || self.cfg.anthropic_auth.is_valid(),
            "No live Google or Anthropic credentials configured"
        );
        let start = Instant::now();
        let spec = self
            .spec
            .take()
            .filter(|s| !input.force_card && speculative_matches_final(&s.query, input.question));
        let mut hit = spec.is_some();
        let mut slot = spec.unwrap_or_else(|| self.start(&input, refined.is_some()));
        loop {
            let mut first = None;
            while slot.updates.changed().await.is_ok() {
                if let Some(p) = slot.updates.borrow_and_update().as_ref()
                    && !p.no_card
                    && !p.say.is_empty()
                {
                    partial(p, *first.get_or_insert_with(|| elapsed_ms(start)));
                }
            }
            let result = (&mut slot.fast)
                .await
                .map_err(anyhow::Error::from)
                .and_then(|r| r);
            if hit
                && result
                    .as_ref()
                    .ok()
                    .is_none_or(|r| r.parsed.no_card && QUESTION_CUE.is_match(input.question))
            {
                hit = false;
                slot = self.start(&input, refined.is_some());
                continue;
            }
            let mut res = result?;
            if hit {
                res.speculative_hit = true;
                res.total_ms = elapsed_ms(start);
                res.ttft_ms = first.unwrap_or(res.total_ms);
                if !res.parsed.no_card {
                    partial(&res.parsed, res.ttft_ms)
                }
            }
            if !res.parsed.no_card && !res.parsed.say.is_empty() {
                self.record_opener(&res.parsed.say);
                if let (Some(sender), Some(task)) = (refined, slot.refine) {
                    let waiter = tokio::spawn(async move {
                        if let Ok(Ok(r)) = task.await
                            && !r.parsed.no_card
                            && !r.parsed.say.is_empty()
                        {
                            let _ = sender.send(r);
                        }
                    });
                    self.refinement = Some(waiter.abort_handle());
                }
            }
            return Ok(res);
        }
    }
}

struct Request {
    client: HttpClient,
    cfg: Arc<RikuganConfig>,
    system: Arc<str>,
    facts: String,
    speaker: String,
    stage: InterviewStage,
    message: String,
    short: String,
    vision_jpeg: Option<Arc<Vec<u8>>>,
}
type Updates = watch::Sender<Option<ParsedAnswer>>;
impl Request {
    async fn run(
        &self,
        model: &str,
        updates: Option<&Updates>,
        deep: bool,
    ) -> Result<AnswerResult> {
        let g = self.cfg.google_auth.is_valid();
        let a = self.cfg.anthropic_auth.is_valid();
        if g && (self.cfg.answer_provider == "gemini" || !a) {
            let model = if self.cfg.answer_provider == "gemini" {
                model
            } else {
                FLASH
            };
            let r = if model.to_lowercase().contains("flash") && !deep {
                self.fanout(model, updates).await
            } else {
                self.stream(model, updates, true, false).await
            };
            if r.is_ok() || !a {
                return r;
            }
        }
        let fallback = self.cfg.answer_provider == "gemini";
        self.stream(
            if fallback { HAIKU } else { model },
            updates,
            false,
            fallback,
        )
        .await
    }
    async fn stream(
        &self,
        model: &str,
        updates: Option<&Updates>,
        google: bool,
        fallback: bool,
    ) -> Result<AnswerResult> {
        let img = self.vision_jpeg.as_deref().map(Vec::as_slice);
        let (auth, body, provider) = if google {
            (
                &self.cfg.google_auth,
                payload_with_image(
                    &format!("{}\n\n{}", self.system, self.facts),
                    &self.message,
                    img,
                    generation(model, 1800, 0.2),
                ),
                "gemini",
            )
        } else {
            let user_content = if let Some(jpeg) = img {
                use base64::{Engine, engine::general_purpose::STANDARD};
                json!([
                    {"type":"image","source":{"type":"base64","media_type":"image/jpeg","data":STANDARD.encode(jpeg)}},
                    {"type":"text","text":self.message}
                ])
            } else {
                json!(self.message)
            };
            (
                &self.cfg.anthropic_auth,
                json!({
                    "model": model, "max_tokens": 560, "stream": true,
                    "thinking": {"type":"disabled"},
                    "system": [
                        {"type":"text","text":self.system},
                        {"type":"text","text":self.facts,"cache_control":{"type":"ephemeral"}}
                    ],
                    "messages":[{"role":"user","content":user_content}]
                }),
                "anthropic",
            )
        };
        let mut first = None;
        let r = self
            .client
            .stream(auth, model, body, 35, |s, ms| {
                let p = parse_speak_first(s);
                if !p.no_card && !p.say.is_empty() {
                    first.get_or_insert(ms);
                    if let Some(tx) = updates {
                        tx.send_replace(Some(p));
                    }
                }
            })
            .await?;
        let mut parsed = parse_speak_first(r.text.trim());
        if !parsed.no_card && parsed.stage.is_empty() {
            parsed.stage = self.stage.name.into();
            if parsed.next_q.is_empty() {
                parsed.next_q = self.stage.predicted_followups[0].clone()
            }
        }
        let tier = if fallback {
            "FALLBACK"
        } else if model.contains("neon") {
            "NEON ★"
        } else {
            "LIVE"
        };
        Ok(AnswerResult {
            parsed,
            ttft_ms: first.unwrap_or(r.total),
            total_ms: r.total,
            cache_read_tokens: r.read,
            cache_creation_tokens: r.created,
            backend: format!("{provider}:{model}"),
            tier: tier.into(),
            ..Default::default()
        })
    }
    async fn fanout(&self, model: &str, updates: Option<&Updates>) -> Result<AnswerResult> {
        let start = Instant::now();
        let interviewer_label = &self.speaker;
        let full_sys_facts = &self.facts;
        let voice_rules = r#"SPOKEN VOICE (WARM, BREATHABLE, ANTI-SLUR COLLEAGUE — EASY TO SPEAK CLEARLY ON ZOOM):
- Sound like a smart, warm, grounded future teammate chatting naturally on Zoom — polite, flexible, low-ego, and easy to trust.
- BREATHABLE PACE & ANTI-SLUR RULE: Keep every sentence <=15 words with natural comma pauses; pack AT MOST 1-2 proper nouns per sentence so pronunciation never slurs aloud. Prefer crisp everyday words ('main blocker', 'hard check in code', 'blocks bad outputs', 'builds trust') over tongue-twisters.
- NEVER use stiff corporate/essay phrasing ('aligns with my core ambition', 'deterministic framework', 'facilitate', 'empirical', 'utilize', 'ensure compliance', 'suboptimal').
- DO use natural warm everyday English with contractions ('I'd', 'I've', 'that's', 'we'd') and flexible human bridges ('That's a really fair question', 'To be totally transparent', 'depending on what the team needs', 'ran into', 'stepped back', 'ended up').
- STRICT: NO em-dashes or en-dashes, NO 'Got it', NO banned openers; ground EVERY fact strictly in the Fact Sheet or Hot Evidence; NEVER invent numbers.
- CROSS-PROJECT ENTITY BOUNDARY: NEVER blend facts, stacks, or metrics across different projects! If [ACTIVE TOPIC LOCK] is present, stay 100% on that project.
- STRICT KOREAN SCRIPT: In ko/quick_ko fields output ONLY natural Korean (해요체) + necessary English tech terms. NEVER mix unrelated foreign words.
"#;
        let quick_sys = format!(
            r#"You are speaking as the candidate from [PINNED FACT SHEET] chatting live with {interviewer_label}.
{voice_rules}Write ONE warm, natural, flexible opening line (<=14 words) that buys 2 seconds gracefully like a likable senior teammate thinking aloud.
Output compact JSON ONLY: {{"quick":"<1 warm natural spoken English opener <=14 words>","quick_ko":"<자연스럽고 부드러운 한 줄 한국어 뜻 (해요체)>"}}"#
        );
        let yes_sys = format!(
            r#"You are speaking as the candidate from [PINNED FACT SHEET] chatting live with {interviewer_label}.
{voice_rules}Generate the strongest AFFIRMATIVE spoken answer strictly following B->C->D->R + Contribution Bridge: (B) business stakes -> (C) customer/stakeholder alignment -> (D) concrete technical depth/guardrail -> (R) verified outcome & how this helps the target team in L2 context. Keep locked on ONE project if [ACTIVE TOPIC LOCK] is present.
{full_sys_facts}
Output compact JSON ONLY: {{"text":"<1-2 warm, natural spoken English sentences <=26 words>","ko":"<자연스럽고 부드러운 한국어 뜻 (해요체)>","points":["<B->C or D->R concrete proof <=13 words>","<target-team contribution angle or verified metric <=13 words>"],"recommended":"yes|no|ask"}}"#
        );
        let no_sys = format!(
            r#"You are speaking as the candidate from [PINNED FACT SHEET] chatting live with {interviewer_label}.
{voice_rules}Generate a DISTINCT, warm, candid, low-ego boundary, honest trade-off, or gentle flexible pushback ON THE SAME TOPIC — NEVER repeat the positive pitch and NEVER sound defensive or rigid! Use warm human phrasing like 'To be totally transparent, ...', 'The real trade-off there is...', 'I'd gently push back there, just because...'.
{full_sys_facts}
Output compact JSON ONLY: {{"text":"<1-2 warm candid low-ego spoken English sentences <=24 words>","ko":"<자연스럽고 부드러운 한국어 뜻 (해요체)>"}}"#
        );
        let ask_sys = format!(
            r#"You are speaking as the candidate from [PINNED FACT SHEET] chatting live with {interviewer_label}.
{voice_rules}Ask ONE warm, sharp, role-calibrated clarifying or probing question back that shows ownership and customer obsession.
Output compact JSON ONLY: {{"text":"<1 warm natural spoken English question <=15 words>","ko":"<자연스럽고 부드러운 한국어 뜻 (해요체)>"}}"#
        );
        let next_sys = format!(
            r#"You are a real-time interview strategist coaching the candidate from [PINNED FACT SHEET] live with {interviewer_label}.
{voice_rules}Predict the SINGLE most likely immediate follow-up question the interviewer will ask right after this turn (grounded in the active project, interview stage, and loaded company rubric), AND draft ONE crisp <=18-word B->C->D->R spoken English answer grounded strictly in [PINNED FACT SHEET].
{full_sys_facts}
Output compact JSON ONLY: {{"next_q":"<most likely next interviewer follow-up <=16 words>","next_q_ko":"<예상 꼬리질문 한국어>","next_a":"<1 crisp spoken English answer <=18 words>","next_a_ko":"<예상 답변 한국어 뜻 (해요체)>"}}"#
        );
        let img = self.vision_jpeg.as_deref().map(Vec::as_slice);
        let call = async |system: String,
                          user: &str,
                          max: u32,
                          attach_img: bool|
               -> Result<ParsedAnswer> {
            let mut cfg = generation(model, max, 0.25);
            cfg["responseMimeType"] = json!("application/json");
            let req_body = if attach_img {
                payload_with_image(&system, user, img, cfg)
            } else {
                payload(&system, user, cfg)
            };
            let text = self
                .client
                .generate(&self.cfg.google_auth, model, req_body, 35)
                .await?;
            ensure!(!text.trim().is_empty(), "Empty answer branch");
            Ok(parse_speak_first(&text))
        };
        let quick = async {
            let mut p = call(quick_sys, &self.short, 120, false)
                .await
                .unwrap_or_default();
            if p.quick.is_empty() {
                p.quick = p.say.clone();
                p.quick_ko = p.say_ko.clone()
            }
            let ttft = (!p.quick.is_empty()).then(|| elapsed_ms(start));
            if ttft.is_some()
                && let Some(tx) = updates
            {
                tx.send_replace(Some(p.clone()));
            }
            (p, ttft)
        };
        let ((quick, first), yes, no, ask, next) = tokio::join!(
            quick,
            call(yes_sys, &self.message, 300, true),
            call(no_sys, &self.message, 240, true),
            call(ask_sys, &self.short, 150, true),
            call(next_sys, &self.short, 240, true)
        );
        if no.is_err()
            && ask.is_err()
            && let Err(error) = yes
        {
            return Err(error);
        }
        let (y, n, a, nx) = (
            yes.unwrap_or_default(),
            no.unwrap_or_default(),
            ask.unwrap_or_default(),
            next.unwrap_or_default(),
        );
        let mut parsed = ParsedAnswer {
            recommended: y.recommended,
            quick: quick.quick,
            quick_ko: quick.quick_ko,
            yes: y.say,
            yes_ko: y.say_ko,
            no: n.say,
            no_ko: n.say_ko,
            ask: a.say,
            ask_ko: a.say_ko,
            points: y.points,
            stage: self.stage.name.into(),
            next_q: if nx.next_q.is_empty() {
                self.stage.predicted_followups[0].clone()
            } else {
                nx.next_q
            },
            next_q_ko: nx.next_q_ko,
            next_a: nx.next_a,
            next_a_ko: nx.next_a_ko,
            no_card: y.no_card,
            ..Default::default()
        };
        if self.stage.name == "REVERSE_QA" && parsed.yes.is_empty() && !parsed.ask.is_empty() {
            parsed.recommended = RecommendedBranch::Ask
        }
        parsed.choose_branch();
        ensure!(
            parsed.no_card || !parsed.say.is_empty(),
            "No usable answer branches"
        );
        let total_ms = elapsed_ms(start);
        Ok(AnswerResult {
            parsed,
            ttft_ms: first.unwrap_or(total_ms),
            total_ms,
            backend: format!("gemini:{model}:5x-parallel"),
            tier: "3-SET ⚡".into(),
            ..Default::default()
        })
    }
}
