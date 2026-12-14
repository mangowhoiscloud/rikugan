use crate::{atomic_write, private_append, protocol::TurnLatencyRecord};
use anyhow::Result;
use serde_json::{Value, json};
use std::{
    io::Write,
    path::{Path, PathBuf},
};
use time::OffsetDateTime;

fn local() -> OffsetDateTime {
    OffsetDateTime::now_local().unwrap_or_else(|_| OffsetDateTime::now_utc())
}
pub(super) fn feed(path: &Path, mut payload: Value) {
    let now = local();
    payload["ts"] = json!(format!(
        "{:02}:{:02}:{:02}",
        now.hour(),
        now.minute(),
        now.second()
    ));
    let row = format!("{payload}\n");
    let result = if payload["event"] == "session_start" {
        atomic_write(path, row.as_bytes())
    } else {
        private_append(path).and_then(|mut file| file.write_all(row.as_bytes()))
    };
    if let Err(e) = result {
        eprintln!("Live feed unavailable: {e}")
    }
}
pub(super) fn emit(path: &Path, r: &TurnLatencyRecord, quick: &str, ko: &str) {
    feed(
        path,
        json!({
            "event":"turn",
            "turn_id":r.turn_id,
            "speaker":r.speaker,
            "en":r.english_text,
            "ko":r.korean_caption,
            "quick":quick,
            "quick_ko":ko,
            "yes":r.answer_yes,
            "yes_ko":r.answer_yes_ko,
            "no":r.answer_no,
            "no_ko":r.answer_no_ko,
            "ask":r.answer_ask,
            "ask_ko":r.answer_ask_ko,
            "stage":r.interview_stage,
            "next_q":r.predicted_next_q,
            "next_q_ko":r.predicted_next_q_ko,
            "next_a":r.predicted_next_a,
            "next_a_ko":r.predicted_next_a_ko,
            "recommended":r.answer_recommended,
            "points":r.answer_points,
            "badges":r.matched_badges,
            "no_card":r.no_card_skipped,
            "latency_ms":r.eot_to_first_answer_ms
        }),
    )
}
pub fn save_report(
    root: &Path,
    speaker: &str,
    pull: bool,
    turns: &[String],
    records: &[TurnLatencyRecord],
) -> Result<PathBuf> {
    let now = local();
    let ts = format!(
        "{}{:02}{:02}-{:02}{:02}{:02}",
        now.year(),
        now.month() as u8,
        now.day(),
        now.hour(),
        now.minute(),
        now.second()
    );
    std::fs::create_dir_all(root)?;
    let pid = std::process::id();
    let mut dir = root.join(format!("live-{ts}-{pid}"));
    let mut seq = 1u32;
    while dir.exists() {
        dir = root.join(format!("live-{ts}-{pid}-{seq}"));
        seq += 1;
    }
    std::fs::create_dir(&dir)?;
    atomic_write(
        &dir.join("records.json"),
        &serde_json::to_vec_pretty(records)?,
    )?;
    let mut lines = vec![format!(
        "# Rikugan Live Meeting Report ({ts})\n- **Speaker**: {speaker}\n- **Mode**: {}\n- **Interviewer Turns**: {} | **Total Dialogue Entries**: {}\n\n## Full Conversation Log\n",
        if pull { "PIN" } else { "AUTO" },
        records.len(),
        turns.len()
    )];
    lines.extend(turns.iter().map(|t| format!("- {t}")));
    if !records.is_empty() {
        lines.push("\n## Generated Answer Cards & Latency\n".into())
    }
    for r in records {
        lines.push(format!("### Turn #{} ({})", r.turn_id, r.interview_stage));
        for (k, v) in [
            ("EN", &r.english_text),
            ("KO", &r.korean_caption),
            ("SAY", &r.answer_say),
            ("뜻", &r.answer_say_ko),
            ("NEXT Q", &r.predicted_next_q),
            ("NEXT A", &r.predicted_next_a),
        ] {
            if !v.is_empty() {
                lines.push(format!("- **{k}**: {v}"))
            }
        }
        lines.extend(r.answer_points.iter().map(|p| format!("  - {p}")));
        lines.push(format!(
            "- **Latency**: ASR={:.0}ms | KO={:.0}ms | 1stAns={:.0}ms [{}]\n",
            r.asr_decode_ms,
            r.translate_ttft_ms.unwrap_or_default(),
            r.eot_to_first_answer_ms.unwrap_or_default(),
            r.answer_backend
        ));
    }
    let path = dir.join("meeting_report.md");
    atomic_write(&path, lines.join("\n").as_bytes())?;
    Ok(path)
}
