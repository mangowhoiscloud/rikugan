use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum RecommendedBranch {
    #[default]
    Yes,
    No,
    Ask,
}
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct TranscriptPayload {
    pub role: String,
    pub speaker: String,
    pub en: String,
    pub ko: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct ContextBadge {
    pub id: String,
    pub label: String,
    pub score: f64,
}
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct ParsedAnswer {
    pub say: String,
    pub say_ko: String,
    pub quick: String,
    pub quick_ko: String,
    pub recommended: RecommendedBranch,
    pub yes: String,
    pub yes_ko: String,
    pub no: String,
    pub no_ko: String,
    pub points: Vec<String>,
    pub ask: String,
    pub ask_ko: String,
    pub stage: String,
    pub next_q: String,
    pub next_q_ko: String,
    pub next_a: String,
    pub next_a_ko: String,
    pub no_card: bool,
    pub raw: String,
}
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct HudUpdate {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub phase: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub speaker: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub caption_ko: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub caption_en: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub append_transcript: Option<TranscriptPayload>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub badges: Option<Vec<ContextBadge>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub answer_say: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub answer_say_ko: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub answer_quick: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub answer_quick_ko: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub answer_recommended: Option<RecommendedBranch>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub answer_yes: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub answer_yes_ko: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub answer_no: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub answer_no_ko: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub answer_points: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub answer_ask: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub answer_ask_ko: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub interview_stage: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub answer_next_q: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub answer_next_q_ko: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub answer_next_a: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub answer_next_a_ko: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub commit_card: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub replace_card: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tier_badge: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub speculative: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub barge_in_locked: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub latency_ms: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model_label: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub audio_label: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub audio_active: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub click_through: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub compact: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub translucent: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hidden: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub snapshot_path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ear_audio_enabled: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pull_mode: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub staged_count: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub coaching_banner: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next_hit: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub vision_active: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ear_translate_active: Option<bool>,
}
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct TurnLatencyRecord {
    pub turn_id: u64,
    pub speaker: String,
    pub english_text: String,
    pub korean_caption: String,
    pub answer_say: String,
    pub answer_say_ko: String,
    pub answer_recommended: RecommendedBranch,
    pub answer_yes: String,
    pub answer_yes_ko: String,
    pub answer_no: String,
    pub answer_no_ko: String,
    pub answer_points: Vec<String>,
    pub answer_ask: String,
    pub answer_ask_ko: String,
    pub interview_stage: String,
    pub predicted_next_q: String,
    pub predicted_next_q_ko: String,
    pub predicted_next_a: String,
    pub predicted_next_a_ko: String,
    pub matched_badges: Vec<String>,
    pub asr_decode_ms: f64,
    pub context_harvest_ms: f64,
    pub translate_ttft_ms: Option<f64>,
    pub translate_total_ms: Option<f64>,
    pub answer_ttft_ms: Option<f64>,
    pub answer_total_ms: Option<f64>,
    pub eot_to_first_answer_ms: Option<f64>,
    pub speculative_hit: bool,
    pub no_card_skipped: bool,
    pub translate_backend: String,
    pub answer_backend: String,
    pub cache_read_tokens: u64,
    pub cache_creation_tokens: u64,
}

// Preserve complete fields even when the last token is half an escape or a key.
fn literal(input: &mut &str) -> Option<String> {
    let quoted = *input;
    let body = quoted.strip_prefix('"')?;
    let mut escapes = false;
    let mut iter = body.char_indices();
    let mut end = body.len();
    while let Some((i, c)) = iter.next() {
        match c {
            '"' => {
                *input = &body[i + 1..];
                return if escapes {
                    serde_json::from_str(&quoted[..i + 2]).ok()
                } else {
                    Some(body[..i].into())
                };
            }
            '\\' => {
                escapes = true;
                match iter.next() {
                    Some((_, 'u')) if iter.by_ref().take(4).count() == 4 => (),
                    None | Some((_, 'u')) => {
                        end = i;
                        break;
                    }
                    _ => (),
                }
            }
            _ => (),
        }
    }
    *input = "";
    if !escapes {
        return Some(body.into());
    }
    let mut fragment = format!("\"{}\"", &body[..end]);
    if let Ok(value) = serde_json::from_str(&fragment) {
        return Some(value);
    }
    let pos = fragment.rfind('\\')?;
    fragment.truncate(pos);
    fragment.push('"');
    serde_json::from_str(&fragment).ok()
}

pub fn parse_partial_card_json(buffer: &str) -> ParsedAnswer {
    let mut card = ParsedAnswer {
        raw: buffer.into(),
        ..Default::default()
    };
    let Some((_, mut input)) = buffer.split_once('{') else {
        return card;
    };
    loop {
        input = input.trim_start_matches(|c: char| c.is_whitespace() || c == ',');
        let Some(key) = literal(&mut input) else {
            break;
        };
        let Some(rest) = input.trim_start().strip_prefix(':') else {
            break;
        };
        input = rest.trim_start();
        if let Some(rest) = input.strip_prefix('[') {
            input = rest;
            loop {
                input = input.trim_start_matches(|c: char| c.is_whitespace() || c == ',');
                let Some(s) = literal(&mut input) else { break };
                if key == "points" && !s.trim().is_empty() && card.points.len() < 3 {
                    card.points.push(s.trim().into())
                }
            }
            let Some(rest) = input.strip_prefix(']') else {
                break;
            };
            input = rest;
            continue;
        }
        if !input.starts_with('"') {
            let mut stream = serde_json::Deserializer::from_str(input).into_iter::<Value>();
            let Some(Ok(v)) = stream.next() else { break };
            if key == "no_card" {
                card.no_card = v == true
            }
            input = &input[stream.byte_offset()..];
            continue;
        }
        let Some(s) = literal(&mut input) else { break };
        let field = match key.as_str() {
            "recommended" | "stance" | "best" => {
                card.recommended = match s.trim().to_ascii_lowercase().as_str() {
                    "no" => RecommendedBranch::No,
                    "ask" => RecommendedBranch::Ask,
                    _ => RecommendedBranch::Yes,
                };
                continue;
            }
            "quick" | "opener" => &mut card.quick,
            "quick_ko" | "opener_ko" => &mut card.quick_ko,
            "yes" | "affirmative" => &mut card.yes,
            "yes_ko" => &mut card.yes_ko,
            "no" | "pushback" | "negative" => &mut card.no,
            "no_ko" => &mut card.no_ko,
            "say" | "line" | "text" => &mut card.say,
            "say_ko" | "translation" | "ko" => &mut card.say_ko,
            "ask" | "why" | "question" => &mut card.ask,
            "ask_ko" => &mut card.ask_ko,
            "stage" | "interview_stage" => &mut card.stage,
            "next_q" | "predicted_next_q" | "followup_q" => &mut card.next_q,
            "next_q_ko" | "predicted_next_q_ko" => &mut card.next_q_ko,
            "next_a" | "predicted_next_a" | "followup_a" => &mut card.next_a,
            "next_a_ko" | "predicted_next_a_ko" => &mut card.next_a_ko,
            _ => continue,
        };
        *field = s.trim().into();
    }
    card
}

pub fn strip_slop_dashes(text: &str) -> String {
    if !text.contains(['<', '—', '–', ',']) {
        return text.trim().into();
    }
    let s = re!(r"(?i)</?(?:en|ko|say|yes|no|ask|quick)\s*>").replace_all(text, "");
    let s = re!(r"\s*[—–]\s*").replace_all(&s, ", ");
    re!(r",\s*,").replace_all(&s, ",").trim().into()
}
pub fn sanitize_spoken_ko(text: &str) -> String {
    if text.is_empty() {
        return String::new();
    }
    let s = strip_slop_dashes(text);
    let s = re!(r"(?i)\b(?:wirklich|veramente|realmente|vraiment|eigentlich|definitivamente)\b")
        .replace_all(&s, "정말");
    re!(r"\s{2,}").replace_all(&s, " ").trim().into()
}

impl ParsedAnswer {
    pub(crate) fn choose_branch(&mut self) {
        let yes = (&self.yes, &self.yes_ko);
        let no = (&self.no, &self.no_ko);
        let ask = (&self.ask, &self.ask_ko);
        let chosen = match self.recommended {
            RecommendedBranch::Yes => yes,
            RecommendedBranch::No => no,
            RecommendedBranch::Ask => ask,
        };
        if let Some((s, k)) = [chosen, yes, no, ask, (&self.quick, &self.quick_ko)]
            .into_iter()
            .find(|(s, _)| !s.is_empty())
        {
            self.say = s.clone();
            self.say_ko = k.clone();
        }
    }
}
pub fn parse_speak_first(text: &str) -> ParsedAnswer {
    if !crate::head(text.trim_start(), 40).contains('{') {
        let mut p = ParsedAnswer {
            raw: text.into(),
            ..Default::default()
        };
        let mut section = String::from("say");
        for mut line in text.lines().map(str::trim) {
            if let Some((key, value)) = line.split_once(':') {
                let k = key.trim().to_ascii_lowercase();
                if matches!(k.as_str(), "say" | "points" | "ask") {
                    section = k;
                    line = value.trim()
                }
            }
            let clean = line.trim_start_matches(['-', '*', '•', '▸']).trim();
            if clean.is_empty() {
                continue;
            }
            if section == "say" && line != clean {
                section = "points".into()
            }
            if section == "points" {
                if p.points.len() < 3 {
                    p.points.push(clean.into())
                }
                continue;
            }
            let dest = if section == "say" {
                &mut p.say
            } else {
                &mut p.ask
            };
            if !dest.is_empty() {
                dest.push(' ')
            }
            dest.push_str(clean);
        }
        return p;
    }
    let mut p = parse_partial_card_json(text);
    for s in [
        &mut p.say,
        &mut p.quick,
        &mut p.yes,
        &mut p.no,
        &mut p.ask,
        &mut p.next_q,
        &mut p.next_a,
    ]
    .into_iter()
    .chain(&mut p.points)
    {
        if s.contains(['<', '—', '–', ',']) {
            *s = strip_slop_dashes(s)
        }
    }
    for s in [
        &mut p.say_ko,
        &mut p.quick_ko,
        &mut p.yes_ko,
        &mut p.no_ko,
        &mut p.ask_ko,
        &mut p.next_q_ko,
        &mut p.next_a_ko,
    ] {
        *s = sanitize_spoken_ko(s)
    }
    if p.say.is_empty() {
        p.choose_branch()
    } else if p.yes.is_empty() {
        p.yes = p.say.clone();
        p.yes_ko = p.say_ko.clone()
    }
    p
}

/// Inserts subtle visual breath-group dividers (` / `) at clause boundaries on long spoken lines
/// so the speaker can pace naturally without slurring. Preserves every original word verbatim.
pub fn format_teleprompter_chunks(text: &str) -> String {
    let clean = text.trim();
    if clean.split_whitespace().count() <= 11 || clean.contains(" / ") {
        return clean.to_owned();
    }
    let mut out = String::with_capacity(clean.len() + 12);
    let mut words_since_break = 0usize;
    let words: Vec<&str> = clean.split_whitespace().collect();
    for (i, w) in words.iter().enumerate() {
        if i > 0 {
            out.push(' ');
        }
        out.push_str(w);
        words_since_break += 1;
        let remaining = words.len().saturating_sub(i + 1);
        let clause_end = w.ends_with(',') || w.ends_with(';') || w.ends_with('.');
        let soft_conj = remaining >= 4
            && words_since_break >= 6
            && words.get(i + 1).is_some_and(|n| {
                matches!(
                    n.to_ascii_lowercase().as_str(),
                    "so" | "and" | "but" | "which" | "because"
                )
            });
        if remaining >= 3 && ((clause_end && words_since_break >= 4) || soft_conj) {
            out.push_str(" /");
            words_since_break = 0;
        }
    }
    out
}
