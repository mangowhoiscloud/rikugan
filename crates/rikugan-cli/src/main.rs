use anyhow::{Context, Result, ensure};
use clap::{Args, Parser, Subcommand};
use rikugan_core::{
    auth::*,
    benchmarks::{bench_local, bench_local_text},
    config::{FLASH, HAIKU, NEON, RikuganConfig},
    context_harvester::ContextHarvester,
    debrief::{format_debrief_markdown, run_debrief},
    pipeline::{ReplayOptions, RikuganPipeline, native_binary},
};
use serde_json::json;
use std::{
    path::{Path, PathBuf},
    time::Duration,
};
use tokio::process::Command;

#[derive(Parser)]
#[command(
    name = "rikugan",
    version,
    about = "Live meeting captions, grounded answer cards and interview practice"
)]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}
#[derive(Subcommand)]
enum Commands {
    /// Start a live meeting with system and microphone audio.
    Run(Run),
    /// Stream a mono 16 kHz PCM16 WAV through the meeting pipeline.
    Replay(Replay),
    /// Rehearse interview rounds without audio capture.
    Practice(Practice),
    /// Score a saved meeting session across the 4 passing-grade rubric axes and persist L3 coaching memory.
    Debrief(DebriefArgs),
    /// Classify local documents and inspect indexed context.
    #[command(subcommand)]
    Context(ContextCmd),
    /// Inspect credentials or manage macOS Keychain and Google ADC.
    #[command(subcommand)]
    Auth(Auth),
    /// Run the native capture visibility check.
    CheckCapture,
    /// Inspect native helpers, PDF support, credentials and local latency.
    Doctor,
    /// Measure VAD, WAV encoding, retrieval and streaming JSON in microseconds.
    BenchLocal,
}
#[derive(Subcommand)]
enum ContextCmd {
    Classify {
        #[arg(long, required = true)]
        context: Vec<PathBuf>,
        #[arg(long)]
        json: bool,
    },
}
#[derive(Subcommand)]
enum Auth {
    Status(AuthOptions),
    Login {
        #[arg(value_parser=["google","anthropic"])]
        provider: String,
        #[arg(long)]
        oauth: bool,
        #[arg(long)]
        keychain: bool,
    },
    Logout {
        #[arg(value_parser=["google","anthropic"])]
        provider: String,
    },
}
#[derive(Args)]
struct AuthOptions {
    #[arg(long)]
    keyring: Option<PathBuf>,
    #[arg(long,value_parser=["auto","oauth","adc","vertex","keychain"])]
    google_auth: Option<String>,
}
fn seconds(s: &str) -> Result<f64, String> {
    s.parse::<f64>()
        .ok()
        .filter(|n| n.is_finite() && (0.0..=86400000.).contains(n))
        .ok_or_else(|| "expected a non-negative finite duration".into())
}
fn positive_speed(s: &str) -> Result<f64, String> {
    s.parse::<f64>()
        .ok()
        .filter(|n| n.is_finite() && *n > 0.0 && *n <= 10.0)
        .ok_or_else(|| "expected a finite speed in (0, 10]".into())
}
#[derive(Args)]
struct Common {
    #[command(flatten)]
    auth: AuthOptions,
    #[arg(long, help = "Resume/context file or directory (repeatable)")]
    context: Vec<PathBuf>,
    #[arg(long,value_parser=["gemini-live", "gemini-audio", "openai-live"],help="ASR backend (default: gemini-live persistent WebSocket with unary failover)")]
    asr: Option<String>,
    #[arg(
        long,
        help = "Unary fallback Gemini native audio ASR model (default: gemini-3.6-flash)"
    )]
    asr_model: Option<String>,
    #[arg(
        long,
        help = "Live WebSocket streaming transcription model (default: gemini-3.5-transcribe-live)"
    )]
    live_transcribe_model: Option<String>,
    #[arg(long,value_parser=["en", "ko", "auto"],help="Spoken input language for ASR (default: en; use ko for Korean meetings)")]
    asr_lang: Option<String>,
    #[arg(long,value_parser=["gemini", "anthropic"],help="Answer provider (default: gemini)")]
    answer_provider: Option<String>,
    #[arg(long, help = "Tier-1 instant opener model (default: gemini-3.6-flash)")]
    fast_model: Option<String>,
    #[arg(long, help = "Tier-2 deep refinement model (default: gemini-4-neon)")]
    answer_model: Option<String>,
    #[arg(
        long,
        help = "Use fast single-stage answers only (skip Tier-2 Neon refinement)"
    )]
    no_refine: bool,
    #[arg(long,value_parser=["gemini", "anthropic"],help="EN->KO translation provider (default: gemini)")]
    translate_provider: Option<String>,
    #[arg(long, help = "Model for EN->KO captions (default: gemini-3.6-flash)")]
    translate_model: Option<String>,
    #[arg(long, help = "Disable speculative pre-drafting")]
    no_speculative: bool,
    #[arg(long, help = "Show screen-share-invisible native NSPanel HUD")]
    hud: bool,
}
#[derive(Args)]
struct Run {
    #[command(flatten)]
    common: Common,
    #[arg(long,default_value="both",value_parser=["both", "system", "mic"])]
    source: String,
    #[arg(long,default_value="tap",value_parser=["tap", "sck"],help="System audio capture backend: Core Audio Process Tap (default) or ScreenCaptureKit")]
    backend: String,
    #[arg(
        long,
        default_value = "us.zoom.xos",
        help = "Target app bundle ID (default: us.zoom.xos, or 'all' for all system speaker audio)"
    )]
    app: String,
    #[arg(long, help = "Override speaker display label on the HUD")]
    speaker: Option<String>,
    #[arg(
        long,
        help = "Automatically switch cards on every turn (default: real-meeting PIN/Pull mode)"
    )]
    auto_reveal: bool,
    #[arg(
        long,
        help = "Always generate YES/NO/ASK cards even on non-question statements (useful for live testing)"
    )]
    always_answer: bool,
    #[arg(long, help = "Disable private ear pronunciation TTS on startup")]
    no_ear_tts: bool,
    #[arg(
        long,
        default_value = "Daniel",
        help = "macOS voice for private ear pronunciation (default: Daniel)"
    )]
    ear_voice: String,
    #[arg(
        long,
        help = "Directory to auto-save real-meeting transcript & report on quit"
    )]
    save_dir: Option<PathBuf>,
    #[arg(
        long,
        help = "Allow screen recorders (e.g. OBS) to see the HUD during demo recordings"
    )]
    allow_capture: bool,
    #[arg(
        long,
        help = "Opt-in 0.5fps change-diff screen/whiteboard vision grounding (sends JPEG keyframes to AnswerEngine)"
    )]
    vision: bool,
    #[arg(
        long,
        help = "Opt-in simultaneous ear translation via gemini-4-live-translate WebSocket"
    )]
    ear_translate: bool,
    #[arg(
        long,
        default_value = "ko",
        help = "Target language code for --ear-translate (default: ko)"
    )]
    ear_translate_target: String,
}
#[derive(Args)]
struct DebriefArgs {
    #[arg(
        help = "Saved session directory (containing records.json / meeting_report.md) or JSON/JSONL file"
    )]
    session: PathBuf,
    #[arg(
        long,
        help = "Resume/context directory (writes coaching rules to .rikugan-memory/debrief_coaching.md)"
    )]
    context: Vec<PathBuf>,
    #[arg(
        long,
        help = "Include AI-generated rehearsal cards when no candidate speech is present"
    )]
    include_generated: bool,
    #[arg(long, help = "Emit machine-readable JSON instead of Markdown")]
    json: bool,
}
#[derive(Args)]
struct Replay {
    #[command(flatten)]
    common: Common,
    #[arg(help = "Path to 16kHz mono PCM16 WAV file")]
    wav: PathBuf,
    #[arg(long,value_parser=seconds,help="Limit replay duration in seconds")]
    max_seconds: Option<f64>,
    #[arg(
        long,
        value_parser = positive_speed,
        default_value = "1.0",
        help = "Replay pacing speed (1.0 = realtime)"
    )]
    speed: f64,
    #[arg(long, help = "Feed frames without real-time sleep (offline benchmark)")]
    fast: bool,
    #[arg(
        long,
        help = "Play the WAV live via macOS afplay synchronized with the HUD"
    )]
    play_audio: bool,
    #[arg(long, help = "Override speaker display label on the HUD")]
    speaker: Option<String>,
    #[arg(long,value_parser=seconds,default_value="0.0",help="Seconds to keep the HUD visible after replay finishes")]
    linger: f64,
    #[arg(long, help = "Save structured latency & transcript report JSON")]
    out: Option<PathBuf>,
}
#[derive(Args)]
struct Practice {
    #[command(flatten)]
    common: Common,
    #[arg(long,default_value="all",value_parser=["intro", "system-design", "plan-build", "conversational", "all"],help="Interview round preset to rehearse (default: all)")]
    round: String,
    #[arg(
        long,
        default_value = "Interviewer",
        help = "Speaker label shown on HUD and prompts"
    )]
    speaker: String,
    #[arg(long, help = "Custom rehearsal question(s) (repeatable)")]
    question: Vec<String>,
    #[arg(long,value_parser=seconds,default_value="0.0",help="Seconds to keep HUD open after rehearsal finishes")]
    linger: f64,
    #[arg(
        long,
        help = "Allow screen recorders (e.g. OBS) to see the HUD during practice demos"
    )]
    allow_capture: bool,
}
const ROUNDS: &[(&str, &str, &str)] = &[
    (
        "intro",
        "Technical Recruiter",
        "Could you walk me through your background and what you've been working on recently?",
    ),
    (
        "intro",
        "Technical Recruiter",
        "Pick one complex project where you worked directly with a client or stakeholder and walk me through it end to end.",
    ),
    (
        "intro",
        "Technical Recruiter",
        "What got you excited about joining our founding engineering team?",
    ),
    (
        "system-design",
        "Engineering Lead",
        "Design a customer-support AI agent for an enterprise handling account authentication and refunds. What breaks first and how do you keep error rates bounded?",
    ),
    (
        "system-design",
        "Engineering Lead",
        "What if the downstream payment API times out mid-refund and the agent retries?",
    ),
    (
        "plan-build",
        "Staff Agent Engineer",
        "Before coding our 2-hour prototype, how would you scope the tool schemas, deterministic guardrails, and mock-API tests?",
    ),
    (
        "plan-build",
        "Staff Agent Engineer",
        "In review: what did you cut for time and what is PR number one before production launch?",
    ),
    (
        "conversational",
        "Hiring Manager",
        "This role is 30 to 40 percent direct customer facing with strategists and CX leaders. Why does that work style fit you?",
    ),
    (
        "conversational",
        "Hiring Manager",
        "Tell me about a time a change you shipped broke or drifted, and how you handled it.",
    ),
];
impl Common {
    async fn config(self) -> RikuganConfig {
        let mut c = RikuganConfig::load(
            None,
            self.auth.keyring.as_deref(),
            self.auth.google_auth.as_deref(),
        )
        .await;
        c.context_paths = self.context;
        c.show_hud = self.hud;
        c.enable_refine = !self.no_refine;
        c.enable_speculative = !self.no_speculative;
        if let Some(v) = self.asr {
            c.asr_backend = v
        }
        if let Some(v) = self.asr_model {
            c.asr_model = v
        }
        if let Some(v) = self.live_transcribe_model {
            c.live_transcribe_model = v
        }
        if let Some(v) = self.asr_lang {
            c.asr_language = v
        }
        if let Some(v) = self.fast_model {
            c.fast_answer_model = v
        }
        if let Some(v) = self.answer_provider
            && v != c.answer_provider
        {
            c.answer_model = if v == "anthropic" { HAIKU } else { NEON }.into();
            c.answer_provider = v;
        }
        if let Some(v) = self.answer_model {
            c.answer_model = v
        }
        if let Some(v) = self.translate_provider
            && v != c.translate_provider
        {
            c.translate_model = if v == "anthropic" { HAIKU } else { FLASH }.into();
            c.translate_provider = v;
        }
        if let Some(v) = self.translate_model {
            c.translate_model = v
        }
        c
    }
}
fn pipeline(c: RikuganConfig) -> Result<RikuganPipeline> {
    let index = ContextHarvester::from_paths(&c.context_paths);
    RikuganPipeline::new(c, index)
}
fn classify(paths: Vec<PathBuf>, as_json: bool) -> Result<()> {
    let ctx = ContextHarvester::from_paths(&paths);
    let h = &ctx.harness;
    let path = h
        .memory_dir
        .as_ref()
        .map(|p| p.join("harness_manifest.json"))
        .filter(|p| p.is_file());
    let hints = h.vocabulary_hints();
    if as_json {
        let projects=h.projects.iter().map(|p|json!({"name":p.name,"aliases":p.aliases,"source":p.source,"metrics":p.metrics})).collect::<Vec<_>>();
        println!(
            "{}",
            serde_json::to_string_pretty(
                &json!({"layers":h.layer_summaries,"indexed_projects":projects,"vocabulary_hints":hints,"manifest_path":path})
            )?
        );
    } else {
        println!(
            "{}\n- asr_vocabulary_hints ({}): {}",
            h.format_harness_header(),
            hints.len(),
            hints[..hints.len().min(15)].join(", ")
        );
        if let Some(p) = path {
            println!("- manifest_saved: {}", p.display())
        }
    }
    Ok(())
}
fn status(c: &RikuganConfig) -> Result<()> {
    println!(
        "{}",
        serde_json::to_string_pretty(&json!({
            "google": c.google_auth.redacted_summary(),
            "anthropic": c.anthropic_auth.redacted_summary(),
            "openai": c.openai_auth.redacted_summary()
        }))?
    );
    Ok(())
}
async fn auth(command: Auth) -> Result<()> {
    match command {
        Auth::Status(args) => status(
            &RikuganConfig::load(None, args.keyring.as_deref(), args.google_auth.as_deref()).await,
        )?,
        Auth::Login {
            provider,
            oauth,
            keychain,
        } => {
            if provider == "google" && (oauth || !keychain) {
                let exit = Command::new("gcloud")
                    .args([
                        "auth",
                        "application-default",
                        "login",
                        &format!("--scopes={GEMINI_OAUTH_SCOPES}"),
                    ])
                    .status()
                    .await
                    .context("Install gcloud or pass --keychain")?;
                ensure!(exit.success(), "Google login failed");
            } else {
                eprintln!("Enter the {provider} API key at the Keychain prompt.");
                save_keychain_secret(&provider).await?;
                println!("Saved {provider} key to macOS Keychain.");
            }
        }
        Auth::Logout { provider } => {
            if delete_keychain_secret(&provider).await? {
                println!("Removed {provider} key from macOS Keychain.")
            } else {
                println!("No Keychain entry for {provider}.")
            }
        }
    }
    Ok(())
}
const EMBEDDED_BENCH_FIXTURE: &str = include_str!("../../../tests/fixtures/sample_resume.md");

fn bench() -> Result<bool> {
    let path = Path::new("tests/fixtures/sample_resume.md");
    if path.is_file() {
        return bench_local(path);
    }
    if let Ok(exe) = std::env::current_exe()
        && let Some(root) = exe.ancestors().nth(3)
    {
        let candidate = root.join(path);
        if candidate.is_file() {
            return bench_local(&candidate);
        }
    }
    bench_local_text(EMBEDDED_BENCH_FIXTURE)
}
async fn doctor() -> Result<()> {
    println!("Platform {}", std::env::consts::OS);
    for name in ["RikuganAudio", "RikuganHUD", "CaptureCheck"] {
        let bin = native_binary(name);
        println!(
            "{name}  {}",
            if bin.is_file() { "present" } else { "missing" }
        );
    }
    let pdf = Command::new("pdftotext")
        .arg("-v")
        .output()
        .await
        .is_ok_and(|r| r.status.success());
    println!("pdftotext  {}", if pdf { "available" } else { "missing" });
    status(&RikuganConfig::load(None, None, None).await)?;
    match bench() {
        Ok(true) => println!("Local latency OK"),
        Ok(false) => println!("Local latency above budget"),
        Err(e) => println!("Local latency unavailable ({e})"),
    }
    Ok(())
}
#[tokio::main]
async fn main() -> Result<()> {
    match Cli::parse().command {
        Commands::BenchLocal => {
            ensure!(bench()?, "Local latency above budget");
        }
        Commands::Doctor => doctor().await?,
        Commands::Auth(cmd) => auth(cmd).await?,
        Commands::Context(ContextCmd::Classify { context, json }) => classify(context, json)?,
        Commands::CheckCapture => {
            let hud = native_binary("RikuganHUD");
            let check = native_binary("CaptureCheck");
            if !hud.is_file() || !check.is_file() {
                eprintln!("Native binaries not built. Run ./native/build.sh first.");
                std::process::exit(2)
            }
            let exit = Command::new(check).arg(hud).status().await?;
            std::process::exit(exit.code().unwrap_or(1))
        }
        Commands::Run(args) => {
            let mut cfg = args.common.config().await;
            cfg.audio_source = args.source;
            cfg.audio_backend = args.backend;
            cfg.zoom_app_bundle = args.app;
            cfg.pull_mode = !args.auto_reveal;
            cfg.always_answer = args.always_answer;
            cfg.ear_tts_enabled = !args.no_ear_tts;
            cfg.ear_tts_voice = args.ear_voice;
            cfg.save_dir = args.save_dir;
            cfg.allow_capture = args.allow_capture;
            cfg.vision_enabled = args.vision;
            cfg.ear_translate_enabled = args.ear_translate;
            cfg.ear_translate_target = args.ear_translate_target;
            pipeline(cfg)?.run_live(args.speaker.as_deref()).await?;
        }
        Commands::Debrief(args) => {
            let (report, rubric_path, memory_path) =
                run_debrief(&args.session, &args.context, args.include_generated)?;
            if args.json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&json!({
                        "report": report,
                        "rubric_path": rubric_path,
                        "memory_path": memory_path,
                    }))?
                );
            } else {
                print!("{}", format_debrief_markdown(&report));
                if let Some(p) = rubric_path {
                    println!("Saved rubric: {}", p.display());
                }
                if let Some(p) = memory_path {
                    println!("Saved L3_memory coaching: {}", p.display());
                }
            }
        }
        Commands::Replay(args) => {
            let mut pipe = pipeline(args.common.config().await)?;
            let opts = ReplayOptions {
                wav: args.wav,
                fast: args.fast,
                speed: args.speed,
                max_seconds: args.max_seconds,
                play_audio: args.play_audio,
                linger: Duration::from_secs_f64(args.linger),
            };
            pipe.replay_wav(opts, args.speaker.as_deref()).await?;
            if let Some(path) = args.out {
                if let Some(dir) = path.parent() {
                    std::fs::create_dir_all(dir)?
                }
                std::fs::write(&path, serde_json::to_vec_pretty(&pipe.records)?)?;
                println!(
                    "Saved {} turn records to {}",
                    pipe.records.len(),
                    path.display()
                );
            }
        }
        Commands::Practice(args) => {
            let prompts: Vec<_> = if args.question.is_empty() {
                ROUNDS
                    .iter()
                    .filter(|(r, _, _)| args.round == "all" || *r == args.round)
                    .map(|(_, s, q)| (s.to_string(), q.to_string()))
                    .collect()
            } else {
                args.question
                    .into_iter()
                    .map(|q| (args.speaker.clone(), q))
                    .collect()
            };
            let mut cfg = args.common.config().await;
            cfg.allow_capture = args.allow_capture;
            pipeline(cfg)?
                .practice(&prompts, Duration::from_secs_f64(args.linger))
                .await?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn practice_parser() {
        let Commands::Practice(p) = Cli::try_parse_from([
            "rikugan",
            "practice",
            "--round",
            "system-design",
            "--context",
            "tests/fixtures",
            "--hud",
        ])
        .unwrap()
        .command
        else {
            panic!()
        };
        assert!(p.common.hud);
        assert_eq!(p.round, "system-design");
        assert_eq!(ROUNDS.len(), 9);
        for name in ["intro", "system-design", "plan-build", "conversational"] {
            assert!(ROUNDS.iter().any(|(r, _, _)| *r == name))
        }
    }
    #[test]
    fn context_parser() {
        assert!(matches!(
            Cli::try_parse_from([
                "rikugan",
                "context",
                "classify",
                "--context",
                "tests/fixtures",
                "--json"
            ])
            .unwrap()
            .command,
            Commands::Context(ContextCmd::Classify { json: true, .. })
        ))
    }
    #[test]
    fn parse_run_and_replay() {
        for args in [
            &[
                "run",
                "--auto-reveal",
                "--no-refine",
                "--no-ear-tts",
                "--vision",
                "--ear-translate",
                "--asr",
                "gemini-live",
            ][..],
            &[
                "replay",
                "clip.wav",
                "--fast",
                "--speed",
                "1.5",
                "--asr",
                "gemini-audio",
            ],
            &[
                "debrief",
                "session_dir",
                "--context",
                "tests/fixtures",
                "--json",
            ],
        ] {
            assert!(
                Cli::try_parse_from(std::iter::once("rikugan").chain(args.iter().copied())).is_ok()
            );
        }
        assert!(Cli::try_parse_from(["rikugan", "run", "--source", "invalid"]).is_err());
    }
}
