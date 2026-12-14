<div align="center">
  <img src="assets/rikugan_hero.jpg" alt="Rikugan — 화면공유 비노출 macOS 실시간 영어 미팅·면접 HUD" width="100%" />
  <br /><br />
  <img src="assets/rikugan_icon.jpg" alt="Rikugan 아이콘" width="84" />
  <h1>Rikugan (六眼)</h1>
  <p><strong>제로-Python 네이티브 Rust + Swift 기반 macOS 실시간 미팅·면접 HUD — Gemini Native Audio, 4계층 자동 정리 컨텍스트 하네스(L0–L3), 5병렬 구어체 응답 엔진</strong></p>
  <p>
    <a href="README.md">English</a> | <strong>한국어</strong>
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

## 핵심 요약 (Conclusion-First)

**Rikugan은 macOS CoreAudio Process Tap으로 Zoom·시스템 음성을 직접 캡처하고, 오디오 DSP·VAD·BM25 컨텍스트 검색·5병렬 Gemini Native Audio 오케스트레이션을 단 5.8 MB짜리 순수 Rust 바이너리(`unsafe_code = "forbid"`, Python·OpenSSL 무의존)로 처리한 뒤, 화면공유 비노출 네이티브 Swift HUD(`NSWindow.sharingType = .none`) 위에 `QUICK · YES · NO · ASK · NEXT Q→A` 카드를 표시합니다.**

### 설계 원칙 (Bounded Error Rate & Deterministic Guardrails)

실시간 영어 기술 면접과 글로벌 고객 미팅이 무너지는 지점은 세 가지입니다. **응답 지연**(느린 전사로 대화 흐름 단절), **맥락 드리프트**(꼬리질문에서 다른 프로젝트 수치나 사실을 섞어 말함), **화면 흔들림**(말하는 도중 카드가 덮어씌워짐)입니다.

Rikugan은 확률적 모델 생성과 결정론적 Rust/Swift 가드레일을 엄격히 분리해 이 세 가지 실패를 통제합니다.

1. **순수 Rust + Swift 네이티브 번들 (제로-Python, 전체 앱 7.9 MB)**: `/Applications/Rikugan.app` 내부에 서명된 `arm64` Mach-O 바이너리 4개(`rikugan-core` 5.8 MB, `RikuganHUD` 1.2 MB, `Rikugan` 698 KB, `RikuganAudio` 181 KB)만 포함합니다. Python, `uv`, `.venv`, OpenSSL 설치가 전혀 필요 없습니다.
2. **로컬 MLX/Whisper 제거 → Gemini Native Audio (`gemini-3.6-flash`)**: 16kHz PCM16 WAV를 **8.6 µs** 만에 인코딩해 프로젝트 고유명사 어휘 힌트(`vocabulary_hints`)와 함께 `gemini-3.6-flash`(`thinkingBudget: 0`)로 전송합니다. 로컬 VRAM 점유 0으로 전문 용어 인식률을 높였습니다.
3. **4계층 자가 정리 컨텍스트 하네스 (`L0–L3`)**: 개인 `.md`, `.txt`, `.pdf` 문서를 `--context <dir>`에 넣기만 하면 `L0_profile`, `L1_projects`, `L2_company`, `L3_memory`로 자동 분류합니다. 코드에 개인·회사 정보를 하드코딩하지 않고 **Active Topic Lock(주제 고정)**과 **Entity Boundary Guard(엔티티 경계 보호)**를 동적 생성하며, `notify` 파일 워처로 편집 시 즉시 핫 리로드합니다.
4. **5병렬 `tokio::join!` 생성 + 무변동(Zero-Churn) 불변성**: 단일 HTTP/2(`rustls`) 커넥션 풀 위에서 `QUICK || YES || NO || ASK || NEXT Q→A`를 병렬 생성하고, 선택적 2단계 `gemini-4-neon` 정제는 `AbortHandle` 취소 가드로 제어해 발화 도중 화면 텍스트가 절대 흔들리지 않습니다.
5. **OS 레벨 화면공유 비노출 검증**: 네이티브 Swift `NSPanel`에 `sharingType = .none`을 적용하고, 동봉된 `CaptureCheck`(ScreenCaptureKit) 바이너리로 Zoom·Meet·Slack 화면공유 시 비노출을 직접 검증합니다.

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
| **VAD 프레임 판정 (20ms / `f32` 320샘플)** | **0.051 µs/op** | `n = 100,000` | 제로 할당 슬라이스 RMS/dBFS + 적응형 노이즈 플로어 |
| **스트리밍 부분 JSON 카드 파서** | **0.494 µs/op** | `n = 10,000` | 점진적 JSON 복구 + 대시/외래어 필터 |
| **BM25 컨텍스트 검색 (`sample_resume.md`, Top 3)** | **0.739 µs/op** | `n = 10,000` | 인메모리 TF/IDF + 정량 지표 부스터 |
| **1초 16kHz PCM16 RIFF WAV 인코딩** | **8.639 µs/op** | `n = 1,000` | 단일 사전 할당 `Vec<u8>` (44바이트 헤더 + PCM16) |
| **릴리스 바이너리 크기 (`rikugan-core`)** | **5.8 MB** | Mach-O `arm64` | 정적 `rustls`, 제로 Python, `unsafe_code = "forbid"` |

---

## 시스템 아키텍처

```mermaid
flowchart LR
    A["Zoom / 시스템 오디오\n(Swift CoreAudio Process Tap)\n+ 로컬 마이크 (하드웨어 AEC)"] --> B["Rust Adaptive VAD\n0.051 µs/frame\nSemantic EOT + Barge-In"]
    B --> C["Gemini Native Audio ASR\n(gemini-3.6-flash + 어휘 힌트)\nHTTP/2 rustls"]
    C --> D["4계층 컨텍스트 하네스\nL0 프로필 · L1 프로젝트\nL2 기업/직무 · L3 메모리\n(0.74 µs BM25 + notify 워처)"]
    C --> E["스트리밍 번역기\n(EN ↔ KO · gemini-3.6-flash SSE)"]
    D --> F["결정론적 호스트 가드레일\n라운드 감지 · Active Topic Lock\n엔티티 경계 · Repeat Recovery"]
    F --> G["5병렬 tokio::join! 답변 엔진\nQUICK || YES || NO || ASK || NEXT Q→A\n(3.6-flash + 선택적 4-neon 정제)"]
    E --> H["네이티브 Swift RikuganHUD\nsharingType = .none\n무변동 PIN/AUTO + Ear-TTS"]
    G --> H
    H --> I[".rikugan-memory/\n매니페스트 + L3 Q&A 누적"]
```

### 워크스페이스 구조

```text
rikugan/
├── Cargo.toml                         # Rust 2024 워크스페이스 (unsafe_code = "forbid", LTO 릴리스)
├── deny.toml                          # cargo-deny 취약점·라이선스·중복 정책
├── .github/workflows/ci.yml           # Rust 네이티브 CI (fmt, clippy, nextest, deny, audit, macOS 번들)
├── prompts/                           # include_str! 내장 + 디스크 오버라이드 지원 프롬프트
├── crates/
│   ├── rikugan-core/                  # 핵심 라이브러리 (13모듈, 55개 단위/패리티/wiremock 테스트, 벤치)
│   └── rikugan-cli/                   # `rikugan` CLI 바이너리 (clap derive, 파서 테스트 3개)
└── native/                            # Swift CoreAudio Process Tap, NSPanel HUD, CaptureCheck, Rikugan.app
```

---

## 4계층 자가 정리 컨텍스트 하네스 (`L0–L3`)

Rikugan 소스 코드에는 **특정 개인의 이력서나 회사 정보가 전혀 하드코딩되어 있지 않습니다.** 본인의 `.md`, `.txt`, `.pdf` 문서를 임의의 폴더에 넣고 `--context`로 지정하면 아래 4계층으로 자동 구조화됩니다.

| 계층 | 자동 분류 기준 | 런타임 역할 |
| :--- | :--- | :--- |
| **`L0_profile`** | `resume`, `cv`, `profile`, `summary` 등 경력 요약 문서 | `[PINNED FACT SHEET]` 최상단 고정, 자기소개 아크 및 핵심 지표 기준선 |
| **`L1_projects`** | 프로젝트 아키텍처, 기술 보고서, 성과 기록 | `ProjectEntity` 자동 추출(별칭, BM25 검색 힌트, 엔티티 경계 가드, Gemini ASR 어휘 힌트) |
| **`L2_company`** | 채용 공고(JD), 기업 핵심가치, 공식 기술 블로그, 면접관 메모, 플레이북 | 청중 캘리브레이션, `Contribution Bridge`, 역질문 생성 근거 |
| **`L3_memory`** | 과거 면접 회고 + 런타임 `.rikugan-memory/accumulated_memory.jsonl` | 세션 간 질문·답변·예상 꼬리질문 누적 메모리 |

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
- 한국어 미팅(KO→EN 자막)은 `--asr-lang ko`를 지정합니다.
- `PIN`(수동 전환) 대신 턴마다 자동 카드 전환을 원하면 `--auto-reveal`을 추가합니다.
- 개인 이어폰 발음 가이드(Ear-TTS)를 끄려면 `--no-ear-tts`를 추가합니다.

### 4. WAV 오프라인 리플레이 및 레이턴시 측정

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

# 2. 전체 테스트 스위트 (58개: VAD, 4계층 ContextHarness, wiremock Gemini HTTP/SSE, CLI, 프로토콜 패리티)
cargo nextest run --workspace

# 3. 공급망 라이선스 및 취약점 감사
cargo deny check
cargo audit
```

---

## 라이선스

MIT License. 개인 생산성, 면접 준비 및 실시간 다국어 소통 보조를 목적으로 제작되었습니다. 실제 미팅 환경에서는 현지 녹음·동의 규정 및 회의 정책을 준수해 사용하세요.
