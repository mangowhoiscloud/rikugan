<div align="center">
  <img src="assets/rikugan_hero.jpg" alt="Rikugan — Screen-Share-Invisible macOS Real-Time Interview & Meeting HUD" width="100%" />
  <br /><br />
  <img src="assets/rikugan_icon.jpg" alt="Rikugan Icon" width="84" />
  <h1>Rikugan (六眼)</h1>
  <p><strong>Screen-share-invisible macOS real-time English meeting &amp; interview HUD powered by Gemini Native Audio, a 4-Layer Self-Organizing Context Harness, and 5-way parallel spoken response synthesis.</strong></p>
  <p>
    <strong>English</strong> | <a href="README.ko.md">한국어</a>
  </p>
  <p>
    <img src="https://img.shields.io/badge/macOS-14.2%2B%20Apple%20Silicon-000000?style=flat-square&logo=apple" alt="macOS 14.2+" />
    <img src="https://img.shields.io/badge/Python-3.11%2B-3776AB?style=flat-square&logo=python&logoColor=white" alt="Python 3.11+" />
    <img src="https://img.shields.io/badge/Swift-CoreAudio%20Tap%20%2B%20NSPanel-F05138?style=flat-square&logo=swift&logoColor=white" alt="Swift" />
    <img src="https://img.shields.io/badge/Gemini-Native%20Audio%203.6%20Flash%20%2B%204%20Neon-4285F4?style=flat-square&logo=google" alt="Gemini" />
    <img src="https://img.shields.io/badge/Tests-30%20Passed-22C55E?style=flat-square" alt="30 Passed" />
  </p>
</div>

---

## Executive Summary

**Rikugan captures live Zoom or system audio directly via macOS CoreAudio Process Tap, transcribes and translates with Gemini Native Audio (`gemini-3.6-flash`), grounds every turn in your own auto-classified 4-layer local documents, and renders a screen-share-invisible native HUD (`NSWindow.sharingType = .none`) with 5 parallel response tracks (`QUICK · YES · NO · ASK · NEXT Q→A`)—without leaking personal data or interrupting you mid-sentence.**

### Why Rikugan Exists (Engineering First Principles)

Live global interviews and customer engineering calls fail for three concrete reasons: **latency** (slow transcription breaks conversational flow), **context drift** (generic LLMs hallucinate metrics or mix unrelated projects on follow-ups), and **visual churn** (cards mutating while your eyes are reading).

Rikugan treats live meeting assistance as a **bounded-error real-time systems problem**, separating deterministic host guardrails from fast model synthesis:

1. **Zero Local ASR Bottleneck → Gemini Native Audio**: Direct 16kHz PCM16 WAV inline audio to `gemini-3.6-flash` (`thinkingBudget: 0`) injected with vocabulary hints extracted from your own projects—higher proper-noun accuracy than local Whisper/MLX models with zero local VRAM overhead.
2. **Self-Organizing 4-Layer Context Harness (`L0–L3`)**: Drop any personal `.md`, `.txt`, or `.pdf` files into `--context <dir>`. Rikugan deterministically classifies them into `L0_profile`, `L1_projects`, `L2_company`, and `L3_memory`, dynamically builds an **Active Topic Lock** + **Entity Boundary Guard** (zero hardcoded user data in source code), and accumulates cross-session memory in `.rikugan-memory/`.
3. **5-Way Parallel Spoken Synthesis + Zero-Churn Immutability**: Fires `QUICK || YES || NO || ASK || NEXT Q→A` concurrently so a breathable, anti-slur opening sentence lands first while full B→C→D→R (`Business → Customer → Depth → Resolution`) cards commit atomically and never overwrite while you speak.
4. **Hardware-Verified Screen-Share Stealth**: Native Swift `NSPanel` sets `sharingType = .none` and ships with a standalone `CaptureCheck` ScreenCaptureKit verifier to prove zero leakage into Zoom, Google Meet, or Slack screen shares.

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

## System Architecture

```mermaid
flowchart LR
    A["Zoom / System Audio\n(CoreAudio Process Tap)\n+ Local Mic (Hardware AEC)"] --> B["Adaptive VAD\n& Semantic EOT\n(450–680ms)"]
    B --> C["Gemini Native Audio ASR\n(gemini-3.6-flash + Vocab Hints)"]
    C --> D["4-Layer Context Harness\nL0 Profile · L1 Projects\nL2 Company · L3 Memory"]
    C --> E["Streaming Translator\n(EN ↔ KO · gemini-3.6-flash)"]
    D --> F["Host State Guardrails\nStage Router · Active Topic Lock\nEntity Boundary · Repeat Recovery"]
    F --> G["5x-Parallel Answer Engine\nQUICK || YES || NO || ASK || NEXT Q→A\n(3.6-flash + optional 4-neon refine)"]
    E --> H["Native Swift RikuganHUD\nsharingType = .none\nZero-Churn PIN/AUTO + Ear-TTS"]
    G --> H
    H --> I[".rikugan-memory/\nManifest + L3 Q&A Log"]
```

### Key Guardrails Built Into the Runtime

| Layer | Deterministic Mechanism | Failure Mode Prevented |
| :--- | :--- | :--- |
| **Audio Capture** | CoreAudio Process Tap (`us.zoom.xos`) + Hardware AEC + Ear-TTS echo overlap filter | Self-voice feedback loops and Bluetooth HFP headphone bleed |
| **Topic Routing** | Dynamic `ActiveTopicLock` & `EntityBoundaryGuard` built from `L0`/`L1` headings | Project drift or blending metrics across unrelated projects on follow-ups |
| **Interview Stage** | Deterministic stage classifier (`INTRO`, `PROJECT_DEEP_DIVE`, `SYSTEM_DESIGN`, `PLAN_BUILD_REVIEW`, `CUSTOMER_ALIGNMENT`, `WHY_COMPANY`, `REVERSE_QA`) | Generic answers misaligned with the current round or interviewer role |
| **UI Stability** | Monotonic append-only cards + `PIN` (pull) mode + `barge_in` mic lock | Text mutating mid-sentence while you are reading aloud |
| **Privacy & Auth** | Google OAuth ADC / macOS Keychain / `.env`; `local/` & `.rikugan-memory/` gitignored | Zero hardcoded secrets or personal resumes in source code |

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
uv run rikugan context classify --context ./my-interview-context
```

Rikugan hot-reloads any file edits or newly dropped notes within 2 seconds during a live session—no restart needed.

---

## Quickstart

### 1. Prerequisites
- **macOS 14.2+** (Apple Silicon recommended; CoreAudio Process Tap requires macOS 14.2+)
- **Python 3.11+**, [`uv`](https://docs.astral.sh/uv/), and **Xcode Command Line Tools** (`swiftc`)
- **Google Gemini credentials** (Google OAuth ADC, macOS Keychain, or `GEMINI_API_KEY`)

### 2. Install & Build Native Binaries

```bash
git clone https://github.com/mangowhoiscloud/rikugan.git
cd rikugan

# Install Python runtime & test dependencies
uv sync --extra dev

# Build native Swift binaries: RikuganAudio, RikuganHUD, CaptureCheck
bash native/build.sh

# Optional: build standalone /Applications/Rikugan.app launcher
bash native/build-app.sh
```

Verify screen-share invisibility locally via ScreenCaptureKit:

```bash
uv run rikugan check-capture
```

### 3. Configure Authentication (Zero Hardcoded Secrets)

Choose any of the three supported flows:

```bash
# Option A: Official Google OAuth (ADC with Gemini scopes)
uv run rikugan auth login google --oauth

# Option B: Store Gemini API key securely in macOS Keychain
uv run rikugan auth login google --keychain

# Option C: Local .env file (gitignored)
export GEMINI_API_KEY="your-key-here"

# Inspect active auth status (secrets always redacted)
uv run rikugan auth status
```

---

## Usage

### 1. Classify Your Context Folder

```bash
uv run rikugan context classify --context ./my-context
```

### 2. Run a 4-Round Practice Rehearsal (Text + Native HUD)

```bash
uv run rikugan practice \
  --round system-design \
  --context ./my-context \
  --hud \
  --linger 15
```

Available presets: `intro`, `system-design`, `plan-build`, `conversational`, `all`, or custom questions via `--question "..."`.

### 3. Start a Live Zoom / Meeting Session

```bash
uv run rikugan run \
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
uv run rikugan replay sample_16k_mono.wav \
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
| `⌃⌥ ↵` | Reveal next staged card (or force-generate card now) |
| `⌃⌥ N` | Toggle `PIN` (manual lock) vs `AUTO` card switching |
| `⌃⌥ 0` | Privately speak `QUICK` opener via Ear-TTS |
| `⌃⌥ 1` | Privately speak `YES` answer via Ear-TTS |
| `⌃⌥ 2` | Privately speak `NO` trade-off answer via Ear-TTS |
| `⌃⌥ 3` | Privately speak `ASK` question via Ear-TTS |
| `⌃⌥ 4` | Privately speak predicted `NEXT A` answer via Ear-TTS |
| `⌃⌥ R` | Replay current primary answer via Ear-TTS |
| `⌃⌥ A` | Toggle Ear-TTS audio on/off |

---

## Verification & Testing

```bash
# Run full unit test suite (30 tests: VAD, ContextHarness L0–L3, Gemini Audio ASR, Protocol, Auth)
uv run pytest -v
```

---

## License

MIT License. Built for personal productivity, interview preparation, and real-time multilingual communication accessibility. Please ensure your use complies with local recording consent laws and meeting policies.
