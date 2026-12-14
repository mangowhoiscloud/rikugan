<div align="center">
  <img src="assets/rikugan_hero.jpg" alt="Rikugan — Screen-Share-Invisible macOS Real-Time Interview & Meeting HUD" width="100%" />
  <br /><br />
  <img src="assets/rikugan_icon.jpg" alt="Rikugan Icon" width="84" />
  <h1>Rikugan (六眼)</h1>
  <p><strong>Zero-Python native Rust + Swift macOS real-time English meeting &amp; interview HUD powered by Gemini Native Audio, a 4-Layer Self-Organizing Context Harness, and 5-way parallel spoken response synthesis.</strong></p>
  <p>
    <strong>English</strong> | <a href="README.ko.md">한국어</a>
  </p>
  <p>
    <img src="https://img.shields.io/badge/macOS-14.2%2B%20Apple%20Silicon-000000?style=flat-square&logo=apple" alt="macOS 14.2+" />
    <img src="https://img.shields.io/badge/Rust-2024%20%C2%B7%20unsafe__code%20forbid-DEA584?style=flat-square&logo=rust&logoColor=black" alt="Rust 2024" />
    <img src="https://img.shields.io/badge/Swift-CoreAudio%20Tap%20%2B%20NSPanel-F05138?style=flat-square&logo=swift&logoColor=white" alt="Swift" />
    <img src="https://img.shields.io/badge/Binary-5.8%20MB%20Zero--Python-0EA5E9?style=flat-square" alt="5.8 MB Binary" />
    <img src="https://img.shields.io/badge/Nextest-58%20Passed-22C55E?style=flat-square" alt="58 Passed" />
    <img src="https://img.shields.io/badge/Cargo%20Audit-0%20Advisories-22C55E?style=flat-square" alt="0 Advisories" />
  </p>
</div>

---

## Executive Summary

**Rikugan captures live Zoom or system audio directly via macOS CoreAudio Process Tap, runs all DSP, VAD, BM25 context retrieval, and 5-way parallel Gemini Native Audio orchestration inside a single 5.8 MB Rust binary (`unsafe_code = "forbid"`, zero Python/OpenSSL runtime dependencies), and renders a screen-share-invisible native Swift HUD (`NSWindow.sharingType = .none`) with `QUICK · YES · NO · ASK · NEXT Q→A` cards.**

### Why Rikugan Exists (Engineering First Principles)

Live global interviews and customer engineering calls break for three concrete reasons: **latency** (slow transcription breaks conversational flow), **context drift** (generic LLMs hallucinate metrics or mix unrelated projects on follow-ups), and **visual churn** (cards mutating while your eyes are reading).

Rikugan treats live meeting assistance as a **bounded-error real-time systems problem**, separating deterministic Rust/Swift guardrails from fast Gemini model synthesis:

1. **Pure Native Rust + Swift Runtime (Zero Python, 7.9 MB Total App Bundle)**: Ships as four signed Mach-O `arm64` executables inside `/Applications/Rikugan.app` (`rikugan-core` 5.8 MB + `RikuganHUD` 1.2 MB + `Rikugan` 698 KB + `RikuganAudio` 181 KB). Zero `.venv`, zero `uv`, zero OpenSSL system linkage (`rustls`).
2. **Gemini Native Audio ASR (`gemini-3.6-flash`)**: Encodes 16kHz mono PCM16 WAV in **8.6 µs** and streams inline audio directly to `gemini-3.6-flash` (`thinkingBudget: 0`) with project vocabulary hints—higher proper-noun accuracy than local MLX/Whisper with zero local VRAM usage.
3. **Self-Organizing 4-Layer Context Harness (`L0–L3`)**: Drop any personal `.md`, `.txt`, or `.pdf` files into `--context <dir>`. Rikugan deterministically classifies them into `L0_profile`, `L1_projects`, `L2_company`, and `L3_memory`, dynamically builds **Active Topic Lock** + **Entity Boundary Guards** (zero hardcoded personal data), watches disk changes via `notify` for instant hot-reload, and accumulates cross-session memory in `.rikugan-memory/`.
4. **5-Way Parallel `tokio::join!` Synthesis + Zero-Churn Immutability**: Fires `QUICK || YES || NO || ASK || NEXT Q→A` concurrently over one HTTP/2 connection pool while optional Tier-2 `gemini-4-neon` refinement runs behind `AbortHandle` cancellation guards so active cards never mutate mid-read.
5. **Hardware-Verified Screen-Share Stealth**: Native Swift `NSPanel` sets `sharingType = .none` and ships with a standalone `CaptureCheck` ScreenCaptureKit verifier proving zero leakage into Zoom, Google Meet, or Slack screen shares.

---

## Live HUD & Real Zoom Demo

### Native macOS HUD (`STAGE · YES / NO / ASK · NEXT Q→A`)

<p align="center">
  <img src="assets/rikugan_hud_preview.png" alt="Rikugan Native HUD Preview showing System Design stage, 4-Layer Context Badges, YES/NO/ASK branches, and NEXT Q->A prediction" width="92%" />
</p>

### Live Zoom Session Demo (`Elena Chen · Horizon AI`)

Click the preview below to watch the real 2-minute live Zoom capture & HUD session ([`assets/rikugan_demo.mp4`](assets/rikugan_demo.mp4), 720p H.264, 3.0 MB):

<p align="center">
  <a href="https://github.com/mangowhoiscloud/rikugan/raw/main/assets/rikugan_demo.mp4">
    <img src="assets/rikugan_demo_poster.jpg" alt="Watch Rikugan Live Zoom Demo Video" width="92%" />
  </a>
</p>

> **Demo Note**: The video above was recorded with opt-in `--allow-capture` exclusively for documentation. In normal `rikugan run` mode, `NSWindow.sharingType = .none` hides the HUD from Zoom and OS screen capture by default.

---

## Measured Local Performance (Apple Silicon · Release Profile)

Measured directly via `rikugan bench-local` (`cargo build --release`, `lto = "thin"`, `codegen-units = 1`, `strip = true`):

| Hot-Path Operation | Measured Latency | Sample Size | Rust Implementation |
| :--- | :---: | :---: | :--- |
| **VAD Frame Scoring (20ms / 320 `f32` samples)** | **0.051 µs/op** | `n = 100,000` | Zero-allocation slice RMS/dBFS + adaptive noise floor |
| **Streaming Partial JSON Card Parser** | **0.494 µs/op** | `n = 10,000` | Incremental state parser + em-dash & script sanitizer |
| **BM25 Context Harvest (`sample_resume.md`, top 3)** | **0.739 µs/op** | `n = 10,000` | In-memory inverted TF/IDF + metric booster |
| **1-Second 16kHz PCM16 RIFF WAV Encoding** | **8.639 µs/op** | `n = 1,000` | Single pre-sized `Vec<u8>` buffer (44-byte header + PCM16) |
| **Compiled `rikugan-core` Release Binary** | **5.8 MB** | Mach-O `arm64` | Static `rustls`, zero Python, `unsafe_code = "forbid"` |

---

## System Architecture

```mermaid
flowchart LR
    A["Zoom / System Audio\n(Swift CoreAudio Process Tap)\n+ Local Mic (Hardware AEC)"] --> B["Rust Adaptive VAD\n0.051 µs/frame\nSemantic EOT + Barge-In"]
    B --> C["Gemini Native Audio ASR\n(gemini-3.6-flash + Vocab Hints)\nHTTP/2 rustls"]
    C --> D["4-Layer Context Harness\nL0 Profile · L1 Projects\nL2 Company · L3 Memory\n(0.74 µs BM25 + notify watch)"]
    C --> E["Streaming Translator\n(EN ↔ KO · gemini-3.6-flash SSE)"]
    D --> F["Deterministic Host Guardrails\nStage Router · Active Topic Lock\nEntity Boundary · Repeat Recovery"]
    F --> G["5x-Parallel tokio::join! Engine\nQUICK || YES || NO || ASK || NEXT Q→A\n(3.6-flash + optional 4-neon refine)"]
    E --> H["Native Swift RikuganHUD\nsharingType = .none\nZero-Churn PIN/AUTO + Ear-TTS"]
    G --> H
    H --> I[".rikugan-memory/\nManifest + L3 Q&A Log"]
```

### Workspace Layout

```text
rikugan/
├── Cargo.toml                         # Rust 2024 workspace (unsafe_code = "forbid", LTO release)
├── deny.toml                          # cargo-deny advisories, licenses, bans, sources
├── .github/workflows/ci.yml           # Rust-native CI (fmt, clippy, nextest, deny, audit, macOS bundle)
├── prompts/                           # Diffable templates embedded via include_str! (+ disk override)
├── crates/
│   ├── rikugan-core/                  # Library crate (13 modules, 55 unit/parity/wiremock tests, benches)
│   └── rikugan-cli/                   # `rikugan` CLI binary (clap derive, 3 parser tests)
└── native/                            # Swift CoreAudio Process Tap, NSPanel HUD, CaptureCheck, Rikugan.app
```

---

## 4-Layer Self-Organizing Context Harness (`L0–L3`)

Rikugan contains **zero hardcoded resumes, company names, or personal projects**. Point `--context` at any folder containing your Markdown, TXT, or PDF files:

| Layer | Auto-Classification Rule | Runtime Role |
| :--- | :--- | :--- |
| **`L0_profile`** | Filenames/headers matching resume, CV, profile, executive summary | Always pinned at top of `[PINNED FACT SHEET]`; source for intro arc & core metrics |
| **`L1_projects`** | Architecture docs, project write-ups, technical reports | Auto-parsed into `ProjectEntity` cards (aliases, BM25 search hints, entity boundary guards, and Gemini ASR vocabulary hints) |
| **`L2_company`** | Role JDs, company values, engineering blogs, interviewer notes, playbooks | Calibrates audience depth, B→C→D→R Contribution Bridge, and reverse Q&A |
| **`L3_memory`** | Session debriefs + runtime `.rikugan-memory/accumulated_memory.jsonl` | Persists answered turns, active stages, and predicted follow-ups across sessions |

Inspect and pre-build the manifest for any local folder before a meeting:

```bash
rikugan context classify --context ./my-interview-context
```

Live edits or newly dropped files trigger instant hot-reload via OS filesystem events (`notify`)—no restart needed.

---

## Quickstart

### 1. Prerequisites
- **macOS 14.2+** (Apple Silicon; CoreAudio Process Tap requires macOS 14.2+)
- **Rust stable toolchain** (`cargo`, `rustc`) & **Xcode Command Line Tools** (`swiftc`)
- **Google Gemini credentials** (API key in macOS Keychain / `GEMINI_API_KEY` for 100% standalone zero-Python operation, or optional Google OAuth ADC via `gcloud`)
- **Optional PDF support**: `brew install poppler` (`pdftotext`) for `.pdf` résumé indexing (`.md` and `.txt` require zero external tools)

### 2. Build Native Rust + Swift Binaries & Standalone `.app`

```bash
git clone https://github.com/mangowhoiscloud/rikugan.git
cd rikugan

# Build Rust release binary (target/release/rikugan) + Swift Audio/HUD/CaptureCheck
bash native/build.sh

# Build & install self-contained zero-Python /Applications/Rikugan.app
bash native/build-app.sh
```

Verify environment health, local micro-benchmarks, and ScreenCaptureKit stealth:

```bash
./target/release/rikugan doctor
./target/release/rikugan bench-local
./target/release/rikugan check-capture
```

### 3. Configure Authentication (Zero Hardcoded Secrets)

```bash
# Option A: Official Google OAuth (ADC with Gemini scopes)
./target/release/rikugan auth login google --oauth

# Option B: Store Gemini API key securely in macOS Keychain
./target/release/rikugan auth login google --keychain

# Option C: Local .env / environment variable (gitignored)
export GEMINI_API_KEY="your-key-here"

# Inspect active auth status (secrets always redacted)
./target/release/rikugan auth status
```

---

## Usage

### 1. Classify Your Context Folder

```bash
./target/release/rikugan context classify --context ./my-context
```

### 2. Run a 4-Round Practice Rehearsal (CLI + Native HUD)

```bash
./target/release/rikugan practice \
  --round system-design \
  --context ./my-context \
  --hud \
  --linger 15
```

Available presets: `intro`, `system-design`, `plan-build`, `conversational`, `all`, or custom questions via `--question "..."`.

### 3. Start a Live Zoom / Meeting Session

```bash
./target/release/rikugan run \
  --source both \
  --backend tap \
  --app us.zoom.xos \
  --context ./my-context \
  --speaker "Elena Chen · Horizon AI" \
  --save-dir ./local/live-sessions \
  --hud
```

- Use `--app all` to tap all system speaker audio (Google Meet, browser calls, YouTube, etc.).
- Use `--asr-lang ko` for Korean-language meetings (switches live subtitles to KO→EN).
- Add `--auto-reveal` to switch answer cards automatically instead of `PIN` (manual reveal) mode.
- Add `--no-ear-tts` to disable private macOS ear-pronunciation audio.

### 4. Offline WAV Replay & Latency Benchmark

```bash
./target/release/rikugan replay sample_16k_mono.wav \
  --context ./my-context \
  --hud \
  --play-audio \
  --out ./local/replay_report.json
```

---

## Global HUD Hotkeys

| Shortcut | Action |
| :--- | :--- |
| `⌃⌥ H` | Hide / show HUD instantly |
| `⌃⌥ T` | Toggle click-through stealth mode |
| `⌃⌥ M` | Toggle compact strip vs full panel |
| `⌃⌥ ↵` | Force-generate / reveal answer card now |
| `⌃⌥ N` | Reveal next staged card immediately |
| `⌃⌥ A` | Toggle `PIN` (manual lock) vs `AUTO` card switching |
| `⌃⌥ V` | Toggle Ear-TTS audio on/off |
| `⌃⌥ 0` | Privately speak `QUICK` opener via Ear-TTS |
| `⌃⌥ 1` | Privately speak `YES` answer via Ear-TTS |
| `⌃⌥ 2` | Privately speak `NO` trade-off answer via Ear-TTS |
| `⌃⌥ 3` | Privately speak `ASK` question via Ear-TTS |
| `⌃⌥ 4` | Privately speak predicted `NEXT A` answer via Ear-TTS |
| `⌃⌥ R` | Replay current primary answer via Ear-TTS |

---

## Rust-Native Testing, Security & CI

Every PR and push to `main` runs 4 Rust-native CI jobs ([`.github/workflows/ci.yml`](.github/workflows/ci.yml)):

```bash
# 1. Formatting & strict lints (unsafe_code = "forbid", clippy -D warnings)
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings

# 2. Full test suite (58 tests: VAD, 4-Layer ContextHarness, wiremock Gemini HTTP/SSE, CLI, protocol parity)
cargo nextest run --workspace

# 3. Supply-chain license & vulnerability audit
cargo deny check
cargo audit
```

---

## License

MIT License. Built for personal productivity, interview preparation, and real-time multilingual communication accessibility. Please ensure your use complies with local recording consent laws and meeting policies.
