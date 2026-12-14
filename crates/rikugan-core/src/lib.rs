//! Shared streaming meeting engine and native wire contracts.
macro_rules! re {
    ($pattern:literal) => {{
        static RE: std::sync::LazyLock<regex::Regex> =
            std::sync::LazyLock::new(|| regex::Regex::new($pattern).expect("static pattern"));
        &*RE
    }};
}

pub mod answer_engine;
pub mod asr_engine;
pub mod auth;
pub mod benchmarks;
pub mod config;
pub mod context_harness;
pub mod context_harvester;
pub mod debrief;
pub mod http_client;
pub mod live_translate;
pub mod live_ws;
pub mod pipeline;
pub mod prompt_injector;
pub mod protocol;
pub mod session_memory;
pub mod translator;
pub mod vad_segmenter;
pub mod zoom_ax;

fn head(s: &str, n: usize) -> &str {
    &s[..s.char_indices().nth(n).map_or(s.len(), |(i, _)| i)]
}
fn tail<T>(items: &[T], n: usize) -> &[T] {
    &items[items.len().saturating_sub(n)..]
}
fn elapsed_ms(t: std::time::Instant) -> f64 {
    t.elapsed().as_secs_f64() * 1000.0
}

fn atomic_write(path: &std::path::Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(std::path::Path::new("."));
    std::fs::create_dir_all(parent)?;
    let mut tmp = tempfile::NamedTempFile::new_in(parent)?;
    tmp.write_all(bytes)?;
    tmp.persist(path)?;
    Ok(())
}
fn now() -> f64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs_f64()
}
fn private_append(path: &std::path::Path) -> std::io::Result<std::fs::File> {
    let mut opt = std::fs::OpenOptions::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opt.mode(0o600).custom_flags(libc::O_NOFOLLOW);
    }
    opt.create(true).append(true).open(path)
}
fn expand_home(p: &std::path::Path) -> std::path::PathBuf {
    if let Ok(rel) = p.strip_prefix("~")
        && let Some(home) = std::env::home_dir()
    {
        home.join(rel)
    } else {
        p.to_owned()
    }
}
fn timestamp() -> String {
    time::OffsetDateTime::now_utc()
        .format(&time::format_description::well_known::Rfc3339)
        .expect("UTC clock")
}
#[cfg(test)]
mod provider_tests;
