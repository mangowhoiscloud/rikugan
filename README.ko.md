<div align="center">
  <img src="assets/rikugan_hero.jpg" alt="Rikugan — 화면공유 비노출 macOS 실시간 영어 미팅·면접 HUD" width="100%" />
  <br /><br />
  <img src="assets/rikugan_icon.jpg" alt="Rikugan 아이콘" width="84" />
  <h1>Rikugan (六眼)</h1>
  <p><strong>Gemini Native Audio, 4계층 자동 정리 컨텍스트 하네스(L0–L3), 5병렬 구어체 응답 엔진을 결합한 화면공유 비노출 macOS 실시간 미팅·면접 HUD</strong></p>
  <p>
    <a href="README.md">English</a> | <strong>한국어</strong>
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

## 핵심 요약 (Conclusion-First)

**Rikugan은 macOS CoreAudio Process Tap으로 Zoom·시스템 음성을 직접 캡처하고, Gemini Native Audio(`gemini-3.6-flash`)로 즉시 전사·번역하며, 사용자가 폴더에 넣어 둔 개인 문서를 4계층(L0–L3)으로 자동 분류·접지해 화면공유 비노출 네이티브 HUD(`NSWindow.sharingType = .none`) 위에 5개 병렬 응답(`QUICK · YES · NO · ASK · NEXT Q→A`)을 표시합니다.**

### 설계 원칙 (Bounded Error Rate & Deterministic Guardrails)

실시간 영어 기술 면접과 글로벌 고객 미팅이 무너지는 지점은 세 가지입니다. **응답 지연**(느린 전사로 대화 흐름 단절), **맥락 드리프트**(꼬리질문에서 다른 프로젝트 수치나 사실을 섞어 말함), **화면 흔들림**(말하는 도중 카드가 덮어씌워짐)입니다.

Rikugan은 확률적 LLM 생성과 결정론적 호스트 가드레일을 명확히 분리해 이 세 가지 실패를 통제합니다.

1. **로컬 MLX/Whisper 제거 → Gemini Native Audio 단일화**: 16kHz PCM16 WAV 오디오를 `gemini-3.6-flash`(`thinkingBudget: 0`)로 직접 전송하며, 사용자 프로젝트에서 자동 추출한 고유명사 어휘 힌트(`vocabulary_hints`)를 주입해 로컬 모델 대비 전문 용어 인식 품질을 높이고 로컬 VRAM 점유를 없앴습니다.
2. **4계층 자가 정리 컨텍스트 하네스 (`L0–L3`)**: 개인 이력서·프로젝트 문서·기업 가이드를 `--context <dir>` 폴더에 넣기만 하면 `L0_profile`, `L1_projects`, `L2_company`, `L3_memory`로 자동 분류합니다. 코드에 개인·회사 정보를 하드코딩하지 않고도 **Active Topic Lock(주제 고정)**과 **Entity Boundary Guard(프로젝트 경계 보호)**를 동적으로 생성하며, 세션이 끝날 때마다 `.rikugan-memory/`에 지식을 축적합니다.
3. **5병렬 구어체 생성 + 무변동(Zero-Churn) 카드 불변성**: `QUICK || YES || NO || ASK || NEXT Q→A` 5개 트랙을 동시 호출해 1초대 오프너와 함께 `B→C→D→R`(비즈니스 가치 → 고객 정렬 → 기술 깊이 → 검증된 결과) 구조의 카드를 고정합니다. 발화 중에는 마이크 `barge_in` 락과 `PIN` 모드로 현재 읽고 있는 카드를 절대 덮어쓰지 않습니다.
4. **OS 레벨 화면공유 비노출 검증**: 네이티브 Swift `NSPanel`에 `sharingType = .none`을 적용하고, 동봉된 `CaptureCheck`(ScreenCaptureKit) 바이너리로 Zoom·Meet·Slack 화면공유 시 비노출 상태를 직접 검증합니다.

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

## 시스템 아키텍처

```mermaid
flowchart LR
    A["Zoom / 시스템 오디오\n(CoreAudio Process Tap)\n+ 로컬 마이크 (하드웨어 AEC)"] --> B["Adaptive VAD\n& Semantic EOT\n(450–680ms)"]
    B --> C["Gemini Native Audio ASR\n(gemini-3.6-flash + 어휘 힌트)"]
    C --> D["4계층 컨텍스트 하네스\nL0 프로필 · L1 프로젝트\nL2 기업/직무 · L3 메모리"]
    C --> E["스트리밍 번역기\n(EN ↔ KO · gemini-3.6-flash)"]
    D --> F["호스트 상태 가드레일\n라운드 감지 · Active Topic Lock\n엔티티 경계 · Repeat Recovery"]
    F --> G["5병렬 답변 엔진\nQUICK || YES || NO || ASK || NEXT Q→A\n(3.6-flash + 선택적 4-neon 정제)"]
    E --> H["네이티브 Swift RikuganHUD\nsharingType = .none\n무변동 PIN/AUTO + Ear-TTS"]
    G --> H
    H --> I[".rikugan-memory/\n매니페스트 + L3 Q&A 누적"]
```

### 런타임 핵심 가드레일

| 계층 | 결정론적 메커니즘 | 차단하는 실패 유형 |
| :--- | :--- | :--- |
| **오디오 캡처** | CoreAudio Process Tap(`us.zoom.xos`) + 하드웨어 AEC + Ear-TTS 에코 필터 | 본인 음성 피드백 루프 및 블루투스 헤드셋 누설 오인식 |
| **주제 고정** | `L0`/`L1` 헤더에서 동적 추출한 `ActiveTopicLock` & `EntityBoundaryGuard` | 꼬리질문이나 재질문 시 다른 프로젝트로 표류하거나 수치 혼용 |
| **면접 단계** | 결정론적 라운드 판별 (`INTRO`, `PROJECT_DEEP_DIVE`, `SYSTEM_DESIGN`, `PLAN_BUILD_REVIEW`, `CUSTOMER_ALIGNMENT`, `WHY_COMPANY`, `REVERSE_QA`) | 리크루터에게 로우레벨 API 질문 등 청중 불일치 답변 |
| **UI 안정성** | Append-Only 카드 불변성 + `PIN` 수동 전환 모드 + 마이크 `barge_in` 락 | 영어로 읽는 도중 화면 텍스트가 바뀌어 발화가 꼬이는 현상 |
| **보안 및 인증** | Google OAuth ADC / macOS Keychain / `.env`; `local/`·`.rikugan-memory/` `.gitignore` 격리 | 소스 코드·커밋 내 API 키 및 개인 이력서 유출 |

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
uv run rikugan context classify --context ./my-interview-context
```

실제 통화 중에도 해당 폴더에 메모를 추가하거나 수정하면 2초 이내에 자동으로 핫 리로드됩니다.

---

## 빠른 시작 (Quickstart)

### 1. 요구 사항
- **macOS 14.2+** (Apple Silicon 권장, CoreAudio Process Tap은 macOS 14.2 이상 지원)
- **Python 3.11+**, [`uv`](https://docs.astral.sh/uv/), **Xcode Command Line Tools**(`swiftc`)
- **Google Gemini 인증** (Google OAuth ADC, macOS Keychain, 또는 `GEMINI_API_KEY`)

### 2. 설치 및 네이티브 Swift 바이너리 빌드

```bash
git clone https://github.com/mangowhoiscloud/rikugan.git
cd rikugan

# Python 의존성 설치
uv sync --extra dev

# 네이티브 Swift 바이너리 빌드 (RikuganAudio, RikuganHUD, CaptureCheck)
bash native/build.sh

# 선택: 독립 실행 앱 /Applications/Rikugan.app 빌드
bash native/build-app.sh
```

ScreenCaptureKit으로 화면공유 비노출 상태를 로컬 검증합니다.

```bash
uv run rikugan check-capture
```

### 3. 인증 설정 (하드코딩 시크릿 없음)

```bash
# 방법 A: 공식 Google OAuth (ADC)
uv run rikugan auth login google --oauth

# 방법 B: macOS Keychain에 Gemini API 키 안전 저장
uv run rikugan auth login google --keychain

# 방법 C: 로컬 환경변수 (.env, gitignored)
export GEMINI_API_KEY="your-key-here"

# 현재 인증 상태 확인 (비밀값 자동 마스킹)
uv run rikugan auth status
```

---

## 사용법

### 1. 로컬 컨텍스트 4계층 자동 분류

```bash
uv run rikugan context classify --context ./my-context
```

### 2. 4라운드 모의면접 리허설 (CLI + 네이티브 HUD)

```bash
uv run rikugan practice \
  --round system-design \
  --context ./my-context \
  --hud \
  --linger 15
```

지원 라운드 프리셋: `intro`, `system-design`, `plan-build`, `conversational`, `all` (`--question "..."`로 직접 질문 주입 가능).

### 3. 실시간 Zoom / 미팅 실행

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

- Google Meet·브라우저 통화·유튜브 등 전체 시스템 음성을 캡처하려면 `--app all`을 사용합니다.
- 한국어 미팅(KO→EN 자막)은 `--asr-lang ko`를 지정합니다.
- `PIN`(수동 전환) 대신 턴마다 자동 카드 전환을 원하면 `--auto-reveal`을 추가합니다.
- 개인 이어폰 발음 가이드(Ear-TTS)를 끄려면 `--no-ear-tts`를 추가합니다.

### 4. WAV 오프라인 리플레이 및 레이턴시 측정

```bash
uv run rikugan replay sample_16k_mono.wav \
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
| `⌃⌥ ↵` | 대기 중인 다음 답변 카드 즉시 표시 (또는 수동 생성) |
| `⌃⌥ N` | `PIN`(수동 확정) ↔ `AUTO`(자동 전환) 모드 토글 |
| `⌃⌥ 0` | `QUICK` 오프너 발음 Ear-TTS 재생 |
| `⌃⌥ 1` | `YES` 답변 발음 Ear-TTS 재생 |
| `⌃⌥ 2` | `NO` 트레이드오프 답변 발음 Ear-TTS 재생 |
| `⌃⌥ 3` | `ASK` 역질문 발음 Ear-TTS 재생 |
| `⌃⌥ 4` | 예상 꼬리질문 사전 답변(`NEXT A`) 발음 Ear-TTS 재생 |
| `⌃⌥ R` | 현재 메인 답변 다시 듣기 |
| `⌃⌥ A` | Ear-TTS 오디오 켜기 / 끄기 |

---

## 테스트 및 검증

```bash
# 전체 단위 테스트 실행 (30개: VAD, 4계층 ContextHarness, Gemini Native Audio ASR, Protocol, Auth)
uv run pytest -v
```

---

## 라이선스

MIT License. 개인 생산성, 면접 준비 및 실시간 다국어 소통 보조를 목적으로 제작되었습니다. 실제 미팅 환경에서는 현지 녹음·동의 규정 및 회의 정책을 준수해 사용하세요.
