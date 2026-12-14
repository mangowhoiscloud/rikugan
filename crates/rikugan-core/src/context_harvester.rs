static TOKEN: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
    regex::Regex::new(r#"[a-zA-Z0-9][a-zA-Z0-9._+#/-]*|[가-힣]{2,}"#).expect("static pattern")
});
static METRIC: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
    regex::Regex::new(r#"(?i)\b\d+(?:\.\d+)?\s*(?:ms|s|x|k|m|gb|mb|tps|qps|rps|tok/s|hours?|days?|weeks?|months?)\b|(?i)\b\d+(?:\.\d+)?\s*[%×]"#).expect("static pattern")
});
const STOPWORDS: &[&str] = &[
    "about", "also", "and", "are", "been", "being", "can", "could", "did", "for", "from", "going",
    "good", "have", "here", "how", "into", "just", "know", "like", "made", "make", "more", "much",
    "our", "out", "over", "really", "should", "some", "take", "tell", "than", "that", "the",
    "them", "then", "there", "they", "think", "this", "very", "want", "was", "well", "were",
    "what", "when", "where", "which", "who", "why", "with", "would", "you", "your",
];
use crate::{
    atomic_write,
    context_harness::{ContextHarness, Document, classify_document_layer},
    elapsed_ms, head,
    protocol::ContextBadge,
    tail,
};
use notify::{RecommendedWatcher, RecursiveMode, Watcher};
use std::{
    collections::HashMap,
    fs, io,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant, SystemTime},
};
use walkdir::WalkDir;

pub fn tokenize(s: &str) -> Vec<String> {
    TOKEN
        .find_iter(s)
        .map(|m| m.as_str().trim_end_matches('.').to_ascii_lowercase())
        .filter(|t| t.len() >= 2 && STOPWORDS.binary_search(&t.as_str()).is_err())
        .collect()
}
#[derive(Debug)]
pub struct ContextChunk {
    pub chunk_id: String,
    pub source: String,
    pub section: String,
    pub text: String,
    pub metrics: Vec<String>,
    pub tf: HashMap<String, usize>,
    pub token_count: usize,
}
#[derive(Clone, Default)]
pub struct HotContext {
    pub chunks: Vec<(Arc<ContextChunk>, f64)>,
    pub badges: Vec<ContextBadge>,
    pub latency_ms: f64,
}
impl HotContext {
    pub fn format_for_prompt(&self, budget: usize) -> String {
        if self.chunks.is_empty() {
            return "(No extra excerpts matched; rely strictly on [PINNED FACT SHEET].)".into();
        }
        let mut evidence = String::new();
        let mut used = 0;
        for (i, (c, score)) in self.chunks.iter().enumerate() {
            let block = format!(
                "[EVIDENCE #{} · {} :: {} · score={score:.2}]\n{}",
                i + 1,
                c.source,
                c.section,
                c.text
            );
            used += block.chars().count();
            if used > budget && i > 0 {
                break;
            }
            if i > 0 {
                evidence.push_str("\n\n")
            }
            evidence.push_str(&block);
        }
        evidence
    }
}

fn split(source: &str, text: &str) -> Vec<Arc<ContextChunk>> {
    let mut chunks = vec![];
    let mut section = "Overview";
    let mut lines = vec![];
    for line in text.lines().chain(["# End"]) {
        let Some(m) = re!(r"^#{1,4}\s+(.+)$").captures(line.trim()) else {
            lines.push(line);
            continue;
        };
        let body = lines.join("\n");
        lines.clear();
        if body.trim().chars().count() >= 25 {
            let mut acc = String::new();
            for para in re!(r"\n{2,}").split(body.trim()).chain([""]) {
                if !acc.is_empty()
                    && (para.is_empty() || acc.chars().count() + para.chars().count() + 2 > 900)
                {
                    let tokens = tokenize(&format!("{section} {acc}"));
                    let token_count = tokens.len();
                    if token_count > 0 {
                        let mut tf = HashMap::new();
                        for t in tokens {
                            *tf.entry(t).or_default() += 1
                        }
                        let metrics = METRIC
                            .find_iter(&acc)
                            .take(4)
                            .map(|m| m.as_str().into())
                            .collect();
                        chunks.push(Arc::new(ContextChunk {
                            chunk_id: format!("{source}#{}", chunks.len()),
                            source: source.into(),
                            section: section.into(),
                            text: acc.trim().into(),
                            metrics,
                            tf,
                            token_count,
                        }));
                    }
                    acc.clear();
                }
                if !acc.is_empty() {
                    acc.push_str("\n\n")
                }
                acc.push_str(para);
            }
        }
        section = head(m.get(1).expect("matched heading").as_str().trim(), 80);
    }
    chunks
}

type Signature = Vec<(PathBuf, u64, SystemTime)>;
fn signature(paths: &[PathBuf]) -> Signature {
    let mut files = vec![];
    for path in paths {
        if path.is_file() {
            files.push(path.clone())
        } else if path.is_dir() {
            files.extend(
                WalkDir::new(path)
                    .sort_by_file_name()
                    .into_iter()
                    .filter_entry(|e| {
                        e.depth() == 0 || !e.file_name().to_string_lossy().starts_with('.')
                    })
                    .flatten()
                    .filter(|e| {
                        e.file_type().is_file()
                            && matches!(extension(e.path()).as_str(), "md" | "txt" | "pdf")
                    })
                    .take(80)
                    .map(|e| e.into_path()),
            );
            let coaching = path.join(".rikugan-memory/debrief_coaching.md");
            if coaching.is_file() && files.len() < 80 {
                files.push(coaching);
            }
        }
        if files.len() >= 80 {
            break;
        }
    }
    files
        .into_iter()
        .take(80)
        .filter_map(|p| {
            let m = p.metadata().ok()?;
            Some((p, m.len(), m.modified().ok()?))
        })
        .collect()
}
fn extension(p: &Path) -> String {
    p.extension()
        .unwrap_or_default()
        .to_string_lossy()
        .to_ascii_lowercase()
}
fn read_document(path: &Path, size: u64, time: SystemTime) -> io::Result<String> {
    if extension(path) != "pdf" {
        return Ok(String::from_utf8_lossy(&fs::read(path)?).into_owned());
    }
    let cache = path.with_file_name(".rikugan-pdf-cache").join(format!(
        "{}-{size}-{}.txt",
        path.file_stem().unwrap_or_default().to_string_lossy(),
        time.duration_since(SystemTime::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos()
    ));
    if let Ok(s) = fs::read_to_string(&cache) {
        return Ok(s);
    }
    let out = tempfile::NamedTempFile::new()?;
    let mut child = Command::new("pdftotext")
        .arg("-layout")
        .arg(path.canonicalize()?)
        .arg("-")
        .stdout(Stdio::from(out.reopen()?))
        .spawn()?;
    let start = Instant::now();
    loop {
        if let Some(status) = child.try_wait()? {
            if !status.success() {
                return Err(io::Error::other("pdftotext failed"));
            }
            break;
        }
        if start.elapsed() > Duration::from_secs(20) {
            let _ = child.kill();
            let _ = child.wait();
            return Err(io::ErrorKind::TimedOut.into());
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    let text = fs::read_to_string(out.path())?;
    if !text.trim().is_empty() {
        let _ = atomic_write(&cache, text.as_bytes());
    }
    Ok(text)
}

pub struct ContextHarvester {
    pub chunks: Vec<Arc<ContextChunk>>,
    pub pinned_fact_sheet: String,
    pub harness: ContextHarness,
    postings: HashMap<String, Vec<(usize, f64)>>,
    paths: Vec<PathBuf>,
    sig: Signature,
    last: Instant,
    dirty: Arc<AtomicBool>,
    watcher: Option<RecommendedWatcher>,
}
impl ContextHarvester {
    pub fn from_paths(paths: &[PathBuf]) -> Self {
        let paths: Vec<_> = paths.iter().map(|p| crate::expand_home(p)).collect();
        let sig = signature(&paths);
        let dirty = Arc::new(AtomicBool::new(false));
        let flag = dirty.clone();
        let watcher = if paths.is_empty() {
            None
        } else {
            notify::recommended_watcher(move |res: notify::Result<notify::Event>| {
                if res.is_err()
                    || res.is_ok_and(|ev| {
                        ev.paths.iter().any(|p| {
                            !p.components()
                                .any(|c| c.as_os_str().to_string_lossy().starts_with(".rikugan-"))
                        })
                    })
                {
                    flag.store(true, Ordering::Release);
                }
            })
            .ok()
            .map(|mut watcher| {
                for path in &paths {
                    let (dir, mode) = if path.is_dir() {
                        (path.as_path(), RecursiveMode::Recursive)
                    } else {
                        (path.parent().unwrap_or(path), RecursiveMode::NonRecursive)
                    };
                    if let Err(e) = watcher.watch(dir, mode) {
                        eprintln!("Context watcher using signature fallback: {e}")
                    }
                }
                watcher
            })
        };
        Self::index(paths, sig, dirty, watcher)
    }
    fn index(
        paths: Vec<PathBuf>,
        sig: Signature,
        dirty: Arc<AtomicBool>,
        watcher: Option<RecommendedWatcher>,
    ) -> Self {
        let root = paths
            .iter()
            .find(|p| p.is_dir())
            .map(PathBuf::as_path)
            .or_else(|| paths.iter().find(|p| p.is_file()).and_then(|p| p.parent()));
        let mut files = vec![];
        let mut chunks = vec![];
        for (path, size, time) in &sig {
            if !matches!(
                extension(path).as_str(),
                "pdf" | "md" | "txt" | "rst" | "json"
            ) {
                continue;
            }
            let text = match read_document(path, *size, *time) {
                Ok(t) => t,
                Err(e) => {
                    eprintln!("Cannot index {}: {e}", path.display());
                    continue;
                }
            };
            if text.trim().is_empty() {
                continue;
            }
            let name = path
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .to_string();
            let layer = classify_document_layer(&name, &text);
            let parts = split(&name, &text);
            chunks.extend(parts.iter().cloned());
            files.push(Document {
                path: path.clone(),
                name,
                layer,
                text,
                chunks: parts,
            });
        }
        let harness = ContextHarness::build(&files, root);
        if let Err(e) = harness.save_manifest() {
            eprintln!("Cannot save context manifest: {e}")
        }
        files.sort_by_key(|f| {
            (
                match f.layer {
                    "L0_profile" => 0,
                    "L2_company" => 1,
                    "L1_projects" => 2,
                    _ => 3,
                },
                f.name.clone(),
            )
        });
        let mut sheet = if files.is_empty() {
            "(No resume/context files loaded.)".into()
        } else {
            harness.format_harness_header()
        };
        for f in files {
            if sheet.chars().count() >= 14000 {
                break;
            }
            sheet.push_str(&format!("\n\n### [{}] {}\n", f.layer, f.name));
            sheet.push_str(head(
                f.text.trim(),
                14000_usize.saturating_sub(sheet.chars().count()),
            ));
        }
        // Precompute document length normalization, IDF and metric weighting once per revision.
        let n = chunks.len().max(1) as f64;
        let avg = chunks.iter().map(|c| c.token_count).sum::<usize>() as f64 / n;
        let mut postings: HashMap<String, Vec<(usize, f64)>> = HashMap::new();
        for (i, c) in chunks.iter().enumerate() {
            let norm = 1.5 * (0.25 + 0.75 * c.token_count as f64 / avg);
            let boost = if c.metrics.is_empty() { 1. } else { 1.12 };
            for (tok, count) in &c.tf {
                let tf = *count as f64;
                postings
                    .entry(tok.clone())
                    .or_default()
                    .push((i, boost * tf * 2.5 / (tf + norm)));
            }
        }
        for list in postings.values_mut() {
            let idf = ((n + 1.) / (list.len() as f64 + 0.5)).ln();
            for (_, s) in list {
                *s *= idf
            }
        }
        Self {
            harness,
            chunks,
            pinned_fact_sheet: sheet,
            postings,
            paths,
            sig,
            last: Instant::now(),
            dirty,
            watcher,
        }
    }
    pub fn reload_if_changed(&mut self, interval: Duration) -> bool {
        if self.paths.is_empty()
            || (!self.dirty.swap(false, Ordering::AcqRel) && self.last.elapsed() < interval)
        {
            return false;
        }
        self.last = Instant::now();
        let sig = signature(&self.paths);
        if sig == self.sig {
            return false;
        }
        *self = Self::index(
            self.paths.clone(),
            sig,
            self.dirty.clone(),
            self.watcher.take(),
        );
        true
    }
    pub fn harvest(&self, query: &str, recent: &[String], k: usize, hint: &str) -> HotContext {
        let start = Instant::now();
        if query.trim().is_empty() || self.chunks.is_empty() {
            return HotContext::default();
        }
        let q = tokenize(query);
        let mut scores = vec![0.; self.chunks.len()];
        let mut add = |tokens: Vec<String>, w: f64| {
            for tok in tokens {
                if let Some(list) = self.postings.get(&tok) {
                    for &(idx, score) in list {
                        scores[idx] += w * score;
                    }
                }
            }
        };
        for t in tail(recent, 2) {
            add(tokenize(t), 0.35)
        }
        if !hint.is_empty() {
            add(tokenize(hint), if q.len() <= 4 { 1.4 } else { 0.85 })
        }
        add(q, 1.);
        let mut ranked: Vec<_> = scores
            .into_iter()
            .enumerate()
            .filter(|(_, s)| *s > 0.)
            .collect();
        let cmp = |a: &(usize, f64), b: &(usize, f64)| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0));
        if ranked.len() > k {
            ranked.select_nth_unstable_by(k, cmp);
            ranked.truncate(k)
        }
        ranked.sort_unstable_by(cmp);
        let chunks: Vec<_> = ranked
            .into_iter()
            .map(|(i, s)| (self.chunks[i].clone(), s))
            .collect();
        let badges = chunks
            .iter()
            .map(|(c, s)| {
                let mut label = head(&c.section, 24).to_string();
                if let Some(m) = c.metrics.first() {
                    label.push_str(&format!(" · {m}"))
                }
                ContextBadge {
                    id: c.chunk_id.clone(),
                    label,
                    score: (s * 100.).round() / 100.,
                }
            })
            .collect();
        HotContext {
            chunks,
            badges,
            latency_ms: elapsed_ms(start),
        }
    }
}

impl ContextHarvester {
    /// Retain the old immutable snapshot for in-flight turns while indexing off the audio path.
    pub(crate) fn monitor(self: Arc<Self>) -> tokio::sync::watch::Receiver<Arc<Self>> {
        let (tx, rx) = tokio::sync::watch::channel(self.clone());
        if !self.paths.is_empty() {
            std::thread::spawn(move || {
                let mut current = self;
                let mut last = Instant::now();
                while !tx.is_closed() {
                    std::thread::sleep(Duration::from_millis(80));
                    if !current.dirty.swap(false, Ordering::AcqRel)
                        && last.elapsed() < Duration::from_secs(2)
                    {
                        continue;
                    }
                    last = Instant::now();
                    if signature(&current.paths) != current.sig {
                        current = Arc::new(Self::from_paths(&current.paths));
                        if tx.send(current.clone()).is_err() {
                            break;
                        }
                    }
                }
            });
        }
        rx
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn monitor_publishes_new_snapshot_without_mutating_inflight_turn() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().to_path_buf();
        let original = Arc::new(ContextHarvester::from_paths(std::slice::from_ref(&root)));
        let mut updates = original.clone().monitor();
        fs::write(
            root.join("work.txt"),
            "Verified a latency reduction across streaming replicas.",
        )
        .unwrap();
        tokio::time::timeout(Duration::from_secs(5), updates.changed())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            updates
                .borrow()
                .harvest("replicas", &[], 1, "")
                .chunks
                .len(),
            1
        );
        assert!(original.chunks.is_empty());
    }
}
