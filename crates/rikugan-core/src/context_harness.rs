static PROFILE_HINTS: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
    regex::Regex::new(
        r#"(?i)(?:resume|cv|profile|summary|pinned|bio|about[-_]?me|background|00[-_])"#,
    )
    .expect("static pattern")
});
static COMPANY_HINTS: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
    regex::Regex::new(r#"(?i)(?:company|role|jd|job[-_]?desc|interviewer|recruiter|playbook|guide|values|culture|blog|podcast|framework|research|target|interview)"#).expect("static pattern")
});
static MEMORY_HINTS: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
    regex::Regex::new(
        r#"(?i)(?:memory|session|debrief|transcript|retro|history|learned|notes[-_]?log)"#,
    )
    .expect("static pattern")
});
static PROJECT_SECTION_SKIP: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
    regex::Regex::new(r#"(?i)^(?:overview|summary|education|skills|technical\s+skills|awards?|honors?|contact|experience|work\s+experience|projects?|personal\s+projects?|certifications?|publications?|languages?|interests?|references?|strict\s+honesty|candidate\s+profile|usage\s+rule|table\s+of\s+contents|introduction|conclusion|appendix|\d+\.\s*(?:summary|overview|role|company|conclusion|next\s+steps))$"#).expect("static pattern")
});
static TECH_TERM: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
    regex::Regex::new(r#"\b(?:[A-Z][a-zA-Z0-9.+/-]{2,}|[a-z]+-[a-z0-9-]+|τ²-bench|tau-2-bench|tau-i18n|k8s|gRPC|GraphQL|Next\.js|TypeScript|Python|Swift|Rust|Kubernetes|LangGraph|PostgreSQL|Redis|Kafka|Envoy|OpenTelemetry|SQLite|OAuth)\b"#).expect("static pattern")
});
use crate::timestamp;
use crate::{atomic_write, context_harvester::ContextChunk, head};
use regex::Regex;
use serde::Serialize;
use serde_json::json;
use std::{
    collections::BTreeMap,
    fs,
    io::Write,
    path::{Path, PathBuf},
    sync::Arc,
};

pub const LAYER_ORDER: [&str; 4] = ["L0_profile", "L1_projects", "L2_company", "L3_memory"];
pub fn classify_document_layer(name: &str, content: &str) -> &'static str {
    if MEMORY_HINTS.is_match(name) {
        return LAYER_ORDER[3];
    }
    if PROFILE_HINTS.is_match(name) {
        return LAYER_ORDER[0];
    }
    if COMPANY_HINTS.is_match(name) {
        return LAYER_ORDER[2];
    }
    let s = head(content, 600).to_lowercase();
    let hits = |terms: &[&str]| terms.iter().filter(|term| s.contains(**term)).count() >= 2;
    if hits(&[
        "education",
        "technical skills",
        "work experience",
        "summary",
        "curriculum vitae",
    ]) {
        LAYER_ORDER[0]
    } else if hits(&[
        "interviewer",
        "hiring",
        "core values",
        "business model",
        "rubric",
        "playbook",
    ]) {
        LAYER_ORDER[2]
    } else {
        LAYER_ORDER[1]
    }
}

#[derive(Debug, Serialize)]
pub struct ClassifiedDocument {
    pub path: PathBuf,
    pub name: String,
    pub layer: &'static str,
    pub chars: usize,
    pub chunk_count: usize,
    pub extracted_projects: Vec<String>,
}
#[derive(Debug, Serialize)]
pub struct ProjectEntity {
    pub name: String,
    pub aliases: Vec<String>,
    pub search_hint: String,
    pub fact_guard: String,
    pub source: String,
    pub metrics: Vec<String>,
    #[serde(skip)]
    pattern: Regex,
}
impl ProjectEntity {
    pub fn matches(&self, s: &str) -> bool {
        self.pattern.is_match(s)
    }
}
fn project_name(section: &str) -> Option<String> {
    if PROJECT_SECTION_SKIP.is_match(section)
        || re!(r"(?i)^(?:Q\d+|(?:Round|Level|Layer|Part|Step|Rule)\s*\d+)\b").is_match(section)
    {
        return None;
    }
    let clean = re!(r"^(?:Card\s*\d+\.?|\d+(?:\.\d+)*\.?|[A-Z]\.)\s*")
        .replace(section, "")
        .replace(['*', '\x60'], "");
    let first = re!(r"—|–|\s-\s|·|\||:").split(&clean).next()?.trim();
    let name = re!(r"\([^)]*\)$").replace(first, "");
    let name = head(name.trim(), 48);
    (name.chars().count() >= 2
        && name.split_whitespace().count() <= 5
        && !PROJECT_SECTION_SKIP.is_match(name))
    .then(|| name.to_owned())
}

fn extract(chunks: Vec<&ContextChunk>) -> Vec<ProjectEntity> {
    let mut groups: Vec<(String, Vec<&ContextChunk>)> = vec![];
    for c in chunks {
        if let Some(name) = project_name(&c.section) {
            if let Some(group) = groups.iter_mut().find(|(s, _)| s == &name) {
                group.1.push(c)
            } else {
                groups.push((name, vec![c]))
            }
        }
    }
    groups
        .into_iter()
        .filter_map(|(name, group)| project_entity(name, &group))
        .take(24)
        .collect()
}

fn project_entity(name: String, group: &[&ContextChunk]) -> Option<ProjectEntity> {
    let text = group
        .iter()
        .take(3)
        .map(|c| c.text.as_str())
        .collect::<Vec<_>>()
        .join(" ");
    if text.trim().chars().count() < 40 {
        return None;
    }
    let mut metrics = vec![];
    for metric in group.iter().flat_map(|c| &c.metrics) {
        if !metrics.contains(metric) {
            metrics.push(metric.clone())
        }
        if metrics.len() == 5 {
            break;
        }
    }
    let source = group[0].source.clone();
    let mut keywords = vec![];
    let sample = format!("{name} {}", head(&text, 500));
    for m in TECH_TERM.find_iter(&sample) {
        let word = m.as_str();
        if !word.eq_ignore_ascii_case(&name) && !keywords.contains(&word) {
            keywords.push(word)
        }
        if keywords.len() == 10 {
            break;
        }
    }
    let mut aliases = vec![];
    let compact = re!(r"[^a-zA-Z0-9가-힣]+").replace_all(&name, "");
    if compact != name && compact.chars().count() >= 3 {
        aliases.push(compact.into_owned())
    }
    if name.contains('²') {
        aliases.extend([name.replace('²', "2"), name.replace('²', " squared")])
    }
    let terms = std::iter::once(&name)
        .chain(&aliases)
        .map(|s| regex::escape(s))
        .collect::<Vec<_>>()
        .join("|");
    let pattern = Regex::new(&format!(
        r"(?i)(?:^|[^\p{{L}}\p{{N}}_])(?:{terms})(?:$|[^\p{{L}}\p{{N}}_])"
    ))
    .ok()?;
    let search_hint = format!(
        "{name} {} {}",
        keywords.join(" "),
        metrics
            .iter()
            .take(4)
            .cloned()
            .collect::<Vec<_>>()
            .join(" ")
    )
    .trim()
    .to_owned();
    let first = head(&text, 220);
    let first = &first[..re!(r"[.!?]\s|\n")
        .find(first)
        .map_or(first.len(), |m| m.start() + 1)];
    let fact_guard = format!(
        "{name} facts are strictly scoped to its verified excerpts ({}). Do NOT blend metrics or details from other projects into {name}.",
        first.trim()
    );
    Some(ProjectEntity {
        name,
        aliases,
        pattern,
        search_hint,
        fact_guard,
        metrics,
        source,
    })
}

pub struct ContextHarness {
    pub documents: Vec<ClassifiedDocument>,
    pub projects: Vec<ProjectEntity>,
    pub memory_dir: Option<PathBuf>,
    pub layer_summaries: BTreeMap<&'static str, Vec<String>>,
}
pub(crate) struct Document {
    pub path: PathBuf,
    pub name: String,
    pub layer: &'static str,
    pub text: String,
    pub chunks: Vec<Arc<ContextChunk>>,
}
impl ContextHarness {
    pub(crate) fn build(files: &[Document], root: Option<&Path>) -> Self {
        let mut layers: BTreeMap<_, Vec<_>> = LAYER_ORDER.map(|k| (k, vec![])).into();
        let mut chunks = vec![];
        let mut documents = vec![];
        for f in files {
            let mut extracted_projects = vec![];
            if matches!(f.layer, "L0_profile" | "L1_projects") {
                let parts = f.chunks.iter().map(Arc::as_ref);
                chunks.extend(parts.clone());
                extracted_projects = extract(parts.collect())
                    .into_iter()
                    .map(|p| p.name)
                    .collect();
            }
            layers.entry(f.layer).or_default().push(f.name.clone());
            documents.push(ClassifiedDocument {
                path: f.path.clone(),
                name: f.name.clone(),
                layer: f.layer,
                chars: f.text.chars().count(),
                chunk_count: f.chunks.len(),
                extracted_projects,
            });
        }
        Self {
            documents,
            projects: extract(chunks),
            memory_dir: root.map(|r| r.join(".rikugan-memory")),
            layer_summaries: layers,
        }
    }
    pub fn match_project(&self, s: &str) -> Option<&ProjectEntity> {
        self.projects.iter().find(|p| p.matches(s))
    }
    pub fn vocabulary_hints(&self) -> Vec<String> {
        let mut hints = vec![];
        for p in &self.projects {
            for term in std::iter::once(p.name.as_str()).chain(
                p.search_hint
                    .split_whitespace()
                    .filter(|s| s.chars().count() >= 3),
            ) {
                if !hints.iter().any(|s| s == term) {
                    hints.push(term.to_string())
                }
                if hints.len() == 40 {
                    return hints;
                }
            }
        }
        hints
    }
    pub fn format_harness_header(&self) -> String {
        let mut lines = vec!["[LAYERED CONTEXT HARNESS (auto-classified)]".to_owned()];
        for (key, names) in &self.layer_summaries {
            if !names.is_empty() {
                lines.push(format!(
                    "- {key}: {}",
                    names[..names.len().min(8)].join(", ")
                ))
            }
        }
        if !self.projects.is_empty() {
            lines.push(format!(
                "- indexed_projects ({}): {}",
                self.projects.len(),
                self.projects
                    .iter()
                    .take(12)
                    .map(|p| p.name.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            ))
        }
        lines.join("\n")
    }
    pub fn save_manifest(&self) -> std::io::Result<Option<PathBuf>> {
        let Some(dir) = &self.memory_dir else {
            return Ok(None);
        };
        let path = dir.join("harness_manifest.json");
        let data = json!({"updated_at":timestamp(),"layers":self.layer_summaries,"documents":self.documents,"projects":self.projects,"vocabulary_hints":self.vocabulary_hints()});
        atomic_write(&path, &serde_json::to_vec_pretty(&data)?)?;
        Ok(Some(path))
    }
    pub fn accumulate_memory(
        &self,
        speaker: &str,
        stage: &str,
        question: &str,
        answer: &str,
        project: &str,
        next_q: &str,
    ) -> std::io::Result<()> {
        let Some(dir) = &self.memory_dir else {
            return Ok(());
        };
        if question.trim().is_empty() {
            return Ok(());
        }
        fs::create_dir_all(dir)?;
        let entry = json!({"ts":timestamp(),"speaker":speaker,"stage":stage,"question":question.trim(),"answer":answer.trim(),"project":project,"next_q":next_q.trim()});
        let mut file = crate::private_append(&dir.join("accumulated_memory.jsonl"))?;
        file.write_all(format!("{entry}\n").as_bytes())
    }
}
