use crate::{atomic_write, head, now, tail};
use serde::{Deserialize, Serialize};
use std::{fs, path::PathBuf};

pub const CANDIDATE: &str = "Candidate (me):";
pub struct SessionMemoryStore {
    pub path: PathBuf,
    pub max_age_s: f64,
}
impl Default for SessionMemoryStore {
    fn default() -> Self {
        Self {
            path: "/tmp/rikugan_session_memory.json".into(),
            max_age_s: 1200.,
        }
    }
}
#[derive(Serialize, Deserialize)]
struct Snapshot {
    speaker: String,
    updated_at: f64,
    turns: Vec<String>,
}
impl SessionMemoryStore {
    pub fn load_if_recent(&self, speaker: &str) -> Vec<String> {
        let Some(mut s) = fs::read(&self.path)
            .ok()
            .and_then(|b| serde_json::from_slice::<Snapshot>(&b).ok())
        else {
            return vec![];
        };
        if speaker.trim().is_empty()
            || speaker.trim().to_lowercase() != s.speaker.trim().to_lowercase()
            || !(0.0..=self.max_age_s).contains(&(now() - s.updated_at))
        {
            return vec![];
        }
        s.turns.retain(|t| !t.trim().is_empty());
        s.turns.split_off(s.turns.len().saturating_sub(120))
    }
    pub fn save(&self, speaker: &str, turns: &[String]) -> std::io::Result<()> {
        atomic_write(
            &self.path,
            &serde_json::to_vec(&Snapshot {
                speaker: speaker.into(),
                updated_at: now(),
                turns: tail(turns, 120).to_vec(),
            })?,
        )
    }
    pub fn clear(&self) -> std::io::Result<()> {
        match fs::remove_file(&self.path) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            res => res,
        }
    }
}
pub fn build_rolling_memory_summary(
    turns: &[String],
    projects: &[String],
    questions: &[String],
    verbatim_tail: usize,
) -> String {
    let mut lines = vec![];
    if !projects.is_empty() {
        lines.push(format!(
            "- projects_discussed_chronological: {}",
            projects.join(" -> ")
        ))
    }
    if !questions.is_empty() {
        lines.push(format!(
            "- candidate_questions_already_asked: {}",
            tail(questions, 4).join(" | ")
        ))
    }
    let older: Vec<_> = turns[..turns.len().saturating_sub(verbatim_tail)]
        .iter()
        .filter(|s| !s.starts_with(CANDIDATE) && s.split_whitespace().nth(4).is_some())
        .map(|s| head(s, 110).trim_end())
        .collect();
    if !older.is_empty() {
        lines.push(format!(
            "- earlier_interviewer_topics: {}",
            tail(&older, 5).join(" ; ")
        ))
    }
    lines.join("\n")
}
