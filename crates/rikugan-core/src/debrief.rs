use crate::{
    atomic_write, context_harvester::ContextHarvester, protocol::TurnLatencyRecord,
    session_memory::CANDIDATE, timestamp,
};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashSet,
    path::{Path, PathBuf},
};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AxisScore {
    pub name: String,
    pub score: u8,
    pub max_score: u8,
    pub assessed: bool,
    pub summary: String,
    pub findings: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct DebriefReport {
    pub generated_at: String,
    pub source_path: PathBuf,
    pub source_kind: String,
    pub total_turns: usize,
    pub candidate_turns: usize,
    pub malformed_lines: usize,
    pub total_score: u8,
    pub max_score: u8,
    pub grade: String,
    pub axes: Vec<AxisScore>,
    pub coaching_rules: Vec<String>,
}

#[derive(Default)]
struct ParsedSession {
    records: Vec<TurnLatencyRecord>,
    candidate_utterances: Vec<String>,
    malformed_lines: usize,
}

fn parse_candidate_lines_from_markdown(md: &str, out: &mut Vec<String>) {
    let prefix_low = format!("- {}", CANDIDATE.to_ascii_lowercase());
    for line in md.lines() {
        let trimmed = line.trim();
        let low = trimmed.to_ascii_lowercase();
        if low.starts_with(&prefix_low) {
            let rest = trimmed[prefix_low.len()..].trim();
            if !rest.is_empty() {
                out.push(rest.to_owned());
            }
        }
    }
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
            parse_candidate_lines_from_markdown(&md, &mut out.candidate_utterances);
        }
    } else if path.extension().and_then(|s| s.to_str()) == Some("md") {
        let md = std::fs::read_to_string(path)?;
        parse_candidate_lines_from_markdown(&md, &mut out.candidate_utterances);
    } else if path.extension().and_then(|s| s.to_str()) == Some("jsonl") {
        let raw = std::fs::read_to_string(path)?;
        for line in raw.lines().filter(|l| !l.trim().is_empty()) {
            let Ok(v) = serde_json::from_str::<serde_json::Value>(line) else {
                out.malformed_lines += 1;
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

/// Splits sentences only on terminal punctuation followed by whitespace or end-of-string
/// so decimals like `0.1%` or `3.6` are never split mid-sentence.
fn split_sentences(text: &str) -> Vec<&str> {
    let mut sentences = Vec::new();
    let mut start = 0usize;
    for m in re!(r"[.!?](?:\s+|$)").find_iter(text) {
        let seg = text[start..m.start()].trim();
        if !seg.is_empty() {
            sentences.push(seg);
        }
        start = m.end();
    }
    let tail = text[start..].trim();
    if !tail.is_empty() {
        sentences.push(tail);
    }
    sentences
}

fn normalize_metric(m: &str) -> String {
    m.chars()
        .filter(|c| !c.is_whitespace())
        .collect::<String>()
        .to_ascii_lowercase()
}

/// Evaluates a saved Rikugan meeting session (`records.json`, `meeting_report.md`, or `live_feed.jsonl`)
/// across the 4 Passing-Level Interview Axes and optionally writes coaching rules to `L3_memory`.
pub fn run_debrief(
    session_path: &Path,
    context_paths: &[PathBuf],
    include_generated: bool,
) -> Result<(DebriefReport, Option<PathBuf>, Option<PathBuf>)> {
    let session = load_session(session_path)?;
    let ctx = if context_paths.is_empty() {
        None
    } else {
        Some(ContextHarvester::from_paths(context_paths))
    };

    let (source_kind, spoken): (&str, Vec<String>) = if !session.candidate_utterances.is_empty() {
        ("candidate_speech", session.candidate_utterances.clone())
    } else if include_generated {
        let generated: Vec<String> = session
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
            .collect();
        ("generated_cards", generated)
    } else {
        ("none", Vec::new())
    };

    if spoken.is_empty() {
        let msg = if include_generated {
            "No candidate speech or non-empty generated answers found to score."
        } else {
            "No actual candidate speech ('Candidate (me):') recorded in session. Pass --include-generated to grade AI rehearsal cards."
        };
        let report = DebriefReport {
            generated_at: timestamp(),
            source_path: session_path.to_path_buf(),
            source_kind: source_kind.into(),
            total_turns: session.records.len(),
            candidate_turns: 0,
            malformed_lines: session.malformed_lines,
            total_score: 0,
            max_score: 100,
            grade: "INSUFFICIENT_EVIDENCE".into(),
            axes: vec![],
            coaching_rules: vec![msg.into()],
        };
        return Ok((report, None, None));
    }

    let sample_count = spoken.len();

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
    let axis1_penalty = ((weak_openers.saturating_mul(6) + long_first_sentences.saturating_mul(5))
        .saturating_mul(25))
    .div_ceil(sample_count.saturating_mul(10))
    .min(20) as u8;
    let axis1 = AxisScore {
        name: "Conclusion-First Clarity".into(),
        score: 25u8.saturating_sub(axis1_penalty),
        max_score: 25,
        assessed: true,
        summary: format!(
            "{weak_openers} weak openers, {long_first_sentences} verbose openings across {sample_count} turns"
        ),
        findings: axis1_findings,
    };

    // Axis 2: Single-Project Lock Adherence (assessed only when --context has indexed projects)
    let has_projects = ctx.as_ref().is_some_and(|c| !c.harness.projects.is_empty());
    let mut multi_project_turns = 0usize;
    let mut axis2_findings = Vec::new();
    if let Some(h) = ctx.as_ref().map(|c| &c.harness)
        && has_projects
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
    let axis2 = if has_projects {
        let penalty = multi_project_turns.saturating_mul(6).min(18) as u8;
        AxisScore {
            name: "Single-Project Lock".into(),
            score: 25u8.saturating_sub(penalty),
            max_score: 25,
            assessed: true,
            summary: if multi_project_turns == 0 {
                "Clean single-project isolation across all turns".into()
            } else {
                format!("{multi_project_turns} turn(s) blended multiple projects")
            },
            findings: axis2_findings,
        }
    } else {
        AxisScore {
            name: "Single-Project Lock".into(),
            score: 0,
            max_score: 0,
            assessed: false,
            summary:
                "Unassessed (pass --context with indexed projects to verify entity boundaries)"
                    .into(),
            findings: vec![],
        }
    };

    // Axis 3: Metric Grounding (cross-checked against ContextHarness evidence when available)
    let metric_re = re!(
        r"(?i)\b\d+(?:\.\d+)?\s*(?:ms|s|x|k|m|gb|mb|tps|qps|rps|hours?|days?|weeks?|months?|/\d+)\b|\b\d+(?:\.\d+)?\s*[%×]"
    );
    let known_metrics: HashSet<String> = ctx
        .as_ref()
        .map(|c| {
            // Pull supporting evidence STRICTLY from L0_profile / L1_projects (never from L3_memory
            // debrief coaching notes, so previously rejected claims cannot self-validate).
            let allowed_sources: HashSet<&str> = c
                .harness
                .documents
                .iter()
                .filter(|d| matches!(d.layer, "L0_profile" | "L1_projects"))
                .map(|d| d.name.as_str())
                .collect();
            c.harness
                .projects
                .iter()
                .flat_map(|p| p.metrics.iter())
                .map(|m| normalize_metric(m))
                .chain(
                    c.chunks
                        .iter()
                        .filter(|ch| allowed_sources.contains(ch.source.as_str()))
                        .flat_map(|ch| {
                            ch.metrics
                                .iter()
                                .map(|m| normalize_metric(m))
                                .chain(
                                    metric_re
                                        .find_iter(&ch.text)
                                        .map(|m| normalize_metric(m.as_str())),
                                )
                                .collect::<Vec<_>>()
                        }),
                )
                .collect()
        })
        .unwrap_or_default();

    let mut grounded_turns = 0usize;
    let mut unverified_claims = 0usize;
    let mut axis3_findings = Vec::new();
    for (idx, utt) in spoken.iter().enumerate() {
        let found: Vec<String> = metric_re
            .find_iter(utt)
            .map(|m| m.as_str().to_owned())
            .collect();
        if found.is_empty() {
            continue;
        }
        if known_metrics.is_empty() {
            grounded_turns += 1;
        } else {
            let mut turn_verified = false;
            for claim in &found {
                if known_metrics.contains(&normalize_metric(claim)) {
                    turn_verified = true;
                } else {
                    unverified_claims += 1;
                    if axis3_findings.len() < 3 {
                        axis3_findings.push(format!(
                            "Turn #{}: metric '{claim}' not found in loaded context evidence",
                            idx + 1
                        ));
                    }
                }
            }
            if turn_verified {
                grounded_turns += 1;
            }
        }
    }
    let ratio = (grounded_turns * 100) / sample_count;
    let mut axis3_score: u8 = match ratio {
        60..=100 => 25,
        40..=59 => 21,
        20..=39 => 16,
        1..=19 => 12,
        _ => 8,
    };
    if unverified_claims > 0 {
        let penalty = unverified_claims.saturating_mul(4).min(12) as u8;
        axis3_score = axis3_score.saturating_sub(penalty);
    }
    if ratio < 50 && axis3_findings.len() < 3 {
        axis3_findings.push(format!(
            "Only {grounded_turns}/{sample_count} turns ({ratio}%) cited a verified metric (target >=50%)"
        ));
    }
    let axis3 = AxisScore {
        name: if known_metrics.is_empty() {
            "Metric Presence (Unverified)".into()
        } else {
            "Verified Metric Grounding".into()
        },
        score: axis3_score,
        max_score: 25,
        assessed: true,
        summary: if known_metrics.is_empty() {
            format!(
                "{grounded_turns}/{sample_count} turns ({ratio}%) cited quantitative metrics (pass --context to verify)"
            )
        } else {
            format!(
                "{grounded_turns}/{sample_count} turns ({ratio}%) verified against context; {unverified_claims} unverified metric(s)"
            )
        },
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
    let run_on_penalty = run_on_sentences.saturating_mul(3).min(9) as u8;
    let jargon_penalty = jargon_hits.saturating_mul(2).min(6) as u8;
    axis4_score = axis4_score
        .saturating_sub(run_on_penalty)
        .saturating_sub(jargon_penalty);
    let axis4 = AxisScore {
        name: "Sentence Brevity & Anti-Slur".into(),
        score: axis4_score,
        max_score: 25,
        assessed: true,
        summary: format!(
            "Avg {avg_words:.1} words/sentence, {run_on_sentences} run-ons (>24w), {jargon_hits} stiff jargon hits"
        ),
        findings: axis4_findings,
    };

    let axes = vec![axis1, axis2, axis3, axis4];
    let total_score: u8 = axes.iter().filter(|a| a.assessed).map(|a| a.score).sum();
    let max_score: u8 = axes
        .iter()
        .filter(|a| a.assessed)
        .map(|a| a.max_score)
        .sum();
    let pct = if max_score == 0 {
        0
    } else {
        (total_score as u16 * 100) / max_score as u16
    };
    let grade = match pct {
        90..=100 => "PASS · STRONG HIRE",
        78..=89 => "PASS · HIRE",
        65..=77 => "BORDERLINE · NEEDS TIGHTENING",
        _ => "NO-PASS · REHEARSE CORE STORIES",
    }
    .to_owned();

    let mut coaching_rules = Vec::new();
    if axes[0].score < 22 {
        coaching_rules.push(
            "Lead sentence #1 in <=15 words with a direct conclusion and zero filler openers."
                .into(),
        );
    }
    if axes[1].assessed && axes[1].score < 22 {
        coaching_rules.push(
            "Lock strictly onto ONE project per question; never mix stacks or metrics across projects."
                .into(),
        );
    }
    if axes[2].score < 21 {
        coaching_rules.push(
            "Anchor every technical story with 1 context-verified metric (latency, pass rate, or throughput) before closing."
                .into(),
        );
    }
    if axes[3].score < 22 {
        coaching_rules.push(
            "End sentences decisively with a hard period at <=16 words; replace corporate jargon with plain verbs."
                .into(),
        );
    }
    if coaching_rules.is_empty() {
        coaching_rules.push(
            "Maintain crisp <=15-word conclusion-first sentences and explicit context-verified metric anchors."
                .into(),
        );
    }

    let report = DebriefReport {
        generated_at: timestamp(),
        source_path: session_path.to_path_buf(),
        source_kind: source_kind.into(),
        total_turns: session.records.len().max(spoken.len()),
        candidate_turns: spoken.len(),
        malformed_lines: session.malformed_lines,
        total_score,
        max_score,
        grade,
        axes,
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
        format!(
            "- **Score**: {}/{} (**{}**) · **Source**: `{}`",
            r.total_score, r.max_score, r.grade, r.source_kind
        ),
        format!(
            "- **Turns Evaluated**: {} (Candidate utterances: {})",
            r.total_turns, r.candidate_turns
        ),
    ];
    if r.malformed_lines > 0 {
        lines.push(format!(
            "- **Malformed JSONL lines skipped**: {}",
            r.malformed_lines
        ));
    }
    lines.push(String::new());
    if !r.axes.is_empty() {
        lines.push("## 4-Axis Breakdown".into());
        for axis in &r.axes {
            let label = if axis.assessed {
                format!("{}/{}", axis.score, axis.max_score)
            } else {
                "UNASSESSED".into()
            };
            lines.push(format!("- **{} ({label})**: {}", axis.name, axis.summary));
            for f in &axis.findings {
                lines.push(format!("  - {f}"));
            }
        }
        lines.push(String::new());
    }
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
    use crate::pipeline::save_report;

    #[test]
    fn save_report_to_debrief_to_next_session_l3_memory_roundtrip() {
        let dir = tempfile::tempdir().unwrap();
        let ctx_dir = dir.path().join("ctx");
        std::fs::create_dir_all(&ctx_dir).unwrap();
        std::fs::write(
            ctx_dir.join("01_projects.md"),
            "## AlphaGateway\nBuilt an idempotent refund gateway cutting p99 latency to 45ms and keeping error rate at 0.1%.\n\n## BetaIndexer\nBuilt a search indexer processing 10k docs/sec with Rust.\n",
        )
        .unwrap();

        let turns = vec![
            "Lead: Walk me through AlphaGateway.".into(),
            format!(
                "{CANDIDATE} AlphaGateway handled refunds idempotently. We cut p99 latency to 45ms and kept error rate at 0.1%."
            ),
            "Lead: How did you test it?".into(),
            format!("{CANDIDATE} We kept p99 latency at 45ms under load."),
        ];
        let records = vec![TurnLatencyRecord {
            turn_id: 1,
            speaker: "Lead".into(),
            english_text: "Walk me through AlphaGateway.".into(),
            answer_say: "AI card text that must NOT be graded when real speech exists.".into(),
            ..Default::default()
        }];
        let report_file =
            save_report(&dir.path().join("sessions"), "Lead", true, &turns, &records).unwrap();
        let session_dir = report_file.parent().unwrap();

        let (report, rubric_path, memory_path) =
            run_debrief(session_dir, std::slice::from_ref(&ctx_dir), false).unwrap();
        assert_eq!(report.source_kind, "candidate_speech");
        assert_eq!(report.candidate_turns, 2);
        assert!(
            report.total_score >= 90,
            "expected strong score, got {}/{}",
            report.total_score,
            report.max_score
        );
        assert!(rubric_path.unwrap().is_file());
        assert!(memory_path.unwrap().is_file());

        // Verify decimal 0.1% was NOT split into two sentences
        assert_eq!(
            split_sentences("We kept error rate at 0.1% under load.").len(),
            1
        );

        // Verify next session's ContextHarvester ACTUALLY loads debrief_coaching.md into L3_memory
        let reloaded = ContextHarvester::from_paths(std::slice::from_ref(&ctx_dir));
        assert!(
            reloaded
                .harness
                .layer_summaries
                .get("L3_memory")
                .is_some_and(|v| v.iter().any(|n| n == "debrief_coaching.md")),
            "next session must automatically load debrief_coaching.md as L3_memory"
        );
    }

    #[test]
    fn empty_records_return_insufficient_evidence_and_unverified_metrics_are_penalized() {
        let dir = tempfile::tempdir().unwrap();
        let ctx_dir = dir.path().join("ctx");
        std::fs::create_dir_all(&ctx_dir).unwrap();
        std::fs::write(
            ctx_dir.join("01_projects.md"),
            "## AlphaGateway\nBuilt an idempotent payment gateway in Rust that cut p99 latency to 45ms under production traffic.\n",
        )
        .unwrap();

        let empty_rec = dir.path().join("empty.json");
        std::fs::write(
            &empty_rec,
            serde_json::to_vec(&vec![TurnLatencyRecord::default()]).unwrap(),
        )
        .unwrap();
        let (empty_rep, _, _) = run_debrief(&empty_rec, &[], false).unwrap();
        assert_eq!(empty_rep.grade, "INSUFFICIENT_EVIDENCE");
        assert_eq!(empty_rep.total_score, 0);

        let fake_rec = dir.path().join("fake.json");
        std::fs::write(
            &fake_rec,
            serde_json::to_vec(&vec![TurnLatencyRecord {
                turn_id: 1,
                answer_say: "We cut latency by 999%.".into(),
                ..Default::default()
            }])
            .unwrap(),
        )
        .unwrap();
        let (fake_rep, _, _) =
            run_debrief(&fake_rec, std::slice::from_ref(&ctx_dir), true).unwrap();
        // Unverified 999% must NOT get 25/25 metric grounding
        assert!(fake_rep.axes[2].score <= 8);
        assert!(fake_rep.total_score < 90);
        // Running a second debrief after debrief_coaching.md was written must STILL reject 999%
        let (fake_rep2, _, _) = run_debrief(&fake_rec, &[ctx_dir], true).unwrap();
        assert!(fake_rep2.axes[2].score <= 8);
    }
}
