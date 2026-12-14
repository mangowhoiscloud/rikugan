use crate::{
    atomic_write, context_harvester::ContextHarvester, protocol::TurnLatencyRecord, timestamp,
};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AxisScore {
    pub name: String,
    pub score: u8,
    pub max_score: u8,
    pub summary: String,
    pub findings: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct DebriefReport {
    pub generated_at: String,
    pub source_path: PathBuf,
    pub total_turns: usize,
    pub candidate_turns: usize,
    pub total_score: u8,
    pub grade: String,
    pub axes: Vec<AxisScore>,
    pub coaching_rules: Vec<String>,
}

#[derive(Default)]
struct ParsedSession {
    records: Vec<TurnLatencyRecord>,
    candidate_utterances: Vec<String>,
}

fn load_session(path: &Path) -> Result<ParsedSession> {
    let mut out = ParsedSession::default();
    if path.is_dir() {
        let rec_path = path.join("records.json");
        if rec_path.is_file() {
            let bytes = std::fs::read(&rec_path)
                .with_context(|| format!("Failed reading {}", rec_path.display()))?;
            out.records = serde_json::from_slice(&bytes)?;
        }
        let report_path = path.join("meeting_report.md");
        if report_path.is_file()
            && let Ok(md) = std::fs::read_to_string(&report_path)
        {
            for line in md.lines() {
                if let Some(rest) = line.strip_prefix("- Candidate (ME):") {
                    let clean = rest.trim();
                    if !clean.is_empty() {
                        out.candidate_utterances.push(clean.to_owned());
                    }
                }
            }
        }
    } else if path.extension().and_then(|s| s.to_str()) == Some("jsonl") {
        let raw = std::fs::read_to_string(path)?;
        for line in raw.lines().filter(|l| !l.trim().is_empty()) {
            let Ok(v) = serde_json::from_str::<serde_json::Value>(line) else {
                continue;
            };
            if v["event"] == "me"
                && let Some(en) = v["en"].as_str()
                && !en.trim().is_empty()
            {
                out.candidate_utterances.push(en.trim().to_owned());
            } else if v["event"] == "turn" {
                out.records.push(TurnLatencyRecord {
                    turn_id: v["turn_id"].as_u64().unwrap_or_default(),
                    speaker: v["speaker"].as_str().unwrap_or("Interviewer").into(),
                    english_text: v["en"].as_str().unwrap_or_default().into(),
                    korean_caption: v["ko"].as_str().unwrap_or_default().into(),
                    answer_say: v["yes"].as_str().unwrap_or_default().into(),
                    answer_yes: v["yes"].as_str().unwrap_or_default().into(),
                    interview_stage: v["stage"].as_str().unwrap_or_default().into(),
                    predicted_next_q: v["next_q"].as_str().unwrap_or_default().into(),
                    ..Default::default()
                });
            }
        }
    } else {
        let bytes = std::fs::read(path)?;
        out.records = serde_json::from_slice(&bytes)?;
    }

    ensure!(
        !out.records.is_empty() || !out.candidate_utterances.is_empty(),
        "No interview turns found in {}",
        path.display()
    );
    Ok(out)
}

fn split_sentences(text: &str) -> Vec<&str> {
    text.split(['.', '!', '?'])
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect()
}

/// Evaluates a saved Rikugan meeting session (`records.json`, `meeting_report.md`, or `live_feed.jsonl`)
/// across the 4 Passing-Level Interview Axes and optionally writes coaching rules to `L3_memory`.
pub fn run_debrief(
    session_path: &Path,
    context_paths: &[PathBuf],
) -> Result<(DebriefReport, Option<PathBuf>, Option<PathBuf>)> {
    let session = load_session(session_path)?;
    let ctx = if context_paths.is_empty() {
        None
    } else {
        Some(ContextHarvester::from_paths(context_paths))
    };

    // Prefer actual spoken candidate turns when captured; fall back to generated answer_say lines
    // so both real live sessions and offline replay/practice sessions can be graded cleanly.
    let spoken: Vec<String> = if !session.candidate_utterances.is_empty() {
        session.candidate_utterances.clone()
    } else {
        session
            .records
            .iter()
            .filter_map(|r| {
                let s = if !r.answer_say.is_empty() {
                    &r.answer_say
                } else {
                    &r.answer_yes
                };
                (!s.trim().is_empty()).then(|| s.trim().to_owned())
            })
            .collect()
    };

    let sample_count = spoken.len().max(1);

    // Axis 1: Conclusion-First Clarity (0..=25)
    let weak_opener = re!(
        r"(?i)^(?:um+|uh+|so\s+basically|well\s+basically|got\s+it|i\s+guess|like|you\s+know)\b"
    );
    let mut weak_openers = 0usize;
    let mut long_first_sentences = 0usize;
    let mut axis1_findings = Vec::new();
    for (idx, utt) in spoken.iter().enumerate() {
        if weak_opener.is_match(utt.trim()) {
            weak_openers += 1;
            if axis1_findings.len() < 3 {
                axis1_findings.push(format!("Turn #{}: weak filler opener detected", idx + 1));
            }
        }
        if let Some(first) = split_sentences(utt).first()
            && first.split_whitespace().count() > 20
        {
            long_first_sentences += 1;
            if axis1_findings.len() < 3 {
                axis1_findings.push(format!(
                    "Turn #{}: opening sentence had {} words (target <=18)",
                    idx + 1,
                    first.split_whitespace().count()
                ));
            }
        }
    }
    let axis1_penalty = ((weak_openers * 6 + long_first_sentences * 5) * 25)
        .div_ceil(sample_count * 10)
        .min(20) as u8;
    let axis1_score = 25u8.saturating_sub(axis1_penalty);
    let axis1 = AxisScore {
        name: "Conclusion-First Clarity".into(),
        score: axis1_score,
        max_score: 25,
        summary: format!(
            "{} weak openers, {} verbose openings across {} turns",
            weak_openers,
            long_first_sentences,
            spoken.len()
        ),
        findings: axis1_findings,
    };

    // Axis 2: Single-Project Lock Adherence (0..=25)
    let mut multi_project_turns = 0usize;
    let mut axis2_findings = Vec::new();
    if let Some(h) = ctx.as_ref().map(|c| &c.harness)
        && !h.projects.is_empty()
    {
        for (idx, utt) in spoken.iter().enumerate() {
            let matched: Vec<&str> = h
                .projects
                .iter()
                .filter(|p| p.matches(utt))
                .map(|p| p.name.as_str())
                .collect();
            if matched.len() >= 2 {
                multi_project_turns += 1;
                if axis2_findings.len() < 3 {
                    axis2_findings.push(format!(
                        "Turn #{}: mixed {} projects in one turn ({})",
                        idx + 1,
                        matched.len(),
                        matched.join(" + ")
                    ));
                }
            }
        }
    }
    let axis2_score = if multi_project_turns == 0 {
        25
    } else {
        25u8.saturating_sub((multi_project_turns as u8).saturating_mul(6).min(18))
    };
    let axis2 = AxisScore {
        name: "Single-Project Lock".into(),
        score: axis2_score,
        max_score: 25,
        summary: if ctx.is_none() {
            "No --context provided; pass --context to verify project-entity boundaries".into()
        } else if multi_project_turns == 0 {
            "Clean single-project isolation across all turns".into()
        } else {
            format!("{multi_project_turns} turn(s) blended multiple projects")
        },
        findings: axis2_findings,
    };

    // Axis 3: Verified Metric Grounding (0..=25)
    let metric_re = re!(
        r"(?i)\b\d+(?:\.\d+)?\s*(?:ms|s|x|k|m|gb|mb|tps|qps|rps|hours?|days?|weeks?|months?|/\d+)\b|\b\d+(?:\.\d+)?\s*[%×]"
    );
    let metric_turns = spoken.iter().filter(|u| metric_re.is_match(u)).count();
    let ratio = (metric_turns * 100) / sample_count;
    let axis3_score = match ratio {
        60..=100 => 25,
        40..=59 => 21,
        20..=39 => 16,
        1..=19 => 12,
        _ => 8,
    };
    let mut axis3_findings = Vec::new();
    if ratio < 50 {
        axis3_findings.push(format!(
            "Only {metric_turns}/{} turns ({ratio}%) cited a concrete verified metric (target >=50%)",
            spoken.len()
        ));
    }
    let axis3 = AxisScore {
        name: "Verified Metric Grounding".into(),
        score: axis3_score,
        max_score: 25,
        summary: format!(
            "{metric_turns}/{} turns ({ratio}%) grounded with quantitative metrics",
            spoken.len()
        ),
        findings: axis3_findings,
    };

    // Axis 4: Sentence Brevity & Anti-Slur Pace (0..=25)
    let stiff_jargon = re!(
        r"(?i)\b(?:utilize|facilitate|suboptimal|empirical|synergy|ensure\s+compliance|deterministic\s+framework)\b"
    );
    let mut total_sentences = 0usize;
    let mut total_words = 0usize;
    let mut run_on_sentences = 0usize;
    let mut jargon_hits = 0usize;
    let mut axis4_findings = Vec::new();
    for (idx, utt) in spoken.iter().enumerate() {
        if stiff_jargon.is_match(utt) {
            jargon_hits += 1;
            if axis4_findings.len() < 3 {
                axis4_findings.push(format!(
                    "Turn #{}: stiff/tongue-twister jargon detected",
                    idx + 1
                ));
            }
        }
        for sent in split_sentences(utt) {
            let wc = sent.split_whitespace().count();
            total_sentences += 1;
            total_words += wc;
            if wc > 24 {
                run_on_sentences += 1;
                if axis4_findings.len() < 3 {
                    axis4_findings.push(format!(
                        "Turn #{}: run-on sentence ({wc} words; break with period at <=16 words)",
                        idx + 1
                    ));
                }
            }
        }
    }
    let avg_words = total_words as f64 / total_sentences.max(1) as f64;
    let mut axis4_score = 25u8;
    if avg_words > 18.0 {
        axis4_score = axis4_score.saturating_sub(6);
    } else if avg_words > 15.0 {
        axis4_score = axis4_score.saturating_sub(3);
    }
    axis4_score = axis4_score
        .saturating_sub((run_on_sentences as u8).saturating_mul(3).min(9))
        .saturating_sub((jargon_hits as u8).saturating_mul(2).min(6));
    let axis4 = AxisScore {
        name: "Sentence Brevity & Anti-Slur".into(),
        score: axis4_score,
        max_score: 25,
        summary: format!(
            "Avg {avg_words:.1} words/sentence, {run_on_sentences} run-ons (>24w), {jargon_hits} stiff jargon hits"
        ),
        findings: axis4_findings,
    };

    let total_score = axis1.score + axis2.score + axis3.score + axis4.score;
    let grade = match total_score {
        90..=100 => "PASS · STRONG HIRE",
        78..=89 => "PASS · HIRE",
        65..=77 => "BORDERLINE · NEEDS TIGHTENING",
        _ => "NO-PASS · REHEARSE CORE STORIES",
    }
    .to_owned();

    let mut coaching_rules = Vec::new();
    if axis1.score < 22 {
        coaching_rules.push(
            "Lead sentence #1 in <=15 words with a direct conclusion and zero filler openers."
                .into(),
        );
    }
    if axis2.score < 22 {
        coaching_rules.push("Lock strictly onto ONE project per question; never mix stacks or metrics across projects.".into());
    }
    if axis3.score < 21 {
        coaching_rules.push("Anchor every technical story with 1 verified metric (latency, pass rate, or throughput) before closing.".into());
    }
    if axis4.score < 22 {
        coaching_rules.push("End sentences decisively with a hard period at <=16 words; replace corporate jargon with plain verbs.".into());
    }
    if coaching_rules.is_empty() {
        coaching_rules.push(
            "Maintain crisp <=15-word conclusion-first sentences and explicit metric anchors."
                .into(),
        );
    }

    let report = DebriefReport {
        generated_at: timestamp(),
        source_path: session_path.to_path_buf(),
        total_turns: session.records.len().max(spoken.len()),
        candidate_turns: spoken.len(),
        total_score,
        grade,
        axes: vec![axis1, axis2, axis3, axis4],
        coaching_rules,
    };

    let md = format_debrief_markdown(&report);
    let rubric_path = if session_path.is_dir() {
        let p = session_path.join("debrief_rubric.md");
        atomic_write(&p, md.as_bytes())?;
        Some(p)
    } else {
        None
    };

    let memory_path = if let Some(dir) = ctx.as_ref().and_then(|c| c.harness.memory_dir.as_ref()) {
        std::fs::create_dir_all(dir)?;
        let p = dir.join("debrief_coaching.md");
        atomic_write(&p, md.as_bytes())?;
        Some(p)
    } else {
        None
    };

    Ok((report, rubric_path, memory_path))
}

pub fn format_debrief_markdown(r: &DebriefReport) -> String {
    let mut lines = vec![
        format!("# Rikugan Interview Debrief Rubric ({})", r.generated_at),
        format!("- **Score**: {}/100 (**{}**)", r.total_score, r.grade),
        format!(
            "- **Turns Evaluated**: {} (Candidate utterances: {})",
            r.total_turns, r.candidate_turns
        ),
        String::new(),
        "## 4-Axis Breakdown".into(),
    ];
    for axis in &r.axes {
        lines.push(format!(
            "- **{} ({}/{})**: {}",
            axis.name, axis.score, axis.max_score, axis.summary
        ));
        for f in &axis.findings {
            lines.push(format!("  - {f}"));
        }
    }
    lines.push(String::new());
    lines.push("## Next-Session Coaching Directives (L3_memory)".into());
    for rule in &r.coaching_rules {
        lines.push(format!("- {rule}"));
    }
    lines.push(String::new());
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::context_harness::classify_document_layer;

    #[test]
    fn debrief_scores_strong_and_weak_sessions_and_persists_l3_memory() {
        let dir = tempfile::tempdir().unwrap();
        let ctx_dir = dir.path().join("ctx");
        std::fs::create_dir_all(&ctx_dir).unwrap();
        std::fs::write(
            ctx_dir.join("01_projects.md"),
            "## AlphaGateway\nBuilt an idempotent refund gateway cutting p99 latency to 45ms and keeping error rate at 0.1%.\n\n## BetaIndexer\nBuilt a search indexer processing 10k docs/sec with Rust.\n",
        )
        .unwrap();

        let session_dir = dir.path().join("session");
        std::fs::create_dir_all(&session_dir).unwrap();
        let records = vec![
            TurnLatencyRecord {
                turn_id: 1,
                speaker: "Lead".into(),
                english_text: "Walk me through AlphaGateway.".into(),
                answer_say: "AlphaGateway handled refunds idempotently. We cut p99 latency to 45ms with hard code checks.".into(),
                ..Default::default()
            },
            TurnLatencyRecord {
                turn_id: 2,
                speaker: "Lead".into(),
                english_text: "How did you verify reliability?".into(),
                answer_say: "We ran 200 mock API tests before every deploy, keeping errors at 0.1%.".into(),
                ..Default::default()
            },
        ];
        std::fs::write(
            session_dir.join("records.json"),
            serde_json::to_vec_pretty(&records).unwrap(),
        )
        .unwrap();

        let (report, rubric_path, memory_path) =
            run_debrief(&session_dir, std::slice::from_ref(&ctx_dir)).unwrap();
        assert!(
            report.total_score >= 90,
            "expected strong score, got {}",
            report.total_score
        );
        assert!(rubric_path.unwrap().is_file());
        let mem = memory_path.unwrap();
        assert!(mem.is_file());
        assert_eq!(
            classify_document_layer(
                "debrief_coaching.md",
                &std::fs::read_to_string(&mem).unwrap()
            ),
            "L3_memory"
        );

        // Weak session: filler opener, multi-project blend, no metrics, run-on jargon
        let weak_dir = dir.path().join("weak");
        std::fs::create_dir_all(&weak_dir).unwrap();
        std::fs::write(
            weak_dir.join("meeting_report.md"),
            "# Report\n- Candidate (ME): Um basically we used AlphaGateway and BetaIndexer together to utilize a deterministic framework that could facilitate everything across the whole enterprise without really stopping to measure anything specific at all\n",
        )
        .unwrap();
        let (weak, _, _) = run_debrief(&weak_dir, &[ctx_dir]).unwrap();
        assert!(
            weak.total_score < 65,
            "expected low score for weak session, got {}",
            weak.total_score
        );
        assert!(weak.coaching_rules.len() >= 3);
    }
}
