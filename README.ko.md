<div align="center">
  <img src="assets/rikugan_hero.jpg" alt="Rikugan — 화면공유 비노출 macOS 실시간 영어 미팅·면접 HUD" width="100%" />
  <br /><br />
  <img src="assets/rikugan_icon.jpg" alt="Rikugan 아이콘" width="84" />
  <h1>Rikugan (六眼)</h1>
  <p><strong>제로-Python 네이티브 Rust + Swift 기반 macOS 실시간 미팅·면접 HUD — 상시 Gemini Live WebSocket STT, 4계층 자동 정리 컨텍스트 하네스(L0–L3), 5병렬 구어체 응답, 옵트인 윈도우 비전 및 4축 자동 회고</strong></p>
  <p>
    <a href="README.md">English</a> | <strong>한국어</strong>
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

## 핵심 요약 (Conclusion-First)

**Rikugan은 macOS CoreAudio Process Tap으로 Zoom·시스템 음성을 직접 캡처하고, VAD 경계에 맞춘 오디오를 상시 `gemini-3.5-transcribe-live` WebSocket(`실측 281.7 ms`)으로 스트리밍하며, 오디오 DSP·BM25 컨텍스트 검색·5병렬 응답 오케스트레이션을 단 6.5 MB짜리 순수 Rust 바이너리(`unsafe_code = "forbid"`, Python·OpenSSL 무의존)로 처리한 뒤 화면공유 비노출 네이티브 Swift HUD(`NSWindow.sharingType = .none`) 위에 `QUICK · YES · NO · ASK · NEXT Q→A` 카드를 표시합니다.**

### 설계 원칙 (Bounded Error Rate & Deterministic Guardrails)

실시간 영어 기술 면접과 글로벌 고객 미팅이 무너지는 지점은 세 가지입니다. **응답 지연**(느린 전사로 대화 흐름 단절), **맥락 드리프트**(꼬리질문에서 다른 프로젝트 수치나 사실을 섞어 말함), **화면 흔들림**(말하는 도중 카드가 덮어씌워짐)입니다.

Rikugan은 확률적 모델 생성과 결정론적 Rust/Swift 가드레일을 엄격히 분리해 이 세 가지 실패를 통제합니다.

1. **순수 Rust + Swift 네이티브 번들 (제로-Python, 전체 앱 12 MB)**: `/Applications/Rikugan.app` 내부에 서명된 `arm64` Mach-O 바이너리 5개(`rikugan-core` 6.5 MB, `RikuganHUD` 1.3 MB, `Rikugan` 660 KB, `RikuganAudio` 215 KB, `CaptureCheck` 132 KB)만 포함합니다. Python, `uv`, `.venv`, OpenSSL 설치가 전혀 필요 없습니다.
2. **상시 Live WebSocket STT (`gemini-3.5-transcribe-live`, 실측 281.7 ms)**: `tokio-tungstenite` + `rustls`로 VAD 경계(10프레임 프리롤 포함)에 맞춘 16kHz PCM16 프레임을 `BidiGenerateContent` WebSocket(`verbatim` 모드, 턴별 `oneshot` 소유권 분리)으로 스트리밍하고, 20초 무음 시 선제 종료(120초 `WS 1008` 끊김 방지)하며, 단절 시 단발 `gemini-3.6-flash`로 자동 페일오버합니다. 명시적 `--asr openai-live`(`gpt-live-transcribe`, 24kHz 리샘플링 및 `item_id` 엄격 매칭)도 지원합니다.
3. **즉시 `NEXT Q → A` 캐시 히트 + MOSS-Live 1.1 턴 제어 + 텔레프롬프터 HUD**: 이전 턴에 예측한 꼬리질문이 나오면 ASR 직후 `< 1 ms` 캐시 조회로 사전 답변 `NEXT A`를 즉시 표시·PIN 스테이징(피벗어 차단)하고, 생각 멈춤(`uh...`, `let me think...`) 및 패널 간 교차 발화에서 오발화를 차단하며, HUD에서 정량 수치 앵커 강조와 **35초 장황화 경고 배너**(`mic_rebound`/재연결 시 자동 리셋)를 표시합니다.
4. **옵트인 Fail-Closed 윈도우 비전(`--vision`) · 동시통역 이어폰(`--ear-translate`) · `rikugan debrief` 자동 회고**: 0.5fps 변경 감지(diff > 5%) ScreenCaptureKit JPEG(`--app` 대상 창 fail-closed 스코핑)로 화이트보드·CoderPad를 접지하고, 바지인 시 `afplay`를 즉시 중단하는 `gemini-4-live-translate` 한국어 동시통역과, 실제 지원자 발화를 `L0_profile`/`L1_projects` 독립 근거와 대조 채점해 다음 세션 `L3_memory`에 자동 로드하는 `rikugan debrief`를 제공합니다.
5. **4계층 자가 정리 컨텍스트 하네스(`L0–L3`) & OS 레벨 비노출 검증**: `--context <dir>`의 `.md`/`.txt`/`.pdf` 문서를 자동 분류해 **Active Topic Lock**·**Entity Boundary Guard**를 동적 생성(`notify` 핫 리로드)하고, `NSWindow.sharingType = .none` + `CaptureCheck`로 화면공유 비노출을 검증합니다.

---

## 실제 HUD 화면 및 Zoom 시연 영상

### 네이티브 macOS HUD (`STAGE · YES / NO / ASK · NEXT Q→A`)

<p align="center">
  <img src="assets/rikugan_hud_preview.png" alt="Rikugan 네이티브 HUD 스크린샷 — SYSTEM_DESIGN 단계, 4계층 컨텍스트 배지, YES/NO/ASK 분기 및 NEXT Q->A 예상 꼬리질문 UI" width="92%" />
</p>

### 실제 Zoom 풀듀플렉스 시연 영상 (`Elena Chen · Horizon AI`)

아래 썸네일을 클릭하면 실제 Zoom 통화 중 실시간 자막·컨텍스트 접지·답변 생성이 동작하는 2분 시연 영상([`assets/rikugan_demo.mp4`](assets/rikugan_demo.mp4), 720p H.264, 3.0 MB)을 볼 수 있습니다.

<p align="center">
  <a href="https://github.com/mangowhoiscloud/rikugan/raw/main/assets/rikugan_demo.mp4">
    <img src="assets/rikugan_demo_poster.jpg" alt="Rikugan 실시간 Zoom 시연 영상 보기" width="92%" />
  </a>
</p>

> **시연 안내**: 위 영상은 문서화 녹화를 위해 `--allow-capture` 옵션을 명시적으로 켜고 촬영했습니다. 일반 `rikugan run` 실행 시에는 기본값(`sharingType = .none`)이 적용되어 Zoom 및 OS 화면 녹화에서 HUD가 보이지 않습니다.

---

## 로컬 실측 성능 (Apple Silicon · Release 빌드)

`rikugan bench-local` 실측값 (`cargo build --release`, `lto = "thin"`, `codegen-units = 1`, `strip = true`):

| 핫패스 연산 | 실측 레이턴시 | 반복 횟수 | Rust 구현 방식 |
| :--- | :---: | :---: | :--- |
| **VAD 프레임 판정 (20ms / `f32` 320샘플)** | **0.053 µs/op** | `n = 100,000` | 제로 할당 슬라이스 RMS/dBFS + 적응형 노이즈 플로어 |
| **스트리밍 부분 JSON 카드 파서** | **0.437 µs/op** | `n = 10,000` | 점진적 JSON 복구 + 대시/외래어 필터 |
| **BM25 컨텍스트 검색 (`sample_resume.md`, Top 3)** | **0.708 µs/op** | `n = 10,000` | 인메모리 TF/IDF + 정량 지표 부스터 |
| **1초 16kHz PCM16 RIFF WAV 인코딩** | **7.929 µs/op** | `n = 1,000` | 단일 사전 할당 `Vec<u8>` (44바이트 헤더 + PCM16) |
| **Live WebSocket STT (`gemini-3.5-transcribe-live`, `verbatim`)** | **281.7 ms** | 실측 E2E | 상시 `BidiGenerateContent` WS + VAD `audioStreamEnd` |
| **EOT → 첫 답변 도달 (`5x-parallel`)** | **890–994 ms** (`NEXT-HIT` 캐시 조회 `< 1 ms`) | 실측 E2E | `QUICK \|\| YES \|\| NO \|\| ASK \|\| NEXT Q→A` 동시 생성 |
| **릴리스 바이너리 크기 (`rikugan-core`)** | **6.5 MB** (전체 `.app` `12 MB`) | Mach-O `arm64` | 정적 `rustls` + `tokio-tungstenite`, 제로 Python, `unsafe_code = "forbid"` |

---

## 시스템 아키텍처

```mermaid
flowchart LR
    A["Zoom / 시스템 오디오\n(Swift CoreAudio Process Tap)\n+ 로컬 마이크 + 옵트인 --vision JPEG (Tag 7)"] --> B["Rust Adaptive VAD\n0.053 µs/frame · 10프레임 프리롤\nSemantic EOT + Barge-In + 35초 장황화 경고"]
    B --> C["상시 Live WebSocket STT\n(gemini-3.5-transcribe-live · verbatim · 282 ms)\n단발 3.6-flash 페일오버 · 옵트인 openai-live"]
    B -.->|--ear-translate| T["Gemini 4 Live Translate WS\n(24kHz PCM + 바지인 즉시 중단)"]
    C --> D["4계층 컨텍스트 하네스\nL0 프로필 · L1 프로젝트\nL2 기업/직무 · L3 메모리\n(0.71 µs BM25 + notify 워처)"]
    C --> E["스트리밍 번역기\n(EN ↔ KO · gemini-3.6-flash SSE)"]
    D --> F["결정론적 호스트 가드레일\n라운드 감지 · Active Topic Lock\nMOSS-Live 턴 필터 · NEXT-HIT 캐시"]
    F --> G["5병렬 tokio::join! 답변 엔진\nQUICK || YES || NO || ASK || NEXT Q→A\n(3.6-flash + 선택적 4-neon + Vision JPEG)"]
    E --> H["네이티브 Swift RikuganHUD\nsharingType = .none · 수치 앵커 강조\n무변동 PIN/AUTO + 35초 배너 + Ear-TTS"]
    G --> H
    H --> I[".rikugan-memory/\n매니페스트 · L3 Q&A 로그 · debrief_coaching.md"]
    I -.->|rikugan debrief| D
```

### 워크스페이스 구조

```text
rikugan/
├── Cargo.toml                         # Rust 2024 워크스페이스 v0.4.0 (unsafe_code = "forbid", LTO 릴리스)
├── deny.toml                          # cargo-deny 취약점·라이선스·중복 정책
├── .github/workflows/ci.yml           # Rust 네이티브 CI (fmt, clippy, nextest, deny, audit, macOS 번들)
├── prompts/                           # include_str! 내장 + 디스크 오버라이드 지원 프롬프트
├── crates/
│   ├── rikugan-core/                  # 핵심 라이브러리 (18모듈: live_ws, live_translate, debrief 등 · 66개 테스트)
│   └── rikugan-cli/                   # `rikugan` CLI 바이너리 (run, replay, practice, debrief, context, auth, doctor · 3개 테스트)
└── native/                            # Swift CoreAudio Tap + --vision, NSPanel HUD, CaptureCheck, Rikugan.app
```

---

## 4계층 자가 정리 컨텍스트 하네스 (`L0–L3`)

Rikugan 소스 코드에는 **특정 개인의 이력서나 회사 정보가 전혀 하드코딩되어 있지 않습니다.** 본인의 `.md`, `.txt`, `.pdf` 문서를 임의의 폴더에 넣고 `--context`로 지정하면 아래 4계층으로 자동 구조화됩니다.

| 계층 | 자동 분류 기준 | 런타임 역할 |
| :--- | :--- | :--- |
| **`L0_profile`** | `resume`, `cv`, `profile`, `summary` 등 경력 요약 문서 | `[PINNED FACT SHEET]` 최상단 고정, 자기소개 아크 및 검증된 수치 기준선 |
| **`L1_projects`** | 프로젝트 아키텍처, 기술 보고서, 성과 기록 | `ProjectEntity` 자동 추출(별칭, BM25 검색 힌트, 엔티티 경계 가드, ASR 어휘 힌트 및 debrief 독립 근거) |
| **`L2_company`** | 채용 공고(JD), 기업 핵심가치, 공식 기술 블로그, 면접관 메모, 플레이북 | 청중 캘리브레이션, `Contribution Bridge`, 역질문 생성 근거 |
| **`L3_memory`** | 과거 면접 회고 + `.rikugan-memory/debrief_coaching.md` + `accumulated_memory.jsonl` | 세션 간 질문·답변·꼬리질문 및 4축 회고 코칭 규칙을 다음 세션에 자동 로드 |

미팅 시작 전 컨텍스트 분류 결과와 매니페스트를 즉시 확인할 수 있습니다.

```bash
./target/release/rikugan context classify --context ./my-interview-context
```

통화 중 폴더에 메모를 추가·수정하면 OS 파일 워처(`notify`)가 즉시 감지해 재시작 없이 핫 리로드합니다.

---

## 빠른 시작 (Quickstart)

### 1. 요구 사항
- **macOS 14.2+** (Apple Silicon, CoreAudio Process Tap은 macOS 14.2 이상 지원)
- **Rust stable 툴체인** (`cargo`, `rustc`) 및 **Xcode Command Line Tools** (`swiftc`)
- **Google Gemini 인증** (완전 단독 제로-Python 구동을 위한 macOS Keychain / `GEMINI_API_KEY`, 또는 선택적 `gcloud` OAuth ADC)
- **PDF 인덱싱(선택)**: `.pdf` 이력서 사용 시 `brew install poppler`(`pdftotext`) 권장 (`.md`/`.txt`는 외부 도구 불필요)

### 2. Rust + Swift 네이티브 빌드 및 단독 `.app` 설치

```bash
git clone https://github.com/mangowhoiscloud/rikugan.git
cd rikugan

# Rust 릴리스 바이너리(target/release/rikugan) + Swift Audio/HUD/CaptureCheck 빌드
bash native/build.sh

# 제로-Python 단독 실행 앱 /Applications/Rikugan.app 빌드 및 설치
bash native/build-app.sh
```

환경 진단, 로컬 마이크로 벤치마크, ScreenCaptureKit 비노출 여부를 한 번에 확인합니다.

```bash
./target/release/rikugan doctor
./target/release/rikugan bench-local
./target/release/rikugan check-capture
```

### 3. 인증 설정 (하드코딩 시크릿 없음)

```bash
# 방법 A: 공식 Google OAuth (ADC)
./target/release/rikugan auth login google --oauth

# 방법 B: macOS Keychain에 Gemini API 키 안전 저장
./target/release/rikugan auth login google --keychain

# 방법 C: 로컬 환경변수 (.env, gitignored)
export GEMINI_API_KEY="your-key-here"
# 선택: OpenAI Realtime STT (--asr openai-live 사용 시)
export OPENAI_API_KEY="your-openai-key"

# 현재 인증 상태 확인 (비밀값 자동 마스킹)
./target/release/rikugan auth status
```

---

## 사용법

### 1. 로컬 컨텍스트 4계층 자동 분류

```bash
./target/release/rikugan context classify --context ./my-context
```

### 2. 4라운드 모의면접 리허설 (CLI + 네이티브 HUD)

```bash
./target/release/rikugan practice \
  --round system-design \
  --context ./my-context \
  --hud \
  --linger 15
```

지원 라운드 프리셋: `intro`, `system-design`, `plan-build`, `conversational`, `all` (`--question "..."`로 직접 질문 주입 가능).

### 3. 실시간 Zoom / 미팅 실행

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

- Google Meet·브라우저 통화·유튜브 등 전체 시스템 음성을 캡처하려면 `--app all`을 사용합니다.
- `--asr gemini-live|gemini-audio|openai-live`로 상시 Gemini Live WebSocket(기본, 282 ms, 단절 시 단발 자동 페일오버), 단발 `gemini-3.6-flash`, OpenAI `gpt-live-transcribe`(24 kHz 리샘플링) 중 선택합니다.
- 화이트보드·CoderPad·슬라이드 화면 접지를 켜려면 `--vision`을 추가합니다(`--app` 지정 시 해당 창에만 fail-closed 스코핑).
- `gemini-4-live-translate` 기반 한국어 동시통역 이어폰 출력을 켜려면 `--ear-translate`를 추가합니다(바지인 시 자동 중단).
- 한국어 미팅(KO→EN 자막)은 `--asr-lang ko`를 지정합니다.
- `PIN`(수동 전환) 대신 턴마다 자동 카드 전환을 원하면 `--auto-reveal`을 추가합니다.
- 개인 이어폰 발음 가이드(Ear-TTS)를 끄려면 `--no-ear-tts`를 추가합니다.

### 4. 면접 종료 후 4축 루브릭 자동 채점 & `L3_memory` 누적

```bash
# 실제 기록된 지원자 발화("Candidate (me):")를 L0/L1 컨텍스트와 대조 채점
./target/release/rikugan debrief ./local/live-sessions/live-YYYYMMDD-HHMMSS \
  --context ./my-context

# 선택: AI 리허설 카드 포함 채점(--include-generated) 또는 JSON 출력(--json)
./target/release/rikugan debrief ./local/replay_report.json \
  --context ./my-context \
  --include-generated \
  --json
```

실제 지원자 발화를 4축 합격 루브릭(**두괄식 명확성**, **단일 프로젝트 고정**, **`L0_profile`/`L1_projects` 독립 근거 기반 정량 수치 검증**, **문장 간결성·발음 안정성**)으로 채점해 `debrief_rubric.md`를 생성하고 `<context>/.rikugan-memory/debrief_coaching.md`(`L3_memory`)에 저장해 다음 세션에서 자동 로드합니다. 채점 가능한 발화가 없으면 `INSUFFICIENT_EVIDENCE`를 반환합니다.

### 5. WAV 오프라인 리플레이 및 레이턴시 측정

```bash
./target/release/rikugan replay sample_16k_mono.wav \
  --context ./my-context \
  --hud \
  --play-audio \
  --out ./local/replay_report.json
```

---

## 전역 HUD 단축키

| 단축키 | 동작 |
| :--- | :--- |
| `⌃⌥ H` | HUD 즉시 숨기기 / 표시 |
| `⌃⌥ T` | 클릭 통과(스텔스) 모드 전환 |
| `⌃⌥ M` | 컴팩트 바 ↔ 전체 패널 전환 |
| `⌃⌥ ↵` | 답변 카드 즉시 생성 / 표시 |
| `⌃⌥ N` | 대기 중인 다음 답변 카드 즉시 표시 |
| `⌃⌥ A` | `PIN`(수동 확정) ↔ `AUTO`(자동 전환) 모드 토글 |
| `⌃⌥ V` | Ear-TTS 오디오 켜기 / 끄기 |
| `⌃⌥ 0` | `QUICK` 오프너 발음 Ear-TTS 재생 |
| `⌃⌥ 1` | `YES` 답변 발음 Ear-TTS 재생 |
| `⌃⌥ 2` | `NO` 트레이드오프 답변 발음 Ear-TTS 재생 |
| `⌃⌥ 3` | `ASK` 역질문 발음 Ear-TTS 재생 |
| `⌃⌥ 4` | 예상 꼬리질문 사전 답변(`NEXT A`) 발음 Ear-TTS 재생 |
| `⌃⌥ R` | 현재 메인 답변 다시 듣기 |

---

## Rust 네이티브 테스트 · 보안 감사 · CI

모든 PR 및 `main` 푸시에서 4개 Rust 네이티브 CI 잡([`.github/workflows/ci.yml`](.github/workflows/ci.yml))이 실행됩니다.

```bash
# 1. 포맷 및 엄격 린트 (unsafe_code = "forbid", clippy -D warnings)
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings

# 2. 전체 테스트 스위트 (69개: 멀티턴 Live WS STT/OpenAI 24kHz/Translate 모킹, Vision JPEG, Debrief L3 왕복, VAD, ContextHarness, Wiremock HTTP/SSE, CLI, 패리티)
cargo nextest run --workspace

# 3. 공급망 라이선스 및 취약점 감사
cargo deny check
cargo audit
```

---

## 라이선스

MIT License. 개인 생산성, 면접 준비 및 실시간 다국어 소통 보조를 목적으로 제작되었습니다. 실제 미팅 환경에서는 현지 녹음·동의 규정 및 회의 정책을 준수해 사용하세요.
