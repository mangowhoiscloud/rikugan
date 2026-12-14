static FOLLOWUP: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
    regex::Regex::new(r#"(?i)\b(?:could\s+you\s+repeat|did\s+not\s+quite\s+catch|didn'?t\s+quite\s+catch|which\s+project|in\s+relation\s+to|from\s+the\s+top|tell\s+(?:me\s+)?a\s+bit\s+about\s+it|tell\s+me\s+more|elaborate|pick\s+(?:a|up)\s+project|challenges?|how\s+did\s+you\s+overcome|what\s+kind\s+of\s+technolog|what\s+was\s+the\s+use\s+case|was\s+that|repeat\s+that|sorry)\b"#).expect("static pattern")
});
static REPEAT_REQUEST: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
    regex::Regex::new(r#"(?i)\b(?:could\s+you\s+repeat|repeat\s+that|did\s+not\s+quite\s+catch|didn'?t\s+quite\s+catch|didn'?t\s+catch\s+that|say\s+that\s+again|come\s+again|pardon|not\s+a\s+problem,?\s+but)\b"#).expect("static pattern")
});
static CONFIRM_ASSIST: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
    regex::Regex::new(r#"(?i)\b(?:so\s+you\s+(?:prefer|mean|like|want|worked)|you'?re\s+saying|is\s+that\s+right|right\s*\?|correct\s*\?|am\s+i\s+understanding|that\s+way\s+you\s+can)\b"#).expect("static pattern")
});
static QA_PROMPT: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
    regex::Regex::new(r#"(?i)\b(?:any\s+other\s+questions?|any\s+questions?\s+(?:for\s+me|i\s+can)|anything\s+(?:else\s+)?i\s+can\s+(?:tell|answer|help|share)|what\s+questions?\s+do\s+you\s+have)\b"#).expect("static pattern")
});
static SYSTEM_DESIGN: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
    regex::Regex::new(r#"(?i)\b(?:system\s+design|architect(?:ure)?|design\s+an?\s+(?:agent|system|workflow|service)|idempoten(?:t|cy)|timeout|retry|rate\s+limit|scale|latency|voice\s+agent|supervis(?:or|ory)|guardrail|pii|refund|escalat(?:e|ion)|lifecycle|regression)\b"#).expect("static pattern")
});
static PLAN_BUILD_REVIEW: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
    regex::Regex::new(r#"(?i)\b(?:implement|write\s+code|live\s+cod|build\s+phase|review\s+round|refactor|debug|edge\s+case|production\s+readiness|what\s+would\s+you\s+(?:cut|improve|harden)|what\s+breaks?\s+first|unit\s+test|mock\s+api|pr\s+(?:number\s+)?one)\b"#).expect("static pattern")
});
static CUSTOMER_ALIGNMENT: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
    regex::Regex::new(r#"(?i)\b(?:customer.?facing|stakeholder|cx\s+(?:owner|team|leader)|client\s+(?:pushback|conflict|communication)|non.?technical|forward\s+deployed|strategist|30.?40%|work(?:ing)?\s+with\s+customers|disagree(?:ment)?|push\s*back|align(?:ment)?)\b"#).expect("static pattern")
});
static WHY_COMPANY: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
    regex::Regex::new(r#"(?i)\b(?:why\s+(?:us|this\s+(?:role|team|company)|are\s+you\s+interested|did\s+you\s+apply)|looking\s+for\s+(?:in\s+your\s+)?next|what\s+(?:drew|got)\s+you|why\s+(?:are\s+you\s+)?leaving|founding\s+team|outcome.?based|reapply)\b"#).expect("static pattern")
});
static INTRO: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
    regex::Regex::new(r#"(?i)\b(?:tell\s+me\s+about\s+yourself|walk\s+me\s+through\s+your\s+(?:background|experience|resume)|introduce\s+yourself|day.?to.?day\s+(?:role|work)|full.?time\s+or\s+freelance)\b"#).expect("static pattern")
});
static METRIC_PROOF: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
    regex::Regex::new(r#"(?i)\b\d+(?:\.\d+)?\s*(?:ms|s|x|k|m|gb|mb|tps|qps|rps|hours?|days?|weeks?|months?|/\d+)\b|(?i)\b\d+(?:\.\d+)?\s*[%×]"#).expect("static pattern")
});
pub struct InterviewStage {
    pub name: &'static str,
    pub values_focus: &'static str,
    pub flow_directive: &'static str,
    pub contribution_bridge: String,
    pub predicted_followups: Vec<String>,
}
pub fn detect_interview_stage(
    turns: &[String],
    q: &str,
    lock: Option<&ActiveProjectLock>,
) -> InterviewStage {
    let project = lock.map_or("this system", |p| &p.name);

    if is_candidate_qa_prompt(q) {
        return InterviewStage {
            name: "REVERSE_QA",
            values_focus: "High Agency · Customer Obsession · Craftsmanship",
            flow_directive: "Ask a fresh, high-agency question calibrated to the interviewer's role (team 0-to-1 setup, engineering vs product pairing, first customer priorities, or next-round rubric).",
            contribution_bridge: "Signal where you want to add value on Day 1 based on the loaded L2 company context (regression gates, enterprise API reliability, or local market execution).".into(),
            predicted_followups: vec![
                "What questions do you have about the upcoming technical rounds or team roadmap?".into(),
                "What timeline or notice period are you working with?".into(),
            ],
        };
    }
    if SYSTEM_DESIGN.is_match(q) {
        return InterviewStage {
            name: "SYSTEM_DESIGN",
            values_focus: "Craftsmanship · Trust · Customer Obsession",
            flow_directive: "Follow B->C->D->R: (B) state business outcome & irreversible-action risk, (C) agree on mock-API final state & escalation handoff with stakeholders, (D) separate zero-tolerance deterministic guardrails (idempotency, PII, auth) from LLM tone, (R) verify via full regression suite and repeat consistency checks before rollout.",
            contribution_bridge: "Bridge directly to the target team's production pilots from L2 context: apply clear API state contracts, idempotency boundaries, and full-set regression checks so deployments stay bounded and auditable.".into(),
            predicted_followups: vec![
                "What happens if the downstream payment or CRM API times out mid-action?".into(),
                "How do you defend against prompt injection or unauthorized actions?".into(),
                "How do you prove a prompt or model update won't break passing flows?".into(),
            ],
        };
    }
    if PLAN_BUILD_REVIEW.is_match(q) {
        return InterviewStage {
            name: "PLAN_BUILD_REVIEW",
            values_focus: "Craftsmanship · Intensity · Trust (Low Ego)",
            flow_directive: "Follow B->C->D->R: (B) clarify customer edge cases & acceptance state first, (C) keep typed tool contracts readable for cross-functional review, (D) isolate deterministic guardrails & mock-API tests from the model loop, (R) candidly name scope trade-offs and PR #1 production hardening.",
            contribution_bridge: "Show how disciplined prototyping paired with deterministic verification lets you own customer deployments from week-one prototype to production regression suite.".into(),
            predicted_followups: vec![
                "What breaks first under 10x traffic or flaky external APIs?".into(),
                "What did you consciously cut for scope, and what is your first production hardening PR?".into(),
                "How would you test locale or policy edge cases automatically before release?".into(),
            ],
        };
    }
    if CUSTOMER_ALIGNMENT.is_match(q) {
        return InterviewStage {
            name: "CUSTOMER_ALIGNMENT",
            values_focus: "Customer Obsession · Trust · Clarity",
            flow_directive: "Follow B->C->D->R: lead with how direct customer communication removes ambiguity faster; show how you turn vague expectations into verifiable pass/fail contracts and transparent release diffs.",
            contribution_bridge: "Partner shoulder-to-shoulder with customer stakeholders and internal strategists to turn business policies into shared acceptance tests and clear release sign-offs.".into(),
            predicted_followups: vec![
                "Tell me about a time a customer or senior stakeholder pushed back on your approach.".into(),
                "How would you split ownership with a non-technical partner on an enterprise pilot?".into(),
            ],
        };
    }
    if WHY_COMPANY.is_match(q) {
        return InterviewStage {
            name: "WHY_COMPANY",
            values_focus: "Customer Obsession · Intensity · Trust",
            flow_directive: "Connect the target company's mission, architecture, or business model (from L2 context) directly to ONE concrete hands-on proof from the candidate's own profile (L0/L1).",
            contribution_bridge: "Close with one crisp sentence on how your background directly accelerates the target team's immediate roadmap.".into(),
            predicted_followups: vec![
                "What excites you most, and what concerns you most, about joining this team right now?".into(),
                "What specific scope do you want to own in your first 90 days?".into(),
            ],
        };
    }
    if turns.iter().all(|t| t.starts_with(CANDIDATE)) || INTRO.is_match(q) {
        return InterviewStage {
            name: "INTRO",
            values_focus: "High Agency · Customer Obsession · Trust",
            flow_directive: "Deliver one clean 60-second arc grounded strictly in L0_profile: who you are, your clearest thread of shipped systems, and why you are excited for this role.",
            contribution_bridge: "Tie your core strengths directly to the target role's founding or production priorities in L2 context.".into(),
            predicted_followups: vec![
                "Pick one project and walk me through the use case, stakeholder alignment, tech stack, and hardest challenge.".into(),
                "What does your current day-to-day engineering work look like?".into(),
            ],
        };
    }
    InterviewStage {
        name: "PROJECT_DEEP_DIVE",
        values_focus: "Customer Obsession · Craftsmanship · Trust (B->C->D->R Single-Project Lock)",
        flow_directive: "STAY LOCKED ON ONE PROJECT. Follow strict B->C->D->R order: (B) business use case & failure cost, (C) customer/stakeholder alignment contract, (D) root cause & deterministic code vs model depth, (R) verified outcome/limit & next rule.",
        contribution_bridge: format!(
            "Apply this exact business-to-verification discipline from {project} directly to the target team's production workflows and evaluation lifecycle."
        ),
        predicted_followups: vec![
            format!("How did you align with stakeholders on success criteria for {project}?"),
            format!(
                "What technical trade-off did you make on {project}, and how did you verify nothing else broke?"
            ),
            format!("If you ran {project} at 10x enterprise scale, what would you harden first?"),
        ],
    }
}
use crate::{
    context_harness::{ContextHarness, ProjectEntity},
    context_harvester::HotContext,
    head,
    session_memory::{CANDIDATE, build_rolling_memory_summary},
    tail,
};

pub fn load_prompt_template(name: &str) -> anyhow::Result<String> {
    let embedded = match name {
        "answer_aws_star.md" => include_str!("../../../prompts/answer_aws_star.md"),
        "translate_ko.md" => include_str!("../../../prompts/translate_ko.md"),
        _ => anyhow::bail!("Unknown prompt template"),
    };
    let s = if let Some(dir) = std::env::var_os("RIKUGAN_PROMPTS_DIR") {
        std::fs::read_to_string(std::path::Path::new(&dir).join(name))?
    } else {
        embedded.into()
    };
    anyhow::ensure!(!s.trim().is_empty(), "Empty prompt {name}");
    Ok(s.trim().into())
}
pub fn is_repeat_request(s: &str) -> bool {
    REPEAT_REQUEST.is_match(s)
}
pub fn is_confirmation_assist(s: &str) -> bool {
    CONFIRM_ASSIST.is_match(s) || re!(r"(?i)\b(?:right|correct)\s*\?").is_match(s)
}
pub fn is_candidate_qa_prompt(s: &str) -> bool {
    QA_PROMPT.is_match(s)
}

/// MOSS-Live 1.1 FDB / tau-Voice turn discipline:
/// Detects mid-thought hesitation pauses or pure backchannels so the assistant
/// waits for the speaker to finish instead of firing premature cards.
pub fn is_thinking_pause_or_backchannel(s: &str) -> bool {
    let trimmed = s.trim();
    if trimmed.is_empty() {
        return true;
    }
    let pure_backchannel = re!(
        r"(?i)^(?:uh+|um+|hmm+|mhm|mm-?hmm|uh-?huh|yeah|yep|yup|okay|ok|right|sure|gotcha|interesting|i\s+see|fair\s+enough|makes\s+sense|go\s+ahead|keep\s+going)[.,!?\s]*$"
    );
    if pure_backchannel.is_match(trimmed) {
        return true;
    }
    let trailing_hesitation = re!(
        r"(?i)(?:\b(?:uh+|um+|hmm+|let\s+me\s+think|one\s+second|hold\s+on|so\s+in\s+that|and\s+then|or\s+like)\s*(?:\.\.\.|,)?|\.\.\.)$"
    );
    trailing_hesitation.is_match(trimmed) && !trimmed.contains('?')
}

/// Multi-party panel turn discipline (MOSS-Live 1.1 / mu-Bench):
/// Suppresses card generation when one interviewer explicitly hands the floor to another
/// panelist (e.g., "Alex, do you want to jump in?" / "Over to you, Sarah").
pub fn is_addressed_to_other_speaker(
    text: &str,
    active_speaker: &str,
    known_panelists: &[String],
) -> bool {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return false;
    }
    let handoff = re!(
        r"(?i)(?:^([A-Z][a-z]{2,18}),\s+(?:do\s+you|did\s+you|would\s+you|want\s+to|feel\s+free|go\s+ahead|anything\s+to\s+add)|(?:over\s+to\s+you|hand(?:ing)?\s+(?:it\s+)?over\s+to|pass(?:ing)?\s+(?:it\s+)?to),?\s+([A-Z][a-z]{2,18})\b)"
    );
    let Some(caps) = handoff.captures(trimmed) else {
        return false;
    };
    let Some(addressed) = caps.get(1).or_else(|| caps.get(2)).map(|m| m.as_str()) else {
        return false;
    };
    if addressed.eq_ignore_ascii_case("Candidate") || addressed.eq_ignore_ascii_case(active_speaker)
    {
        return false;
    }
    if known_panelists.is_empty() {
        return !matches!(
            addressed.to_ascii_lowercase().as_str(),
            "so" | "well" | "now" | "hey" | "actually" | "honestly" | "great" | "okay"
        );
    }
    known_panelists.iter().any(|p| {
        p.to_ascii_lowercase()
            .contains(&addressed.to_ascii_lowercase())
    })
}

pub fn is_followup_or_clarification(s: &str) -> bool {
    !s.trim().is_empty()
        && (FOLLOWUP.is_match(s) || is_repeat_request(s) || s.split_whitespace().count() <= 4)
}
pub struct ActiveProjectLock<'a> {
    pub project: &'a ProjectEntity,
    pub is_followup: bool,
}
impl std::ops::Deref for ActiveProjectLock<'_> {
    type Target = ProjectEntity;
    fn deref(&self) -> &Self::Target {
        self.project
    }
}
pub fn detect_active_project<'a>(
    turns: &[String],
    q: &str,
    h: &'a ContextHarness,
) -> Option<ActiveProjectLock<'a>> {
    let is_followup = is_followup_or_clarification(q);
    let project = h.match_project(q).or_else(|| {
        if is_followup {
            turns.iter().rev().take(8).find_map(|t| h.match_project(t))
        } else {
            None
        }
    })?;
    Some(ActiveProjectLock {
        project,
        is_followup,
    })
}
pub fn extract_discussed_projects(turns: &[String], h: &ContextHarness) -> Vec<String> {
    let mut projects = vec![];
    for p in turns.iter().filter_map(|s| h.match_project(s)) {
        if !projects.contains(&p.name) {
            projects.push(p.name.clone())
        }
    }
    projects
}
pub fn extract_candidate_questions(turns: &[String]) -> Vec<String> {
    turns.iter().filter_map(|t|t.strip_prefix(CANDIDATE)).map(str::trim).filter(|s|s.contains('?')||re!(r"(?i)\b(?:want\s+to\s+know|hiring\s+process|next\s+step|forward\s+deployed|customer\s+facing|how\s+does|what\s+does)\b").is_match(s)).map(|s|head(s,90).into()).collect()
}
pub fn extract_cited_proofs(turns: &[String], h: &ContextHarness) -> Vec<String> {
    let body = turns
        .iter()
        .filter(|t| t.starts_with(CANDIDATE))
        .map(String::as_str)
        .collect::<Vec<_>>()
        .join("\n");
    let mut cited = vec![];
    for p in h.projects.iter().filter(|p| p.matches(&body)) {
        let mut label = p.name.clone();
        if !p.metrics.is_empty() {
            label.push_str(&format!(
                " ({})",
                p.metrics[..2.min(p.metrics.len())].join(", ")
            ))
        }
        cited.push(label);
    }
    for m in METRIC_PROOF.find_iter(&body) {
        if cited.len() >= 8 {
            break;
        }
        if !cited
            .iter()
            .any(|s| s.to_lowercase().contains(&m.as_str().to_lowercase()))
        {
            cited.push(format!("metric:{}", m.as_str()))
        }
    }
    cited
}
pub fn build_structured_answer_user_message(
    q: &str,
    hot: &HotContext,
    turns: &[String],
    speaker: &str,
    force: bool,
    openers: &[String],
    h: &ContextHarness,
) -> String {
    let index = turns.iter().filter(|s| !s.starts_with(CANDIDATE)).count() + 1;
    let lock = detect_active_project(turns, q, h);
    let stage = detect_interview_stage(turns, q, lock.as_ref());
    let name = stage.name;
    let cited = extract_cited_proofs(turns, h);
    let projects = extract_discussed_projects(turns, h);
    let questions = extract_candidate_questions(turns);
    let memory = build_rolling_memory_summary(turns, &projects, &questions, 10);
    let mut state = format!(
        "[SESSION STATE (host-verified)]\n- speaker: {speaker}\n- interviewer_turn_index: {index}\n- interview_stage: {name}\n- value_focus: {}\n- manual_trigger: {force}",
        stage.values_focus
    );
    let mut directives=vec![format!("- B->C->D->R FLOW ({name}): {}",stage.flow_directive),
    format!("- CONTRIBUTION BRIDGE: {} (Frame strictly as future contribution, never as already-delivered work.)",stage.contribution_bridge),
    "- NEXT FOLLOW-UP PREDICTION: Always populate next_q/next_q_ko with the most likely immediate follow-up, and next_a/next_a_ko with a crisp <=18-word spoken answer.".into()];
    let repeat = is_repeat_request(q);
    if repeat {
        state.push_str("\n- mode: REPEAT_RECOVERY (interviewer missed candidate's last sentence)");
        let last: Vec<_> = tail(turns, 4)
            .iter()
            .filter_map(|t| t.strip_prefix(CANDIDATE))
            .map(str::trim)
            .collect();
        directives.push(format!("- REPEAT RECOVERY MODE: The interviewer missed this point ({}). Never switch projects. Restate only that point in one slow, clear sentence of <=16 words, with a clear topic anchor.",head(&tail(&last,2).join(" "),160)));
    } else if is_confirmation_assist(q) {
        state.push_str("\n- mode: ASSIST_EXPANSION");
        directives.push("- ASSIST EXPANSION DIRECTIVE: Confirm warmly in <=5 words and add one concrete 12-word proof of value delivered with customers or engineers.".into());
    }
    if let Some(p) = &lock {
        state.push_str(&format!(
            "\n- active_topic_lock: {} (followup={})",
            p.name, p.is_followup
        ));
        directives.push(format!("- ACTIVE TOPIC LOCK ({}): Name '{}' up front. Stay on this project unless explicitly asked to switch.\n- ENTITY BOUNDARY GUARD: {}",p.name,p.name,p.fact_guard));
    }
    if is_candidate_qa_prompt(q) {
        state.push_str("\n- mode: REVERSE_QA_DEPTH");
        directives.push(format!("- REVERSE-QA DEPTH DIRECTIVE: Already asked by candidate: {}. Give a FRESH engineering question calibrated to the interviewer's role. Do not close early.",tail(&questions,3).join(" | ")));
    }
    if !openers.is_empty() {
        state.push_str(&format!("\n- banned_used_prefixes: {}", openers.join(", ")));
        directives.push(format!("- HARD PREFIX BAN: NEVER start yes, no or ask with any previously used opener ({openers:?}) or 'Got it' / '알겠습니다'. Start directly with the point."));
    }
    if !cited.is_empty() {
        state.push_str(&format!(
            "\n- candidate_already_cited: {}",
            cited.join(", ")
        ));
        if !repeat && lock.is_none() {
            let unused = h
                .projects
                .iter()
                .filter(|p| !projects.contains(&p.name))
                .take(4)
                .map(|p| p.name.as_str())
                .collect::<Vec<_>>()
                .join(", ");
            directives.push(format!("- DIVERSIFY PROOF: Lead with a FRESH verified proof from the loaded context ({unused}) unless asked to elaborate."));
        }
    }
    if index == 1 {
        directives.push("- Opening turn: keep it warm, slow, and clear. Follow L0_profile with at most two proper nouns per sentence.".into())
    }
    if !memory.is_empty() {
        state.push_str(&format!(
            "\n\n[CONVERSATION MEMORY (full session)]\n{memory}"
        ))
    }
    let history = if turns.is_empty() {
        "(Opening turn)".into()
    } else {
        tail(turns, 10).join("\n")
    };
    format!(
        "{state}\n\n[CONDITIONAL DIRECTIVES]\n{}\n\n[PREDICTED NEXT FOLLOW-UP CANDIDATES ({name})]\n- {}\n\n[HOT CONTEXT EVIDENCE]\n{}\n\n[RECENT CONVERSATION (last 10 turns)]\n{history}\n\n[CURRENT INTERVIEWER UTTERANCE — {speaker}]\n{}",
        directives.join("\n"),
        stage.predicted_followups.join("\n- "),
        hot.format_for_prompt(3000),
        q.trim()
    )
}
