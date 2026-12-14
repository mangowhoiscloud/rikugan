import AppKit
import SwiftUI

// Rikugan (六眼) — Smooth-grade Scrollable Conversation + Scrollable SAY Feed HUD
// Features:
//   - Upper scrollable conversation history (Interviewer KO+EN + Candidate ME turns) with smooth auto-scroll
//   - Lower scrollable SAY answer card feed (SAY + Korean 뜻 + STAR Points + ASK) with smooth auto-scroll & ◀/▶ jump
//   - Full multi-line text wrapping everywhere (ZERO "..." truncation)
//   - Two-tier card upgrade (FAST instant card -> in-place NEON ★ refinement without duplicating cards)
//   - Screen-share invisible (sharingType = .none, title = "", hasShadow = false, hosting.sizingOptions = [])

struct ContextBadge: Decodable, Identifiable, Equatable {
    let id: String
    let label: String
    let score: Double?
}

struct TranscriptPayload: Decodable {
    let role: String      // "remote" | "me"
    let speaker: String
    let ko: String
    let en: String
}

struct TranscriptEntry: Identifiable, Equatable {
    let id: Int
    let role: String
    let speaker: String
    let ko: String
    let en: String
}

struct AnswerCard: Identifiable, Equatable {
    let id: Int
    var say: String
    var sayKo: String
    var quick: String
    var quickKo: String
    var recommended: String
    var yes: String
    var yesKo: String
    var no: String
    var noKo: String
    var points: [String]
    var ask: String
    var askKo: String
    var stage: String
    var nextQ: String
    var nextQKo: String
    var nextA: String
    var nextAKo: String
    var tierBadge: String
    var latencyMs: Int?
    var nextHit: Bool = false
}

struct HUDState: Decodable {
    var phase: String?
    var speaker: String?
    var captionKo: String?
    var captionEn: String?
    var appendTranscript: TranscriptPayload?
    var badges: [ContextBadge]?
    var answerSay: String?
    var answerSayKo: String?
    var answerQuick: String?
    var answerQuickKo: String?
    var answerRecommended: String?
    var answerYes: String?
    var answerYesKo: String?
    var answerNo: String?
    var answerNoKo: String?
    var answerPoints: [String]?
    var answerAsk: String?
    var answerAskKo: String?
    var interviewStage: String?
    var answerNextQ: String?
    var answerNextQKo: String?
    var answerNextA: String?
    var answerNextAKo: String?
    var commitCard: Bool?
    var replaceCard: Bool?
    var tierBadge: String?
    var speculative: Bool?
    var bargeInLocked: Bool?
    var latencyMs: Int?
    var modelLabel: String?
    var audioLabel: String?
    var audioActive: Bool?
    var clickThrough: Bool?
    var compact: Bool?
    var translucent: Bool?
    var hidden: Bool?
    var snapshotPath: String?
    var earAudioEnabled: Bool?
    var pullMode: Bool?
    var stagedCount: Int?
    var coachingBanner: String?
    var nextHit: Bool?
    var visionActive: Bool?
    var earTranslateActive: Bool?
}

final class HUDStore: ObservableObject {
    @Published var phase: String = "listening"
    @Published var speaker: String = "Interviewer"
    @Published var liveListeningEn: String = ""
    @Published var transcript: [TranscriptEntry] = []
    @Published var badges: [ContextBadge] = []
    @Published var cards: [AnswerCard] = []
    @Published var selectedCardId: Int? = nil
    @Published var bargeInLocked: Bool = false
    @Published var latencyMs: Int? = nil
    @Published var modelLabel: String = "Rikugan Six Eyes"
    @Published var audioLabel: String = "READY"
    @Published var audioActive: Bool = false
    @Published var clickThrough: Bool = false
    @Published var compact: Bool = false
    @Published var minimized: Bool = false
    @Published var translucent: Bool = false
    @Published var earAudioEnabled: Bool = true
    @Published var pullMode: Bool = true
    @Published var stagedCount: Int = 0
    @Published var interviewStage: String = ""
    @Published var coachingBanner: String = ""
    @Published var visionActive: Bool = false
    @Published var earTranslateActive: Bool = false

    private var nextTranscriptId: Int = 1
    private var nextCardId: Int = 1
    var onAction: (String) -> Void = { _ in }
    var onPanelUpdate: (HUDStore) -> Void = { _ in }

    var selectedCardIndex: Int {
        guard let sel = selectedCardId,
              let idx = cards.firstIndex(where: { $0.id == sel }) else {
            return max(0, cards.count - 1)
        }
        return idx
    }

    func selectPrevCard() {
        guard !cards.isEmpty else { return }
        let idx = max(0, selectedCardIndex - 1)
        selectedCardId = cards[idx].id
    }

    func selectNextCard() {
        guard !cards.isEmpty else { return }
        let idx = min(cards.count - 1, selectedCardIndex + 1)
        selectedCardId = cards[idx].id
    }

    func apply(_ next: HUDState) {
        var panelNeedsSync = false
        if let v = next.phase, v != phase { phase = v }
        if let v = next.speaker, v != speaker { speaker = v }
        if let v = next.captionEn { liveListeningEn = v }
        if let v = next.badges, v != badges { badges = v }
        if let v = next.bargeInLocked, v != bargeInLocked { bargeInLocked = v }
        if let v = next.latencyMs, v != latencyMs { latencyMs = v }
        if let v = next.modelLabel, v != modelLabel { modelLabel = v }
        if let v = next.audioLabel, v != audioLabel { audioLabel = v }
        if let v = next.audioActive, v != audioActive { audioActive = v }
        if let v = next.clickThrough, v != clickThrough { clickThrough = v; panelNeedsSync = true }
        if let v = next.compact, v != compact { compact = v; panelNeedsSync = true }
        if let v = next.translucent, v != translucent { translucent = v }
        if let v = next.earAudioEnabled, v != earAudioEnabled { earAudioEnabled = v }
        if let v = next.pullMode, v != pullMode { pullMode = v }
        if let v = next.stagedCount, v != stagedCount { stagedCount = v }
        if let v = next.interviewStage, !v.isEmpty, v != interviewStage { interviewStage = v }
        if let v = next.coachingBanner, v != coachingBanner { coachingBanner = v }
        if let v = next.visionActive, v != visionActive { visionActive = v }
        if let v = next.earTranslateActive, v != earTranslateActive { earTranslateActive = v }

        if let item = next.appendTranscript, item.role != "me" {
            let entry = TranscriptEntry(
                id: nextTranscriptId,
                role: item.role,
                speaker: item.speaker,
                ko: item.ko,
                en: item.en
            )
            nextTranscriptId += 1
            transcript.append(entry)
            if transcript.count > 40 {
                transcript.removeFirst()
            }
            if item.role == "remote" {
                liveListeningEn = ""
            }
        }

        let incomingPrimary = (next.answerSay?.isEmpty == false) ? next.answerSay : (next.answerYes ?? next.answerQuick)
        if let say = incomingPrimary, !say.isEmpty {
            let rec = (next.answerRecommended ?? "yes").lowercased()
            let yesEn = next.answerYes ?? ""
            let yesKo = next.answerYesKo ?? ""
            let qEn = next.answerQuick ?? ""
            let qKo = next.answerQuickKo ?? ""
            if next.replaceCard == true, !cards.isEmpty {
                // Monotonic append-only immutability: ONLY populate slots that are still empty
                // (e.g. filling YES/NO/ASK beneath an already-pinned QUICK opener). NEVER rewrite
                // text that is already visible on screen while the user is reading it!
                let lastIdx = cards.count - 1
                if cards[lastIdx].quick.isEmpty && !qEn.isEmpty {
                    cards[lastIdx].quick = qEn
                    cards[lastIdx].quickKo = qKo
                }
                if cards[lastIdx].yes.isEmpty && !yesEn.isEmpty {
                    cards[lastIdx].yes = yesEn
                    cards[lastIdx].yesKo = yesKo
                    cards[lastIdx].say = say
                    cards[lastIdx].sayKo = next.answerSayKo ?? cards[lastIdx].sayKo
                    cards[lastIdx].recommended = rec
                    if let tb = next.tierBadge { cards[lastIdx].tierBadge = tb }
                    if let ms = next.latencyMs { cards[lastIdx].latencyMs = ms }
                }
                if cards[lastIdx].no.isEmpty, let v = next.answerNo, !v.isEmpty {
                    cards[lastIdx].no = v
                    cards[lastIdx].noKo = next.answerNoKo ?? ""
                }
                if cards[lastIdx].ask.isEmpty, let v = next.answerAsk, !v.isEmpty {
                    cards[lastIdx].ask = v
                    cards[lastIdx].askKo = next.answerAskKo ?? ""
                }
                if cards[lastIdx].points.isEmpty, let pts = next.answerPoints, !pts.isEmpty {
                    cards[lastIdx].points = pts
                }
                if cards[lastIdx].stage.isEmpty, let st = next.interviewStage, !st.isEmpty {
                    cards[lastIdx].stage = st
                }
                if cards[lastIdx].nextQ.isEmpty, let nq = next.answerNextQ, !nq.isEmpty {
                    cards[lastIdx].nextQ = nq
                    cards[lastIdx].nextQKo = next.answerNextQKo ?? ""
                }
                if cards[lastIdx].nextA.isEmpty, let na = next.answerNextA, !na.isEmpty {
                    cards[lastIdx].nextA = na
                    cards[lastIdx].nextAKo = next.answerNextAKo ?? ""
                }
                // Preserve user's card scroll selection if they are reviewing an earlier card
                if selectedCardId == nil || selectedCardId == cards[lastIdx].id {
                    selectedCardId = cards[lastIdx].id
                }
            } else if next.commitCard == true {
                let card = AnswerCard(
                    id: nextCardId,
                    say: say,
                    sayKo: next.answerSayKo ?? "",
                    quick: qEn,
                    quickKo: qKo,
                    recommended: rec,
                    yes: yesEn,
                    yesKo: yesKo,
                    no: next.answerNo ?? "",
                    noKo: next.answerNoKo ?? "",
                    points: next.answerPoints ?? [],
                    ask: next.answerAsk ?? "",
                    askKo: next.answerAskKo ?? "",
                    stage: next.interviewStage ?? "",
                    nextQ: next.answerNextQ ?? "",
                    nextQKo: next.answerNextQKo ?? "",
                    nextA: next.answerNextA ?? "",
                    nextAKo: next.answerNextAKo ?? "",
                    tierBadge: next.tierBadge ?? "FAST",
                    latencyMs: next.latencyMs,
                    nextHit: next.nextHit ?? false
                )
                nextCardId += 1
                cards.append(card)
                if cards.count > 20 {
                    cards.removeFirst()
                }
                selectedCardId = card.id
            }
        }

        if panelNeedsSync {
            onPanelUpdate(self)
        }
    }
}

final class RikuganPanel: NSPanel {
    override var canBecomeKey: Bool { false }
    override var canBecomeMain: Bool { false }
}

// Native AppKit drag region — works reliably even on .borderless .nonactivatingPanel with ScrollViews
private final class DragNSView: NSView {
    override var mouseDownCanMoveWindow: Bool { true }
    override func mouseDown(with event: NSEvent) {
        window?.performDrag(with: event)
    }
}

private struct WindowDragArea: NSViewRepresentable {
    func makeNSView(context: Context) -> NSView { DragNSView() }
    func updateNSView(_ nsView: NSView, context: Context) {}
}

// Native AppKit bottom-right resize grip — resizes width & height smoothly anchored to top-left
private final class ResizeGripNSView: NSView {
    private var startMouse: NSPoint = .zero
    private var startFrame: NSRect = .zero

    override func resetCursorRects() {
        addCursorRect(bounds, cursor: .crosshair)
    }

    override func mouseDown(with event: NSEvent) {
        guard let win = window else { return }
        startMouse = NSEvent.mouseLocation
        startFrame = win.frame
    }

    override func mouseDragged(with event: NSEvent) {
        guard let win = window else { return }
        let cur = NSEvent.mouseLocation
        let dx = cur.x - startMouse.x
        let dy = cur.y - startMouse.y
        let newW = min(max(startFrame.width + dx, win.minSize.width), win.maxSize.width)
        let newH = min(max(startFrame.height - dy, win.minSize.height), win.maxSize.height)
        let topY = startFrame.maxY
        let nextFrame = NSRect(
            x: startFrame.origin.x,
            y: round(topY - newH),
            width: round(newW),
            height: round(newH)
        )
        win.setFrame(nextFrame, display: true, animate: false)
    }
}

private struct WindowResizeGrip: NSViewRepresentable {
    func makeNSView(context: Context) -> NSView { ResizeGripNSView() }
    func updateNSView(_ nsView: NSView, context: Context) {}
}

private enum SixEyesPalette {
    static let obsidian = Color(red: 0.024, green: 0.039, blue: 0.075)       // #060A13
    static let panelBg = Color(red: 0.043, green: 0.067, blue: 0.125)        // #0B1120
    static let slotBg = Color(red: 0.067, green: 0.102, blue: 0.180)         // #111A2E
    static let cardBg = Color(red: 0.055, green: 0.086, blue: 0.155)         // #0E1627
    static let cyan = Color(red: 0.220, green: 0.741, blue: 0.973)           // #38BDF8
    static let ice = Color(red: 0.729, green: 0.902, blue: 0.992)            // #BAE6FD
    static let violet = Color(red: 0.659, green: 0.333, blue: 0.969)         // #A855F7
    static let violetSoft = Color(red: 0.867, green: 0.839, blue: 0.996)     // #DDD6FE
    static let emerald = Color(red: 0.204, green: 0.827, blue: 0.600)        // #34D399
    static let amber = Color(red: 0.984, green: 0.749, blue: 0.141)          // #FBBF24
    static let muted = Color(red: 0.580, green: 0.639, blue: 0.722)          // #94A3B8
    static let softKo = Color(red: 0.886, green: 0.910, blue: 0.941)         // #E2E8F0
}

struct SixEyesGlyph: View {
    let phase: String
    var ringColor: Color {
        switch phase {
        case "drafting", "speculating": return SixEyesPalette.amber
        case "locked": return SixEyesPalette.emerald
        case "answering", "listening", "harvesting": return SixEyesPalette.cyan
        default: return SixEyesPalette.muted
        }
    }
    var body: some View {
        ZStack {
            Circle()
                .stroke(ringColor.opacity(0.70), lineWidth: 1.5)
                .frame(width: 16, height: 16)
            Circle()
                .fill(ringColor)
                .frame(width: 6, height: 6)
        }
    }
}

private func teleprompterAttributedText(_ text: String, baseColor: Color, isRecommended: Bool) -> AttributedString {
    var attr = AttributedString(text)
    attr.foregroundColor = baseColor
    let ns = text as NSString
    let full = NSRange(location: 0, length: ns.length)
    // Highlight concrete metrics & numbers so eyes lock onto quantitative anchors in <0.3s
    if let metricRe = try? NSRegularExpression(
        pattern: #"(?i)\b\d+(?:\.\d+)?\s*(?:ms|s|x|k|m|gb|mb|tps|qps|rps|%|×|/\d+)?\b|\$\d+(?:\.\d+)?[kmb]?"#,
        options: []
    ) {
        for match in metricRe.matches(in: text, options: [], range: full) {
            if let range = Range(match.range, in: text),
               let lower = AttributedString.Index(range.lowerBound, within: attr),
               let upper = AttributedString.Index(range.upperBound, within: attr) {
                attr[lower..<upper].foregroundColor = isRecommended ? SixEyesPalette.amber : SixEyesPalette.cyan
                attr[lower..<upper].font = .system(size: isRecommended ? 17.5 : 15.5, weight: .bold)
            }
        }
    }
    // Style breathable slash pause markers subtly when present
    var searchStart = text.startIndex
    while let range = text.range(of: " / ", range: searchStart..<text.endIndex) {
        if let lower = AttributedString.Index(range.lowerBound, within: attr),
           let upper = AttributedString.Index(range.upperBound, within: attr) {
            attr[lower..<upper].foregroundColor = SixEyesPalette.cyan.opacity(0.65)
        }
        searchStart = range.upperBound
    }
    return attr
}

struct StanceRowView: View {
    let badge: String
    let subtitle: String
    let accent: Color
    let english: String
    let korean: String
    let isRecommended: Bool
    let isLatest: Bool
    let hotkeyHint: String
    let onSpeak: () -> Void

    var body: some View {
        HStack(alignment: .top, spacing: 8) {
            // Left vertical accent bar (bright when recommended)
            RoundedRectangle(cornerRadius: 2)
                .fill(isRecommended ? accent : accent.opacity(0.32))
                .frame(width: isRecommended ? 3 : 2)
                .padding(.vertical, 2)

            VStack(alignment: .leading, spacing: 3) {
                HStack(spacing: 6) {
                    Text(badge)
                        .font(.system(size: 11, weight: .bold, design: .monospaced))
                        .foregroundStyle(isRecommended ? SixEyesPalette.obsidian : accent)
                        .padding(.horizontal, 7)
                        .padding(.vertical, 1.5)
                        .background(
                            isRecommended ? accent : accent.opacity(0.18),
                            in: RoundedRectangle(cornerRadius: 4, style: .continuous)
                        )

                    Text(subtitle)
                        .font(.system(size: 11, weight: .semibold))
                        .foregroundStyle(accent.opacity(0.92))

                    if isRecommended {
                        Text("★ 추천")
                            .font(.system(size: 10.5, weight: .bold))
                            .foregroundStyle(accent)
                            .padding(.horizontal, 6)
                            .padding(.vertical, 1)
                            .background(accent.opacity(0.16), in: Capsule())
                    }

                    Spacer(minLength: 4)

                    if isLatest {
                        Button(action: onSpeak) {
                            HStack(spacing: 3) {
                                Image(systemName: "speaker.wave.2.fill")
                                    .font(.system(size: 10, weight: .semibold))
                                Text(hotkeyHint)
                                    .font(.system(size: 9.5, weight: .medium, design: .monospaced))
                            }
                            .foregroundStyle(SixEyesPalette.ice.opacity(0.85))
                            .padding(.horizontal, 7)
                            .padding(.vertical, 2)
                            .background(Color.white.opacity(0.08), in: Capsule())
                        }
                        .buttonStyle(.plain)
                        .help("\(badge) 발음 내 귀로 듣기 (\(hotkeyHint))")
                    }
                }

                let primaryColor: Color = isLatest ? (isRecommended ? SixEyesPalette.ice : .white.opacity(0.95)) : SixEyesPalette.softKo.opacity(0.84)
                Text(teleprompterAttributedText(english, baseColor: primaryColor, isRecommended: isRecommended))
                    .font(.system(size: isRecommended ? 17.5 : 15.5, weight: isRecommended ? .semibold : .medium))
                    .lineSpacing(3)
                    .multilineTextAlignment(.leading)
                    .fixedSize(horizontal: false, vertical: true)
                    .frame(maxWidth: .infinity, alignment: .leading)

                if !korean.isEmpty {
                    Text(korean)
                        .font(.system(size: 14, weight: .medium))
                        .foregroundStyle(SixEyesPalette.softKo.opacity(0.88))
                        .lineSpacing(2.5)
                        .multilineTextAlignment(.leading)
                        .fixedSize(horizontal: false, vertical: true)
                        .frame(maxWidth: .infinity, alignment: .leading)
                }
            }
        }
        .padding(.horizontal, 9)
        .padding(.vertical, 5.5)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(
            (isRecommended ? accent.opacity(0.11) : Color.white.opacity(0.035)),
            in: RoundedRectangle(cornerRadius: 8, style: .continuous)
        )
        .overlay(
            RoundedRectangle(cornerRadius: 8, style: .continuous)
                .strokeBorder(isRecommended ? accent.opacity(0.45) : Color.white.opacity(0.07), lineWidth: isRecommended ? 1 : 0.7)
        )
    }
}

struct AnswerCardView: View {
    let card: AnswerCard
    let isLatest: Bool
    let onSpeak: (String) -> Void

    var body: some View {
        VStack(alignment: .leading, spacing: 5.5) {
            // Card meta row: Turn #, FAST vs NEON ★ badge, latency
            HStack(spacing: 6) {
                Text("#\(card.id)")
                    .font(.system(size: 10, weight: .bold, design: .monospaced))
                    .foregroundStyle(isLatest ? SixEyesPalette.cyan : SixEyesPalette.muted)

                Text(card.tierBadge)
                    .font(.system(size: 9.5, weight: .bold, design: .monospaced))
                    .foregroundStyle(card.tierBadge.contains("NEON") ? SixEyesPalette.violetSoft : SixEyesPalette.emerald)
                    .padding(.horizontal, 6)
                    .padding(.vertical, 1.5)
                    .background(
                        (card.tierBadge.contains("NEON") ? SixEyesPalette.violet : SixEyesPalette.emerald).opacity(0.20),
                        in: Capsule()
                    )

                if !card.stage.isEmpty {
                    Text(card.stage)
                        .font(.system(size: 9.5, weight: .bold, design: .monospaced))
                        .foregroundStyle(SixEyesPalette.violetSoft)
                        .padding(.horizontal, 6.5)
                        .padding(.vertical, 1.5)
                        .background(SixEyesPalette.violet.opacity(0.22), in: Capsule())
                        .overlay(Capsule().stroke(SixEyesPalette.violet.opacity(0.48), lineWidth: 0.7))
                }

                if card.nextHit {
                    Text("⚡ NEXT-HIT")
                        .font(.system(size: 9.5, weight: .bold, design: .monospaced))
                        .foregroundStyle(SixEyesPalette.obsidian)
                        .padding(.horizontal, 6.5)
                        .padding(.vertical, 1.5)
                        .background(SixEyesPalette.emerald, in: Capsule())
                }

                if let ms = card.latencyMs {
                    Text("\(ms)ms")
                        .font(.system(size: 9.5, weight: .medium, design: .monospaced))
                        .foregroundStyle(SixEyesPalette.muted)
                }
                Spacer()
            }

            // Stage 1 Pinned Instant Opener (⚡ QUICK — appears first in <0.9s and stays pinned while 3-set snaps in!)
            if !card.quick.isEmpty {
                StanceRowView(
                    badge: "⚡ QUICK",
                    subtitle: "즉시 첫 마디",
                    accent: SixEyesPalette.cyan,
                    english: card.quick,
                    korean: card.quickKo,
                    isRecommended: card.yes.isEmpty,
                    isLatest: isLatest,
                    hotkeyHint: "⌃⌥0",
                    onSpeak: { onSpeak("speak_quick") }
                )
            }

            // 3 Simultaneous Scannable Stance Branches: YES / NO / ASK
            let hasThreeSet = !card.yes.isEmpty || !card.no.isEmpty || !card.ask.isEmpty
            if !hasThreeSet && !card.quick.isEmpty {
                HStack(spacing: 6) {
                    ProgressView()
                        .controlSize(.mini)
                    Text("YES · NO · ASK 최종 3-셋 동시 생성 중...")
                        .font(.system(size: 12, weight: .medium))
                        .foregroundStyle(SixEyesPalette.muted)
                }
                .padding(.vertical, 4)
                .padding(.horizontal, 6)
            }

            let yesText = card.yes.isEmpty ? (card.quick.isEmpty ? card.say : "") : card.yes
            let yesKoText = card.yesKo.isEmpty ? (card.quick.isEmpty ? card.sayKo : "") : card.yesKo
            if !yesText.isEmpty {
                StanceRowView(
                    badge: "YES",
                    subtitle: "긍정 · 강점",
                    accent: SixEyesPalette.emerald,
                    english: yesText,
                    korean: yesKoText,
                    isRecommended: card.recommended == "yes",
                    isLatest: isLatest,
                    hotkeyHint: "⌃⌥1",
                    onSpeak: { onSpeak("speak_yes") }
                )
            }

            if !card.no.isEmpty {
                StanceRowView(
                    badge: "NO",
                    subtitle: "반론 · 한계",
                    accent: SixEyesPalette.amber,
                    english: card.no,
                    korean: card.noKo,
                    isRecommended: card.recommended == "no",
                    isLatest: isLatest,
                    hotkeyHint: "⌃⌥2",
                    onSpeak: { onSpeak("speak_no") }
                )
            }

            if !card.ask.isEmpty {
                StanceRowView(
                    badge: "ASK",
                    subtitle: "역질문",
                    accent: SixEyesPalette.violetSoft,
                    english: card.ask,
                    korean: card.askKo,
                    isRecommended: card.recommended == "ask",
                    isLatest: isLatest,
                    hotkeyHint: "⌃⌥3",
                    onSpeak: { onSpeak("speak_ask") }
                )
            }

            // Compressed STAR proof points
            if !card.points.isEmpty {
                VStack(alignment: .leading, spacing: 4) {
                    ForEach(Array(card.points.prefix(3).enumerated()), id: \.offset) { _, point in
                        HStack(alignment: .top, spacing: 6) {
                            Text("▸")
                                .font(.system(size: 13.5, weight: .bold))
                                .foregroundStyle(SixEyesPalette.cyan)
                            Text(point)
                                .font(.system(size: 14, weight: .regular))
                                .foregroundStyle(.white.opacity(0.90))
                                .lineSpacing(2.5)
                                .multilineTextAlignment(.leading)
                                .fixedSize(horizontal: false, vertical: true)
                                .frame(maxWidth: .infinity, alignment: .leading)
                        }
                    }
                }
                .padding(.leading, 4)
                .padding(.top, 2)
            }

            // Pre-armed Next Follow-Up (NEXT Q -> NEXT A) panel
            if !card.nextQ.isEmpty || !card.nextA.isEmpty {
                VStack(alignment: .leading, spacing: 4) {
                    HStack(spacing: 6) {
                        Text("NEXT Q → A")
                            .font(.system(size: 10, weight: .bold, design: .monospaced))
                            .foregroundStyle(SixEyesPalette.violetSoft)
                            .padding(.horizontal, 6.5)
                            .padding(.vertical, 1.5)
                            .background(SixEyesPalette.violet.opacity(0.26), in: RoundedRectangle(cornerRadius: 4, style: .continuous))
                        Text("예상 꼬리질문 · 사전 답변")
                            .font(.system(size: 10.5, weight: .semibold))
                            .foregroundStyle(SixEyesPalette.violetSoft.opacity(0.88))
                        Spacer(minLength: 4)
                        if isLatest && !card.nextA.isEmpty {
                            Button(action: { onSpeak("speak_next_a") }) {
                                HStack(spacing: 3) {
                                    Image(systemName: "speaker.wave.2.fill")
                                        .font(.system(size: 9.5, weight: .semibold))
                                    Text("⌃⌥4")
                                        .font(.system(size: 9.5, weight: .medium, design: .monospaced))
                                }
                                .foregroundStyle(SixEyesPalette.violetSoft.opacity(0.9))
                                .padding(.horizontal, 7)
                                .padding(.vertical, 2)
                                .background(SixEyesPalette.violet.opacity(0.18), in: Capsule())
                            }
                            .buttonStyle(.plain)
                            .help("예상 꼬리질문 답변(NEXT A) 발음 내 귀로 듣기 (⌃⌥4)")
                        }
                    }

                    if !card.nextQ.isEmpty {
                        HStack(alignment: .top, spacing: 5) {
                            Text("Q:")
                                .font(.system(size: 12, weight: .bold, design: .monospaced))
                                .foregroundStyle(SixEyesPalette.amber)
                            VStack(alignment: .leading, spacing: 1.5) {
                                Text(card.nextQ)
                                    .font(.system(size: 13.5, weight: .semibold))
                                    .foregroundStyle(.white.opacity(0.93))
                                    .fixedSize(horizontal: false, vertical: true)
                                    .frame(maxWidth: .infinity, alignment: .leading)
                                if !card.nextQKo.isEmpty {
                                    Text(card.nextQKo)
                                        .font(.system(size: 12.5, weight: .regular))
                                        .foregroundStyle(SixEyesPalette.muted)
                                        .fixedSize(horizontal: false, vertical: true)
                                        .frame(maxWidth: .infinity, alignment: .leading)
                                }
                            }
                        }
                    }

                    if !card.nextA.isEmpty {
                        HStack(alignment: .top, spacing: 5) {
                            Text("A:")
                                .font(.system(size: 12, weight: .bold, design: .monospaced))
                                .foregroundStyle(SixEyesPalette.emerald)
                            VStack(alignment: .leading, spacing: 1.5) {
                                Text(card.nextA)
                                    .font(.system(size: 14, weight: .semibold))
                                    .foregroundStyle(SixEyesPalette.ice)
                                    .fixedSize(horizontal: false, vertical: true)
                                    .frame(maxWidth: .infinity, alignment: .leading)
                                if !card.nextAKo.isEmpty {
                                    Text(card.nextAKo)
                                        .font(.system(size: 12.5, weight: .medium))
                                        .foregroundStyle(SixEyesPalette.softKo.opacity(0.84))
                                        .fixedSize(horizontal: false, vertical: true)
                                        .frame(maxWidth: .infinity, alignment: .leading)
                                }
                            }
                        }
                    }
                }
                .padding(.horizontal, 9)
                .padding(.vertical, 6)
                .frame(maxWidth: .infinity, alignment: .leading)
                .background(SixEyesPalette.violet.opacity(0.09), in: RoundedRectangle(cornerRadius: 8, style: .continuous))
                .overlay(
                    RoundedRectangle(cornerRadius: 8, style: .continuous)
                        .strokeBorder(SixEyesPalette.violet.opacity(0.36), lineWidth: 0.9)
                )
                .padding(.top, 2)
            }
        }
        .padding(.horizontal, 11)
        .padding(.vertical, 8)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(SixEyesPalette.cardBg.opacity(isLatest ? 0.92 : 0.55), in: RoundedRectangle(cornerRadius: 11, style: .continuous))
        .overlay(
            RoundedRectangle(cornerRadius: 11, style: .continuous)
                .strokeBorder(isLatest ? SixEyesPalette.cyan.opacity(0.55) : Color.white.opacity(0.08), lineWidth: isLatest ? 1.2 : 0.8)
        )
    }
}

struct RikuganHUDView: View {
    @ObservedObject var store: HUDStore

    private var surfaceOpacity: Double {
        store.translucent ? 0.70 : 0.96
    }

    private var borderGradient: LinearGradient {
        LinearGradient(
            colors: [
                SixEyesPalette.cyan.opacity(0.88),
                SixEyesPalette.violet.opacity(0.55),
                SixEyesPalette.ice.opacity(0.45)
            ],
            startPoint: .topLeading,
            endPoint: .bottomTrailing
        )
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            // SLOT 1: Fixed-height Top Bar (26pt) — full native drag bar!
            ZStack {
                WindowDragArea()
                HStack(spacing: 8) {
                    Image(systemName: "line.3.horizontal")
                        .font(.system(size: 10, weight: .semibold))
                        .foregroundStyle(SixEyesPalette.muted.opacity(0.8))
                        .help("드래그해서 창 이동")

                    SixEyesGlyph(phase: store.phase)
                    Text("RIKUGAN")
                        .font(.system(size: 11, weight: .bold, design: .monospaced))
                        .foregroundStyle(SixEyesPalette.ice)
                        .tracking(1.4)

                    Text(store.speaker)
                        .font(.system(size: 11, weight: .semibold))
                        .foregroundStyle(SixEyesPalette.cyan)
                        .lineLimit(1)
                        .padding(.horizontal, 7)
                        .padding(.vertical, 2)
                        .background(SixEyesPalette.cyan.opacity(0.16), in: Capsule())

                    if !store.interviewStage.isEmpty {
                        Text(store.interviewStage)
                            .font(.system(size: 9.5, weight: .bold, design: .monospaced))
                            .foregroundStyle(SixEyesPalette.violetSoft)
                            .lineLimit(1)
                            .padding(.horizontal, 7)
                            .padding(.vertical, 2)
                            .background(SixEyesPalette.violet.opacity(0.22), in: Capsule())
                            .overlay(Capsule().stroke(SixEyesPalette.violet.opacity(0.45), lineWidth: 0.7))
                    }

                    HStack(spacing: 4) {
                        Circle()
                            .fill(store.audioActive ? SixEyesPalette.emerald : SixEyesPalette.muted)
                            .frame(width: 6, height: 6)
                        Text(store.audioLabel)
                            .font(.system(size: 9.5, weight: .bold, design: .monospaced))
                            .foregroundStyle(store.audioActive ? SixEyesPalette.emerald : SixEyesPalette.muted)
                    }
                    .padding(.horizontal, 7)
                    .padding(.vertical, 2)
                    .background(Color.white.opacity(0.06), in: Capsule())

                    if store.visionActive {
                        Text("VISION")
                            .font(.system(size: 9, weight: .bold, design: .monospaced))
                            .foregroundStyle(SixEyesPalette.violetSoft)
                            .padding(.horizontal, 6)
                            .padding(.vertical, 2)
                            .background(SixEyesPalette.violet.opacity(0.22), in: Capsule())
                    }

                    if store.earTranslateActive {
                        Text("EAR-KO")
                            .font(.system(size: 9, weight: .bold, design: .monospaced))
                            .foregroundStyle(SixEyesPalette.cyan)
                            .padding(.horizontal, 6)
                            .padding(.vertical, 2)
                            .background(SixEyesPalette.cyan.opacity(0.18), in: Capsule())
                    }

                    if store.bargeInLocked {
                        Text("SPEAKING · LOCKED")
                            .font(.system(size: 9.5, weight: .bold, design: .monospaced))
                            .foregroundStyle(SixEyesPalette.emerald)
                            .padding(.horizontal, 6)
                            .padding(.vertical, 2)
                            .background(SixEyesPalette.emerald.opacity(0.18), in: Capsule())
                    } else if store.phase == "drafting" {
                        Text("DRAFTING")
                            .font(.system(size: 9.5, weight: .bold, design: .monospaced))
                            .foregroundStyle(SixEyesPalette.amber)
                            .padding(.horizontal, 6)
                            .padding(.vertical, 2)
                            .background(SixEyesPalette.amber.opacity(0.16), in: Capsule())
                    }

                    Spacer(minLength: 4)

                    if !store.clickThrough {
                        Button(action: { store.onAction("trigger_answer") }) {
                            Image(systemName: "bolt.fill")
                                .font(.system(size: 11))
                                .foregroundStyle(SixEyesPalette.cyan)
                        }
                        .buttonStyle(.plain)
                        .help("지금 즉시 새 답변 생성 / 다음 답변 열기 (⌃⌥↵)")

                        Button(action: { store.translucent.toggle() }) {
                            Image(systemName: store.translucent ? "circle.lefthalf.filled" : "circle.fill")
                                .font(.system(size: 11))
                                .foregroundStyle(SixEyesPalette.ice.opacity(0.85))
                        }
                        .buttonStyle(.plain)
                        .help("투명도 전환")

                        Button(action: {
                            store.minimized.toggle()
                            if store.minimized { store.compact = false }
                            store.onPanelUpdate(store)
                        }) {
                            Image(systemName: store.minimized ? "plus.rectangle.fill" : "minus")
                                .font(.system(size: 10, weight: .bold))
                                .foregroundStyle(SixEyesPalette.amber)
                                .frame(width: 20, height: 18)
                                .background(SixEyesPalette.amber.opacity(0.16), in: RoundedRectangle(cornerRadius: 5, style: .continuous))
                        }
                        .buttonStyle(.plain)
                        .help(store.minimized ? "창 다시 펼치기" : "창 내리기 (최소화)")

                        Button(action: { store.onAction("quit") }) {
                            Image(systemName: "xmark")
                                .font(.system(size: 10, weight: .bold))
                                .foregroundStyle(Color(red: 0.98, green: 0.45, blue: 0.45))
                                .frame(width: 20, height: 18)
                                .background(Color.red.opacity(0.18), in: RoundedRectangle(cornerRadius: 5, style: .continuous))
                        }
                        .buttonStyle(.plain)
                        .help("대화 종료 및 앱 닫기")
                    } else {
                        Text("CLICK-THROUGH (⌃⌥T 해제)")
                            .font(.system(size: 9, weight: .bold, design: .monospaced))
                            .foregroundStyle(SixEyesPalette.amber)
                    }
                }
            }
            .frame(height: 26)

            if !store.coachingBanner.isEmpty && !store.minimized {
                HStack(spacing: 6) {
                    Image(systemName: "timer")
                        .font(.system(size: 10.5, weight: .bold))
                        .foregroundStyle(SixEyesPalette.obsidian)
                    Text(store.coachingBanner)
                        .font(.system(size: 11, weight: .bold, design: .monospaced))
                        .foregroundStyle(SixEyesPalette.obsidian)
                        .lineLimit(1)
                    Spacer(minLength: 0)
                }
                .padding(.horizontal, 10)
                .padding(.vertical, 4)
                .background(SixEyesPalette.amber, in: RoundedRectangle(cornerRadius: 7, style: .continuous))
            }

            if store.minimized {
                EmptyView()
            } else if store.compact {
                // Compact mode: concise upper transcript box only
                VStack(alignment: .leading, spacing: 4) {
                    ScrollViewReader { proxy in
                        ScrollView(.vertical, showsIndicators: true) {
                            LazyVStack(alignment: .leading, spacing: 6) {
                                if let last = store.transcript.last {
                                    Text(last.ko.isEmpty ? last.en : last.ko)
                                        .font(.system(size: 14, weight: .semibold))
                                        .foregroundStyle(.white)
                                        .fixedSize(horizontal: false, vertical: true)
                                        .frame(maxWidth: .infinity, alignment: .leading)
                                        .id(last.id)
                                } else {
                                    Text("상대방 영어 발화를 대기 중입니다...")
                                        .font(.system(size: 13, weight: .medium))
                                        .foregroundStyle(SixEyesPalette.muted)
                                }
                            }
                        }
                        .onChange(of: store.transcript.count) {
                            if let last = store.transcript.last {
                                proxy.scrollTo(last.id, anchor: .bottom)
                            }
                        }
                    }
                    if !store.liveListeningEn.isEmpty {
                        Text(store.liveListeningEn)
                            .font(.system(size: 11, weight: .regular, design: .monospaced))
                            .foregroundStyle(SixEyesPalette.cyan.opacity(0.85))
                            .lineLimit(1)
                            .truncationMode(.head)
                    }
                }
                .padding(.horizontal, 12)
                .padding(.vertical, 8)
                .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
                .background(SixEyesPalette.slotBg.opacity(0.75), in: RoundedRectangle(cornerRadius: 11, style: .continuous))
            } else {
                // Expanded mode: 34:66 split so Upper Transcript + Full Card (YES/NO/ASK + NEXT Q->A) fit without scrolling!
                GeometryReader { geo in
                    let badgeH: CGFloat = 22
                    let gapTotal: CGFloat = 16
                    let usableH = max(240, geo.size.height - badgeH - gapTotal)
                    let upperH = max(96, floor(usableH * 0.32))
                    let lowerH = max(140, usableH - upperH)

                    VStack(alignment: .leading, spacing: 8) {
                        // UPPER 50%: Scrollable Conversation History Feed (Interviewer KO+EN + ME)
                        VStack(alignment: .leading, spacing: 4) {
                            ScrollViewReader { proxy in
                                ScrollView(.vertical, showsIndicators: true) {
                                    LazyVStack(alignment: .leading, spacing: 8) {
                                        if store.transcript.isEmpty {
                                            Text("상대방 영어 발화를 대기 중입니다... (창 크기를 늘리면 위·아래가 50:50으로 함께 넓어집니다)")
                                                .font(.system(size: 13.5, weight: .medium))
                                                .foregroundStyle(SixEyesPalette.muted)
                                                .padding(.vertical, 4)
                                        } else {
                                            ForEach(store.transcript) { entry in
                                                VStack(alignment: .leading, spacing: 2.5) {
                                                    HStack(spacing: 5) {
                                                        Text(entry.role == "me" ? "ME" : entry.speaker)
                                                            .font(.system(size: 9.5, weight: .bold, design: .monospaced))
                                                            .foregroundStyle(entry.role == "me" ? SixEyesPalette.emerald : SixEyesPalette.cyan)
                                                        Text("#\(entry.id)")
                                                            .font(.system(size: 9, weight: .medium, design: .monospaced))
                                                            .foregroundStyle(SixEyesPalette.muted.opacity(0.65))
                                                    }
                                                    if !entry.ko.isEmpty {
                                                        Text(entry.ko)
                                                            .font(.system(size: 18, weight: .semibold))
                                                            .foregroundStyle(.white)
                                                            .lineSpacing(4)
                                                            .multilineTextAlignment(.leading)
                                                            .fixedSize(horizontal: false, vertical: true)
                                                            .frame(maxWidth: .infinity, alignment: .leading)
                                                    }
                                                    if !entry.en.isEmpty {
                                                        Text(entry.en)
                                                            .font(.system(size: entry.role == "me" ? 14 : 13.5, weight: entry.role == "me" ? .medium : .regular))
                                                            .foregroundStyle(entry.role == "me" ? SixEyesPalette.emerald.opacity(0.92) : SixEyesPalette.muted)
                                                            .lineSpacing(2.5)
                                                            .multilineTextAlignment(.leading)
                                                            .fixedSize(horizontal: false, vertical: true)
                                                            .frame(maxWidth: .infinity, alignment: .leading)
                                                    }
                                                }
                                                .padding(.horizontal, 9)
                                                .padding(.vertical, 6)
                                                .frame(maxWidth: .infinity, alignment: .leading)
                                                .background(
                                                    (entry.role == "me" ? SixEyesPalette.emerald.opacity(0.08) : Color.white.opacity(0.04)),
                                                    in: RoundedRectangle(cornerRadius: 8, style: .continuous)
                                                )
                                                .id(entry.id)
                                            }
                                        }
                                    }
                                    .padding(.vertical, 4)
                                    .padding(.trailing, 6)
                                }
                                .onChange(of: store.transcript.count) {
                                    if let last = store.transcript.last {
                                        withAnimation(.easeOut(duration: 0.24)) {
                                            proxy.scrollTo(last.id, anchor: .bottom)
                                        }
                                    }
                                }
                            }

                            if !store.liveListeningEn.isEmpty {
                                Text(store.liveListeningEn)
                                    .font(.system(size: 13, weight: .regular, design: .monospaced))
                                    .foregroundStyle(SixEyesPalette.cyan.opacity(0.85))
                                    .lineLimit(1)
                                    .truncationMode(.head)
                                    .frame(maxWidth: .infinity, alignment: .leading)
                            }
                        }
                        .padding(.horizontal, 12)
                        .padding(.vertical, 8)
                        .frame(maxWidth: .infinity, minHeight: upperH, maxHeight: upperH, alignment: .topLeading)
                        .background(SixEyesPalette.slotBg.opacity(0.75), in: RoundedRectangle(cornerRadius: 11, style: .continuous))

                        // MIDDLE: Fixed-height Context Badges Row (22pt)
                        HStack(spacing: 6) {
                            if store.badges.isEmpty {
                                Text("CONTEXT READY · 4-LAYER HARNESS (PROFILE · PROJECTS · COMPANY · MEMORY)")
                                    .font(.system(size: 10, weight: .medium, design: .monospaced))
                                    .foregroundStyle(SixEyesPalette.muted.opacity(0.65))
                            } else {
                                ForEach(store.badges.prefix(3)) { badge in
                                    HStack(spacing: 4) {
                                        Circle()
                                            .fill(SixEyesPalette.emerald)
                                            .frame(width: 5, height: 5)
                                        Text(badge.label)
                                            .font(.system(size: 10, weight: .medium, design: .monospaced))
                                            .foregroundStyle(SixEyesPalette.ice)
                                            .lineLimit(1)
                                    }
                                    .padding(.horizontal, 8)
                                    .padding(.vertical, 2.5)
                                    .background(Color.white.opacity(0.08), in: Capsule())
                                    .overlay(Capsule().stroke(SixEyesPalette.cyan.opacity(0.32), lineWidth: 0.7))
                                }
                            }
                            Spacer(minLength: 0)
                        }
                        .frame(height: badgeH)

                        // LOWER 50%: Scrollable SAY Answer Card Feed
                        ScrollViewReader { proxy in
                            ScrollView(.vertical, showsIndicators: true) {
                                LazyVStack(alignment: .leading, spacing: 10) {
                                    if store.cards.isEmpty {
                                        Text("상대방 질문이 끝나면 자연스러운 구어체 영문 답변과 한국어 뜻이 여기에 표시됩니다.")
                                            .font(.system(size: 13, weight: .regular))
                                            .foregroundStyle(SixEyesPalette.muted.opacity(0.85))
                                            .padding(.vertical, 8)
                                    } else {
                                        ForEach(store.cards) { card in
                                            AnswerCardView(
                                                card: card,
                                                isLatest: card.id == store.cards.last?.id,
                                                onSpeak: { action in store.onAction(action) }
                                            )
                                            .id(card.id)
                                        }
                                    }
                                }
                                .padding(.trailing, 4)
                            }
                            .onChange(of: store.selectedCardId) { _, targetId in
                                if let tid = targetId {
                                    withAnimation(.easeOut(duration: 0.25)) {
                                        proxy.scrollTo(tid, anchor: .top)
                                    }
                                }
                            }
                        }
                        .frame(maxWidth: .infinity, minHeight: lowerH, maxHeight: lowerH, alignment: .topLeading)
                    }
                }
                .frame(maxWidth: .infinity, maxHeight: .infinity)

                // SLOT 5: Clean Bottom Control Bar (Paging + Next + PIN/AUTO + EAR/MUTE + Resize Grip)
                HStack(spacing: 8) {
                    Text(store.modelLabel)
                        .font(.system(size: 9.5, weight: .semibold, design: .monospaced))
                        .foregroundStyle(SixEyesPalette.cyan.opacity(0.75))
                        .lineLimit(1)

                    Spacer(minLength: 6)

                    if !store.clickThrough {
                        // Always-visible NEXT button: disabled muted gray while waiting, bright cyan once a new answer is ready!
                        let nextReady = store.stagedCount > 0
                        Button(action: { store.onAction("reveal_next") }) {
                            HStack(spacing: 4) {
                                Image(systemName: "play.fill")
                                    .font(.system(size: 8.5, weight: .bold))
                                Text(store.stagedCount > 1 ? "NEXT (\(store.stagedCount))" : "NEXT")
                                    .font(.system(size: 9.5, weight: .bold, design: .monospaced))
                            }
                            .foregroundStyle(nextReady ? SixEyesPalette.obsidian : SixEyesPalette.muted.opacity(0.55))
                            .padding(.horizontal, 9)
                            .frame(height: 22)
                            .background(
                                RoundedRectangle(cornerRadius: 6, style: .continuous)
                                    .fill(nextReady ? SixEyesPalette.cyan : Color.white.opacity(0.05))
                            )
                            .overlay(
                                RoundedRectangle(cornerRadius: 6, style: .continuous)
                                    .stroke(nextReady ? SixEyesPalette.ice.opacity(0.85) : Color.white.opacity(0.12), lineWidth: 1)
                            )
                        }
                        .buttonStyle(.plain)
                        .disabled(!nextReady)
                        .help(nextReady ? "새 답변 준비 완료 — 클릭 시 0ms 즉시 전환 + 내 귀 발음 재생 (⌃⌥↵)" : "다음 답변 생성 대기 중")

                        // Tactile AUTO toggle button (lit amber when AUTO ON, muted button when OFF / manual NEXT)
                        let autoOn = !store.pullMode
                        Button(action: {
                            store.pullMode.toggle()
                            store.onAction("toggle_pull_mode")
                        }) {
                            HStack(spacing: 4) {
                                Circle()
                                    .fill(autoOn ? SixEyesPalette.amber : SixEyesPalette.muted.opacity(0.45))
                                    .frame(width: 5.5, height: 5.5)
                                Text("AUTO")
                                    .font(.system(size: 9.5, weight: .bold, design: .monospaced))
                            }
                            .foregroundStyle(autoOn ? SixEyesPalette.amber : SixEyesPalette.muted.opacity(0.8))
                            .padding(.horizontal, 8)
                            .frame(height: 22)
                            .background(
                                RoundedRectangle(cornerRadius: 6, style: .continuous)
                                    .fill(autoOn ? SixEyesPalette.amber.opacity(0.20) : Color.white.opacity(0.06))
                            )
                            .overlay(
                                RoundedRectangle(cornerRadius: 6, style: .continuous)
                                    .stroke(autoOn ? SixEyesPalette.amber.opacity(0.75) : Color.white.opacity(0.16), lineWidth: 1)
                            )
                        }
                        .buttonStyle(.plain)
                        .help(autoOn ? "AUTO 켜짐: 질문마다 자동 전환 (클릭 시 수동 NEXT 모드)" : "AUTO 꺼짐: NEXT 버튼 누를 때만 전환 (클릭 시 자동 전환)")

                        if store.cards.count > 1 {
                            HStack(spacing: 4) {
                                Button(action: { store.selectPrevCard() }) {
                                    Image(systemName: "chevron.left")
                                        .font(.system(size: 9.5, weight: .bold))
                                        .foregroundStyle(store.selectedCardIndex > 0 ? SixEyesPalette.ice : SixEyesPalette.muted.opacity(0.4))
                                }
                                .buttonStyle(.plain)
                                Text("\(store.selectedCardIndex + 1)/\(store.cards.count)")
                                    .font(.system(size: 9.5, weight: .semibold, design: .monospaced))
                                    .foregroundStyle(SixEyesPalette.ice)
                                Button(action: { store.selectNextCard() }) {
                                    Image(systemName: "chevron.right")
                                        .font(.system(size: 9.5, weight: .bold))
                                        .foregroundStyle(store.selectedCardIndex + 1 < store.cards.count ? SixEyesPalette.ice : SixEyesPalette.muted.opacity(0.4))
                                }
                                .buttonStyle(.plain)
                            }
                            .padding(.horizontal, 7)
                            .frame(height: 22)
                            .background(
                                RoundedRectangle(cornerRadius: 6, style: .continuous)
                                    .fill(Color.white.opacity(0.06))
                            )
                            .overlay(
                                RoundedRectangle(cornerRadius: 6, style: .continuous)
                                    .stroke(Color.white.opacity(0.14), lineWidth: 1)
                            )
                        }

                        Button(action: {
                            store.earAudioEnabled.toggle()
                            store.onAction("toggle_ear_audio")
                        }) {
                            HStack(spacing: 3) {
                                Image(systemName: store.earAudioEnabled ? "ear.badge.waveform" : "speaker.slash.fill")
                                    .font(.system(size: 9.5, weight: .semibold))
                                Text(store.earAudioEnabled ? "EAR" : "MUTE")
                                    .font(.system(size: 9.5, weight: .bold, design: .monospaced))
                            }
                            .foregroundStyle(store.earAudioEnabled ? SixEyesPalette.emerald : SixEyesPalette.muted.opacity(0.75))
                            .padding(.horizontal, 7)
                            .frame(height: 22)
                            .background(
                                RoundedRectangle(cornerRadius: 6, style: .continuous)
                                    .fill(store.earAudioEnabled ? SixEyesPalette.emerald.opacity(0.18) : Color.white.opacity(0.06))
                            )
                            .overlay(
                                RoundedRectangle(cornerRadius: 6, style: .continuous)
                                    .stroke(store.earAudioEnabled ? SixEyesPalette.emerald.opacity(0.65) : Color.white.opacity(0.14), lineWidth: 1)
                            )
                        }
                        .buttonStyle(.plain)
                        .help("내 오디오 발음 가이드 켜기/끄기")

                        Button(action: { store.onAction("replay_ear") }) {
                            Image(systemName: "speaker.wave.2.fill")
                                .font(.system(size: 10))
                                .foregroundStyle(SixEyesPalette.ice.opacity(0.85))
                                .frame(width: 22, height: 22)
                                .background(
                                    RoundedRectangle(cornerRadius: 6, style: .continuous)
                                        .fill(Color.white.opacity(0.06))
                                )
                                .overlay(
                                    RoundedRectangle(cornerRadius: 6, style: .continuous)
                                        .stroke(Color.white.opacity(0.14), lineWidth: 1)
                                )
                        }
                        .buttonStyle(.plain)
                        .help("현재 답변 영어 발음 다시 듣기")
                    }

                    ZStack {
                        Image(systemName: "arrow.up.left.and.arrow.down.right")
                            .font(.system(size: 9.5, weight: .bold))
                            .foregroundStyle(SixEyesPalette.cyan.opacity(0.85))
                        WindowResizeGrip()
                    }
                    .frame(width: 20, height: 22)
                    .help("창 크기 조절")
                }
                .frame(height: 24)
            }
        }
        .padding(.horizontal, 16)
        .padding(.vertical, 12)
        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
        .background(
            RoundedRectangle(cornerRadius: 16, style: .continuous)
                .fill(SixEyesPalette.panelBg.opacity(surfaceOpacity))
        )
        .overlay(
            RoundedRectangle(cornerRadius: 16, style: .continuous)
                .strokeBorder(borderGradient, lineWidth: 1.5)
        )
        .onHover { hovering in
            store.onAction(hovering ? "hover_enter" : "hover_leave")
        }
    }
}

private func sendJSON(_ obj: [String: Any]) {
    guard var data = try? JSONSerialization.data(withJSONObject: obj) else { return }
    data.append(10)
    FileHandle.standardOutput.write(data)
}

private func resolveActiveScreen() -> NSScreen? {
    let mouse = NSEvent.mouseLocation
    if let underMouse = NSScreen.screens.first(where: { NSMouseInRect(mouse, $0.frame, false) }) {
        return underMouse
    }
    return NSScreen.main ?? NSScreen.screens.first
}

final class HUDAppDelegate: NSObject, NSApplicationDelegate {
    private var panel: RikuganPanel!
    private let store = HUDStore()
    private var savedExpandedHeight: CGFloat = 780
    private let compactHeight: CGFloat = 146
    private let minimizedHeight: CGFloat = 50
    private var lastMode: String = "expanded"

    func applicationDidFinishLaunching(_ notification: Notification) {
        guard let screen = resolveActiveScreen() else {
            fputs("RikuganHUD: no active screen\n", stderr)
            exit(1)
        }
        let visible = screen.visibleFrame
        let width: CGFloat = min(1040, max(720, visible.width - 60))
        let initialFrame = NSRect(
            x: round(visible.midX - width / 2),
            y: round(visible.maxY - savedExpandedHeight - 16),
            width: width,
            height: savedExpandedHeight
        )

        let p = RikuganPanel(
            contentRect: initialFrame,
            styleMask: [.borderless, .nonactivatingPanel, .resizable],
            backing: .buffered,
            defer: false
        )
        let allowCapture = CommandLine.arguments.contains("--allow-capture")
        p.title = ""
        p.sharingType = allowCapture ? .readOnly : .none
        p.animationBehavior = .none
        p.isOpaque = false
        p.backgroundColor = .clear
        p.hasShadow = false
        p.isFloatingPanel = true
        p.hidesOnDeactivate = false
        p.isMovableByWindowBackground = true
        p.level = .popUpMenu
        p.collectionBehavior = [.canJoinAllSpaces, .fullScreenAuxiliary, .ignoresCycle]
        p.isRestorable = false
        p.minSize = NSSize(width: 560, height: minimizedHeight)
        p.maxSize = NSSize(width: 1440, height: 980)

        if !allowCapture {
            guard p.sharingType == .none else {
                fputs("RikuganHUD: failed to enforce NSWindow.sharingType = .none\n", stderr)
                exit(1)
            }
        }
        self.panel = p

        store.onAction = { action in
            sendJSON(["action": action])
            if action == "quit" { NSApplication.shared.terminate(nil) }
        }
        store.onPanelUpdate = { [weak self] s in
            guard let self, let panel = self.panel else { return }
            panel.ignoresMouseEvents = s.clickThrough
            let nextMode = s.minimized ? "minimized" : (s.compact ? "compact" : "expanded")
            if nextMode != self.lastMode {
                if self.lastMode == "expanded" && panel.frame.height >= 220 {
                    self.savedExpandedHeight = panel.frame.height
                }
                self.lastMode = nextMode
                let targetHeight: CGFloat = switch nextMode {
                case "minimized": self.minimizedHeight
                case "compact": self.compactHeight
                default: self.savedExpandedHeight
                }
                var f = panel.frame
                let top = f.maxY
                f.size.height = targetHeight
                f.origin.y = round(top - targetHeight)
                panel.setFrame(f, display: true, animate: false)
            }
        }

        let hosting = NSHostingView(rootView: RikuganHUDView(store: store))
        if #available(macOS 13.0, *) {
            hosting.sizingOptions = []
        }
        hosting.translatesAutoresizingMaskIntoConstraints = true
        hosting.autoresizingMask = [.width, .height]
        hosting.frame = NSRect(origin: .zero, size: initialFrame.size)
        p.contentView = hosting
        p.setFrame(initialFrame, display: true, animate: false)
        p.orderFrontRegardless()

        let hotkeyMask: NSEvent.ModifierFlags = [.control, .option]
        _ = NSEvent.addGlobalMonitorForEvents(matching: .keyDown) { [weak self] event in
            guard let self else { return }
            let mods = event.modifierFlags.intersection([.command, .option, .control, .shift])
            guard mods == hotkeyMask else { return }
            let chars = event.charactersIgnoringModifiers?.lowercased() ?? ""
            DispatchQueue.main.async {
                if chars == "h" {
                    if self.panel.isVisible { self.panel.orderOut(nil) } else { self.panel.orderFrontRegardless() }
                } else if chars == "t" {
                    self.store.clickThrough.toggle()
                    self.store.onPanelUpdate(self.store)
                } else if chars == "m" {
                    self.store.minimized = false
                    self.store.compact.toggle()
                    self.store.onPanelUpdate(self.store)
                } else if chars == "v" {
                    self.store.earAudioEnabled.toggle()
                    self.store.onAction("toggle_ear_audio")
                } else if chars == "a" {
                    self.store.pullMode.toggle()
                    self.store.onAction("toggle_pull_mode")
                } else if chars == "r" {
                    self.store.onAction("replay_ear")
                } else if chars == "0" {
                    self.store.onAction("speak_quick")
                } else if chars == "1" {
                    self.store.onAction("speak_yes")
                } else if chars == "2" {
                    self.store.onAction("speak_no")
                } else if chars == "3" {
                    self.store.onAction("speak_ask")
                } else if chars == "4" {
                    self.store.onAction("speak_next_a")
                } else if chars == "n" {
                    self.store.onAction("reveal_next")
                } else if chars == "[" {
                    self.store.selectPrevCard()
                } else if chars == "]" {
                    self.store.selectNextCard()
                } else if event.keyCode == 36 {
                    self.store.onAction("trigger_answer")
                }
            }
        }

        sendJSON([
            "event": "ready",
            "sharingType": "none",
            "frame": [
                "x": Int(p.frame.origin.x),
                "y": Int(p.frame.origin.y),
                "w": Int(p.frame.size.width),
                "h": Int(p.frame.size.height),
            ],
        ])

        DispatchQueue.global(qos: .userInteractive).async { [weak self] in
            let decoder = JSONDecoder()
            while let line = readLine() {
                guard let data = line.data(using: .utf8),
                      let next = try? decoder.decode(HUDState.self, from: data) else {
                    continue
                }
                DispatchQueue.main.async {
                    guard let self else { return }
                    if let hide = next.hidden {
                        if hide { self.panel.orderOut(nil) } else { self.panel.orderFrontRegardless() }
                    }
                    self.store.apply(next)
                    if let snapPath = next.snapshotPath, !snapPath.isEmpty {
                        DispatchQueue.main.asyncAfter(deadline: .now() + 0.35) {
                            guard let view = self.panel.contentView else { return }
                            view.layoutSubtreeIfNeeded()
                            let bounds = view.bounds
                            guard let rep = view.bitmapImageRepForCachingDisplay(in: bounds) else { return }
                            view.cacheDisplay(in: bounds, to: rep)
                            if let png = rep.representation(using: .png, properties: [:]) {
                                try? png.write(to: URL(fileURLWithPath: snapPath))
                            }
                        }
                    }
                }
            }
            DispatchQueue.main.async { NSApplication.shared.terminate(nil) }
        }
    }
}

@main
struct RikuganHUDApp {
    static func main() {
        let app = NSApplication.shared
        app.setActivationPolicy(.accessory)
        let delegate = HUDAppDelegate()
        app.delegate = delegate
        app.run()
    }
}
