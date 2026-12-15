<div align="center">
  <img src="assets/rikugan_hero.jpg" alt="Rikugan — Screen-Share-Invisible macOS Real-Time Interview & Meeting HUD" width="100%" />
  <br /><br />
  <img src="assets/rikugan_icon.jpg" alt="Rikugan Icon" width="84" />
  <h1>Rikugan (六眼)</h1>
  <p><strong>Zero-Python native Rust + Swift macOS real-time English meeting &amp; interview HUD powered by persistent Gemini Live WebSocket STT, a 4-Layer Self-Organizing Context Harness, 5-way parallel spoken response synthesis, opt-in window-scoped Vision, and automated 4-axis debrief coaching.</strong></p>
  <p>
    <strong>English</strong> | <a href="README.ko.md">한국어</a>
  </p>
  <p>
    <img src="https://img.shields.io/badge/Release-v0.4.0-6366F1?style=flat-square" alt="v0.4.0" />
    <img src="https://img.shields.io/badge/macOS-14.2%2B%20Apple%20Silicon-000000?style=flat-square&logo=apple" alt="macOS 14.2+" />
    <img src="https://img.shields.io/badge/Rust-2024%20%C2%B7%20unsafe__code%20forbid-DEA584?style=flat-square&logo=rust&logoColor=black" alt="Rust 2024" />
    <img src="https://img.shields.io/badge/Swift-CoreAudio%20Tap%20%2B%20NSPanel-F05138?style=flat-square&logo=swift&logoColor=white" alt="Swift" />
    <img src="https://img.shields.io/badge/Live%20WS%20ASR-282ms%20Gemini%20Live-0EA5E9?style=flat-square" alt="282ms Live WS ASR" />
    <img src="https://img.shields.io/badge/Nextest-69%20Passed-22C55E?style=flat-square" alt="69 Passed" />
    <img src="https://img.shields.io/badge/Cargo%20Audit-0%20Advisories-22C55E?style=flat-square" alt="0 Advisories" />
  </p>
</div>

---

## Executive Summary

**Rikugan captures live Zoom or system audio directly via macOS CoreAudio Process Tap, streams VAD-bounded audio over a persistent `gemini-3.5-transcribe-live` WebSocket (`281.7 ms` measured ASR), runs all DSP, BM25 context retrieval, and 5-way parallel synthesis inside a single 6.5 MB Rust binary (`unsafe_code = "forbid"`, zero Python/OpenSSL runtime dependencies), and renders a screen-share-invisible native Swift HUD (`NSWindow.sharingType = .none`) with `QUICK · YES · NO · ASK · NEXT Q→A` cards.**

### Why Rikugan Exists (Engineering First Principles)

Live global interviews and customer engineering calls break for three concrete reasons: **latency** (slow transcription breaks conversational flow), **context drift** (generic LLMs hallucinate metrics or mix unrelated projects on follow-ups), and **visual churn** (cards mutating while your eyes are reading).

Rikugan treats live meeting assistance as a **bounded-error real-time systems problem**, separating deterministic Rust/Swift guardrails from fast Gemini model synthesis:

1. **Pure Native Rust + Swift Runtime (Zero Python, 12 MB App Bundle)**: Ships as five signed Mach-O `arm64` executables inside `/Applications/Rikugan.app` (`rikugan-core` 6.5 MB + `RikuganHUD` 1.3 MB + `Rikugan` 660 KB + `RikuganAudio` 215 KB + `CaptureCheck` 132 KB). Zero `.venv`, zero `uv`, zero OpenSSL system linkage (`rustls`).
2. **Persistent Live WebSocket STT (`gemini-3.5-transcribe-live`, 281.7 ms measured)**: Streams VAD-scoped 16kHz PCM16 frames (including 10-frame preroll) over `BidiGenerateContent` WebSocket (`tokio-tungstenite` + `rustls`, `verbatim` mode with per-turn ownership), surfaces live interim English, closes proactively on 20s idle (avoiding 120s `WS 1008` drops), and automatically falls back to unary `gemini-3.6-flash` on socket disruption. Explicit `--asr openai-live` (`gpt-live-transcribe`, 24kHz resampled with strict `item_id` correlation) is also supported.
3. **Instant `NEXT Q → A` Cache Hit + MOSS-Live 1.1 Turn Discipline + Teleprompter HUD**: Promotes pre-armed `NEXT A` right after ASR (`< 1 ms` cache lookup, staged immediately in PIN mode, pivot-guarded) when the interviewer asks the predicted follow-up, suppresses premature cards on mid-thought pauses (`uh...`, `let me think...`) and panel cross-talk, highlights quantitative metric anchors in the HUD, and flashes an amber **35s candidate ramble guard** banner (auto-cleared on `mic_rebound`/reconnect).
4. **Opt-In Fail-Closed Vision (`--vision`), Ear-Translate (`--ear-translate`) & Automated `rikugan debrief`**: Captures 0.5fps change-diff ScreenCaptureKit JPEGs (`<= 1024px`, fail-closed to the `--app` window when specified) for whiteboard/CoderPad grounding, supports simultaneous Korean ear-translation via `gemini-4-live-translate` with instant barge-in `afplay` cancellation, and grades recorded candidate speech across a 4-axis rubric verified strictly against `L0_profile`/`L1_projects` evidence (`rikugan debrief`), auto-loading coaching directives into `L3_memory` on the next session.
5. **Self-Organizing 4-Layer Context Harness (`L0–L3`) & Hardware-Verified Stealth**: Dynamically builds **Active Topic Lock** + **Entity Boundary Guards** from any local `.md`/`.txt`/`.pdf` folder with `notify` hot-reload, while `NSWindow.sharingType = .none` + `CaptureCheck` verify zero leakage into Zoom/Meet screen shares.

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
| **VAD Frame Scoring (20ms / 320 `f32` samples)** | **0.053 µs/op** | `n = 100,000` | Zero-allocation slice RMS/dBFS + adaptive noise floor |
| **Streaming Partial JSON Card Parser** | **0.437 µs/op** | `n = 10,000` | Incremental state parser + em-dash & script sanitizer |
| **BM25 Context Harvest (`sample_resume.md`, top 3)** | **0.708 µs/op** | `n = 10,000` | In-memory inverted TF/IDF + metric booster |
| **1-Second 16kHz PCM16 RIFF WAV Encoding** | **7.929 µs/op** | `n = 1,000` | Single pre-sized `Vec<u8>` buffer (44-byte header + PCM16) |
| **Live WebSocket STT (`gemini-3.5-transcribe-live`, `verbatim`)** | **281.7 ms** | Live E2E | Persistent `BidiGenerateContent` WS + VAD `audioStreamEnd` |
| **EOT → First Spoken Answer (`5x-parallel`)** | **890–994 ms** (`< 1 ms` lookup on `NEXT-HIT`) | Live E2E | Concurrent `QUICK \|\| YES \|\| NO \|\| ASK \|\| NEXT Q→A` |
| **Compiled `rikugan-core` Release Binary** | **6.5 MB** (`12 MB` full `.app`) | Mach-O `arm64` | Static `rustls` + `tokio-tungstenite`, zero Python, `unsafe_code = "forbid"` |

---

## System Architecture

```mermaid
flowchart LR
    A["Zoom / System Audio\n(Swift CoreAudio Process Tap)\n+ Local Mic + Opt-In --vision JPEG (Tag 7)"] --> B["Rust Adaptive VAD\n0.053 µs/frame · 10-Frame Preroll\nSemantic EOT + Barge-In + 35s Ramble Guard"]
    B --> C["Persistent Live WebSocket STT\n(gemini-3.5-transcribe-live · verbatim · 282 ms)\nUnary 3.6-flash Failover · Opt-In openai-live"]
    B -.->|--ear-translate| T["Gemini 4 Live Translate WS\n(24kHz PCM + Barge-In Cancel)"]
    C --> D["4-Layer Context Harness\nL0 Profile · L1 Projects\nL2 Company · L3 Memory\n(0.71 µs BM25 + notify watch)"]
    C --> E["Streaming Translator\n(EN ↔ KO · gemini-3.6-flash SSE)"]
    D --> F["Deterministic Host Guardrails\nStage Router · Active Topic Lock\nMOSS-Live Turn Filters · NEXT-HIT Cache"]
    F --> G["5x-Parallel tokio::join! Engine\nQUICK || YES || NO || ASK || NEXT Q→A\n(3.6-flash + optional 4-neon + Vision JPEG)"]
    E --> H["Native Swift RikuganHUD\nsharingType = .none · Metric Anchors\nZero-Churn PIN/AUTO + 35s Banner + Ear-TTS"]
    G --> H
    H --> I[".rikugan-memory/\nManifest · L3 Q&A Log · debrief_coaching.md"]
    I -.->|rikugan debrief| D
```

### Workspace Layout

```text
rikugan/
├── Cargo.toml                         # Rust 2024 workspace v0.4.0 (unsafe_code = "forbid", LTO release)
├── deny.toml                          # cargo-deny advisories, licenses, bans, sources
├── .github/workflows/ci.yml           # Rust-native CI (fmt, clippy, nextest, deny, audit, macOS bundle)
├── prompts/                           # Diffable templates embedded via include_str! (+ disk override)
├── crates/
│   ├── rikugan-core/                  # Library crate (18 modules: live_ws, live_translate, debrief, ... · 66 tests)
│   └── rikugan-cli/                   # `rikugan` CLI binary (run, replay, practice, debrief, context, auth, doctor · 3 tests)
└── native/                            # Swift CoreAudio Tap + --vision, NSPanel HUD, CaptureCheck, Rikugan.app
```

---

## 4-Layer Self-Organizing Context Harness (`L0–L3`)

Rikugan contains **zero hardcoded resumes, company names, or personal projects**. Point `--context` at any folder containing your Markdown, TXT, or PDF files:

| Layer | Auto-Classification Rule | Runtime Role |
| :--- | :--- | :--- |
| **`L0_profile`** | Filenames/headers matching resume, CV, profile, executive summary | Always pinned at top of `[PINNED FACT SHEET]`; source for intro arc & verified metric baseline |
| **`L1_projects`** | Architecture docs, project write-ups, technical reports | Auto-parsed into `ProjectEntity` cards (aliases, BM25 search hints, entity boundary guards, ASR vocabulary hints, and independent debrief evidence) |
| **`L2_company`** | Role JDs, company values, engineering blogs, interviewer notes, playbooks | Calibrates audience depth, B→C→D→R Contribution Bridge, and reverse Q&A |
| **`L3_memory`** | Session debriefs + `.rikugan-memory/debrief_coaching.md` + `accumulated_memory.jsonl` | Persists answered turns, follow-ups, and 4-axis debrief coaching rules auto-loaded on the next session |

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
# Optional: OpenAI Realtime STT (--asr openai-live)
export OPENAI_API_KEY="your-openai-key"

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
- Use `--asr gemini-live|gemini-audio|openai-live` to choose persistent Gemini Live WebSocket (default, 282 ms, automatic unary failover), unary `gemini-3.6-flash`, or OpenAI `gpt-live-transcribe` (24 kHz resampled).
- Add `--vision` for opt-in 0.5fps change-diff ScreenCaptureKit grounding on whiteboards, CoderPad, or slide decks (fail-closed to `--app` window when set).
- Add `--ear-translate` (and `--ear-translate-target ko`) for simultaneous ear translation via `gemini-4-live-translate` with automatic barge-in playback mute.
- Use `--asr-lang ko` for Korean-language meetings (switches live subtitles to KO→EN).
- Add `--auto-reveal` to switch answer cards automatically instead of `PIN` (manual reveal) mode.
- Add `--no-ear-tts` to disable private macOS ear-pronunciation audio.

### 4. Automated Post-Interview Debrief & `L3_memory` Coaching

```bash
# Score actual recorded candidate speech ("Candidate (me):") against L0/L1 context
./target/release/rikugan debrief ./local/live-sessions/live-YYYYMMDD-HHMMSS \
  --context ./my-context

# Optional: include AI rehearsal cards (--include-generated) or machine-readable output (--json)
./target/release/rikugan debrief ./local/replay_report.json \
  --context ./my-context \
  --include-generated \
  --json
```

Scores recorded candidate utterances across 4 passing-grade axes (**Conclusion-First Clarity**, **Single-Project Lock**, **Verified Metric Grounding** cross-checked strictly against `L0_profile`/`L1_projects`, and **Sentence Brevity & Anti-Slur**), writes `debrief_rubric.md`, and persists coaching rules to `<context>/.rikugan-memory/debrief_coaching.md` (`L3_memory`) so the next session automatically loads them. Returns `INSUFFICIENT_EVIDENCE` if no eligible utterances are present.

### 5. Offline WAV Replay & Latency Benchmark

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

# 2. Full test suite (69 tests: multi-turn Live WS STT/OpenAI 24kHz/Translate mocks, Vision inline JPEG, Debrief L3 roundtrip, VAD, ContextHarness, Wiremock HTTP/SSE, CLI, parity)
cargo nextest run --workspace

# 3. Supply-chain license & vulnerability audit
cargo deny check
cargo audit
```

---

## License

MIT License. Built for personal productivity, interview preparation, and real-time multilingual communication accessibility. Please ensure your use complies with local recording consent laws and meeting policies.
