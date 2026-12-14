import AppKit
import CoreAudio
import Foundation
import SwiftUI

// Rikugan.app — Standalone macOS Interview Copilot

private enum SessionMode: String, CaseIterable, Identifiable {
    case zoomPractice = "AI 모의면접"
    case realMeeting = "실전 면접"
    var id: String { rawValue }

    var subtitle: String {
        switch self {
        case .zoomPractice: return "Zoom 풀듀플렉스 리허설"
        case .realMeeting: return "화면공유 비노출 스텔스 HUD"
        }
    }

    var iconName: String {
        switch self {
        case .zoomPractice: return "waveform.and.mic"
        case .realMeeting: return "eye.slash"
        }
    }
}

private enum PersonaPreset: String, CaseIterable, Identifiable {
    case custom = "Custom Interview · Local"
    case demo = "Demo Interview"
    var id: String { rawValue }

    var shortBadge: String {
        switch self {
        case .custom: return "로컬"
        case .demo: return "데모"
        }
    }

    var interviewerName: String {
        switch self {
        case .custom: return "Interviewer"
        case .demo: return "Demo Interviewer"
        }
    }

    var company: String {
        switch self {
        case .custom: return "Target Company"
        case .demo: return "Demo Company"
        }
    }

    var contextSubdir: String {
        switch self {
        case .custom: return "local/context"
        case .demo: return "local/demo-context"
        }
    }
}

private enum ConnectionPhase {
    case idle
    case starting
    case connectingZoom
    case live
    case error
    case stopped
}

// Muse-inspired calm dark palette (no harsh purple/cyan neon clichés)
private enum MuseTheme {
    static let canvas = Color(red: 0.067, green: 0.071, blue: 0.082)        // #111215 warm obsidian
    static let surface = Color(red: 0.102, green: 0.108, blue: 0.125)       // #1A1B20 matte charcoal
    static let surfaceElev = Color(red: 0.133, green: 0.141, blue: 0.165)   // #22242A elevated card
    static let inputBg = Color(red: 0.078, green: 0.082, blue: 0.098)       // #141519 recessed field
    static let hairline = Color.white.opacity(0.08)
    static let hairlineStrong = Color.white.opacity(0.18)

    static let text = Color(red: 0.953, green: 0.957, blue: 0.969)          // #F3F4F7 crisp off-white
    static let secondary = Color(red: 0.620, green: 0.643, blue: 0.690)     // #9EA4B0 calm slate
    static let tertiary = Color(red: 0.435, green: 0.459, blue: 0.506)      // #6F7581 subtle meta

    static let accent = Color(red: 0.294, green: 0.608, blue: 1.000)        // #4B9BFF accent blue
    static let emerald = Color(red: 0.231, green: 0.808, blue: 0.580)       // #3BCE94 healthy / live
    static let amber = Color(red: 0.961, green: 0.722, blue: 0.255)         // #F5B841 connecting / warn
    static let rose = Color(red: 0.945, green: 0.345, blue: 0.420)          // #F1586B stop / error
}

// MARK: - CoreAudio & Environment Preflight Probe

private struct PreflightStatus {
    var zoomRunning: Bool = false
    var outputDeviceName: String = "확인 중..."
    var outputSampleRate: Int = 0
    var outputMuted: Bool = false
    var egoBrowserAvailable: Bool = false
    var rustBinary: URL?
    var practicePython: URL?
    var engineReady: Bool { rustBinary != nil || practicePython != nil }
}

private enum SystemProbe {
    static func defaultOutputDeviceID() -> AudioObjectID {
        var addr = AudioObjectPropertyAddress(
            mSelector: kAudioHardwarePropertyDefaultOutputDevice,
            mScope: kAudioObjectPropertyScopeGlobal,
            mElement: kAudioObjectPropertyElementMain
        )
        var devID: AudioObjectID = kAudioObjectUnknown
        var size = UInt32(MemoryLayout<AudioObjectID>.size)
        let st = AudioObjectGetPropertyData(AudioObjectID(kAudioObjectSystemObject), &addr, 0, nil, &size, &devID)
        return st == noErr ? devID : kAudioObjectUnknown
    }

    static func deviceName(_ devID: AudioObjectID) -> String {
        guard devID != kAudioObjectUnknown else { return "없음" }
        var addr = AudioObjectPropertyAddress(
            mSelector: kAudioObjectPropertyName,
            mScope: kAudioObjectPropertyScopeGlobal,
            mElement: kAudioObjectPropertyElementMain
        )
        var cfStr: Unmanaged<CFString>?
        var size = UInt32(MemoryLayout<Unmanaged<CFString>?>.size)
        let st = AudioObjectGetPropertyData(devID, &addr, 0, nil, &size, &cfStr)
        guard st == noErr, let s = cfStr?.takeRetainedValue() else { return "Device #\(devID)" }
        return s as String
    }

    static func sampleRate(_ devID: AudioObjectID) -> Int {
        guard devID != kAudioObjectUnknown else { return 0 }
        var addr = AudioObjectPropertyAddress(
            mSelector: kAudioDevicePropertyNominalSampleRate,
            mScope: kAudioObjectPropertyScopeGlobal,
            mElement: kAudioObjectPropertyElementMain
        )
        var rate: Float64 = 0
        var size = UInt32(MemoryLayout<Float64>.size)
        let st = AudioObjectGetPropertyData(devID, &addr, 0, nil, &size, &rate)
        return st == noErr ? Int(rate) : 0
    }

    static func isMuted(_ devID: AudioObjectID) -> Bool {
        guard devID != kAudioObjectUnknown else { return false }
        var addr = AudioObjectPropertyAddress(
            mSelector: kAudioDevicePropertyMute,
            mScope: kAudioDevicePropertyScopeOutput,
            mElement: kAudioObjectPropertyElementMain
        )
        var val: UInt32 = 0
        var size = UInt32(MemoryLayout<UInt32>.size)
        let st = AudioObjectGetPropertyData(devID, &addr, 0, nil, &size, &val)
        return st == noErr && val != 0
    }

    static var bundledCore: URL {
        Bundle.main.bundleURL.appendingPathComponent("Contents/MacOS/rikugan-core")
    }

    static func probe(repoPath: String) -> PreflightStatus {
        let zoomRunning = !NSRunningApplication.runningApplications(withBundleIdentifier: "us.zoom.xos").isEmpty
        let outID = defaultOutputDeviceID()
        let outName = deviceName(outID)
        let sr = sampleRate(outID)
        let muted = isMuted(outID)
        let fm = FileManager.default
        let repo = URL(fileURLWithPath: repoPath, isDirectory: true)
        let rustBinary = [
            bundledCore,
            repo.appendingPathComponent("target/release/rikugan"),
            repo.appendingPathComponent("native/.build/rikugan-core"),
        ].first { fm.isExecutableFile(atPath: $0.path) }

        // Only a legacy development checkout can provide the practice bridge.
        var practicePython: URL?
        if rustBinary == nil {
            let python = repo.appendingPathComponent(".venv/bin/python")
            if fm.isExecutableFile(atPath: python.path) {
                practicePython = python
            }
        }
        let egoPaths = [
            "/usr/local/bin/ego-browser",
            "/opt/homebrew/bin/ego-browser",
            (NSHomeDirectory() as NSString).appendingPathComponent(".local/bin/ego-browser"),
        ]
        let egoOK = egoPaths.contains { fm.isExecutableFile(atPath: $0) }
        return PreflightStatus(
            zoomRunning: zoomRunning,
            outputDeviceName: outName,
            outputSampleRate: sr,
            outputMuted: muted,
            egoBrowserAvailable: egoOK,
            rustBinary: rustBinary,
            practicePython: practicePython
        )
    }
}

// MARK: - Bundled Artwork Loader

private enum BrandArt {
    static func loadImage(resource: String, ext: String, repoPath: String) -> NSImage? {
        if let path = Bundle.main.path(forResource: resource, ofType: ext),
           let img = NSImage(contentsOfFile: path) {
            return img
        }
        let fallback = (repoPath as NSString).appendingPathComponent("assets/\(resource).\(ext)")
        if FileManager.default.fileExists(atPath: fallback), let img = NSImage(contentsOfFile: fallback) {
            return img
        }
        return nil
    }
}

// MARK: - Session Controller

@MainActor
private final class RikuganSessionController: ObservableObject {
    @Published var mode: SessionMode = .realMeeting
    @Published var persona: PersonaPreset = .demo
    @Published var zoomURL: String = ""
    @Published var autoReveal: Bool = false
    @Published var earTTSEnabled: Bool = true
    @Published var allowCapture: Bool = false

    @Published var preflight = PreflightStatus()
    @Published var phase: ConnectionPhase = .idle
    @Published var liveStatusPhrase: String = "Zoom 면접을 함께 시작할 준비가 되었어요"
    @Published var isRunning: Bool = false
    @Published var turnCount: Int = 0
    @Published var bridgeTaps: Int = 0
    @Published var logLines: [String] = []
    @Published var reportPath: String? = nil
    @Published var reportPreview: String = ""
    @Published var showLogs: Bool = false

    let repoPath: String
    let avatarImage: NSImage?
    private var childProcess: Process?
    private var preflightTimer: Timer?
    private var soundTestProc: Process?

    init() {
        let fm = FileManager.default
        let resolvedRepo: String
        if let home = ProcessInfo.processInfo.environment["RIKUGAN_HOME"], !home.isEmpty {
            resolvedRepo = home
        } else if fm.isExecutableFile(atPath: SystemProbe.bundledCore.path) {
            // An installed app needs writable data storage independent of the checkout.
            resolvedRepo = fm.homeDirectoryForCurrentUser
                .appendingPathComponent("Library/Application Support/Rikugan").path
        } else {
            resolvedRepo = fm.homeDirectoryForCurrentUser.appendingPathComponent("workspace/rikugan").path
        }
        self.repoPath = resolvedRepo
        self.avatarImage = BrandArt.loadImage(resource: "rikugan_avatar", ext: "jpg", repoPath: resolvedRepo)

        if let saved = UserDefaults.standard.string(forKey: "rikugan.lastZoomURL") {
            self.zoomURL = saved
        }
        refreshPreflight()
        if practiceAvailable { mode = .zoomPractice }
        preflightTimer = Timer.scheduledTimer(withTimeInterval: 2.5, repeats: true) { [weak self] _ in
            Task { @MainActor in self?.refreshPreflight() }
        }
    }

    var isZoomURLValid: Bool {
        let trimmed = zoomURL.trimmingCharacters(in: .whitespacesAndNewlines)
        guard let url = URL(string: trimmed), let host = url.host?.lowercased() else { return false }
        return host.contains("zoom.us") && trimmed.contains("/j/")
    }

    var practiceAvailable: Bool {
        preflight.practicePython != nil && FileManager.default.isReadableFile(
            atPath: (repoPath as NSString).appendingPathComponent("local/zoom_gemini_live.py")
        )
    }

    var canStart: Bool {
        guard !isRunning, preflight.engineReady else { return false }
        switch mode {
        case .realMeeting: return preflight.rustBinary != nil
        case .zoomPractice: return practiceAvailable && isZoomURLValid
        }
    }

    func refreshPreflight() {
        preflight = SystemProbe.probe(repoPath: repoPath)
        if !isRunning && mode == .zoomPractice && !practiceAvailable { mode = .realMeeting }
    }

    func pasteZoomURLFromClipboard() {
        if let str = NSPasteboard.general.string(forType: .string)?.trimmingCharacters(in: .whitespacesAndNewlines),
           !str.isEmpty {
            zoomURL = str
        }
    }

    func playSoundTest() {
        soundTestProc?.terminate()
        let p = Process()
        p.executableURL = URL(fileURLWithPath: "/usr/bin/say")
        p.arguments = ["-v", "Daniel", "-r", "180", "Rikugan audio check. Ready."]
        try? p.run()
        soundTestProc = p
        appendLog("[AudioTest] 출력 확인 중: \(preflight.outputDeviceName) (\(preflight.outputSampleRate)Hz)")
    }

    func openZoomApp() {
        NSWorkspace.shared.open(URL(fileURLWithPath: "/Applications/zoom.us.app"))
        DispatchQueue.main.asyncAfter(deadline: .now() + 1.2) { [weak self] in
            self?.refreshPreflight()
        }
    }

    func startSession() {
        let selectedMode = mode
        refreshPreflight()
        guard mode == selectedMode, canStart else { return }
        let trimmedURL = zoomURL.trimmingCharacters(in: .whitespacesAndNewlines)
        if !trimmedURL.isEmpty {
            UserDefaults.standard.set(trimmedURL, forKey: "rikugan.lastZoomURL")
        }

        cleanupStrayHelpers()

        logLines.removeAll()
        reportPath = nil
        reportPreview = ""
        turnCount = 0
        bridgeTaps = 0
        isRunning = true
        showLogs = true
        phase = .starting
        liveStatusPhrase = mode == .zoomPractice
            ? "Rikugan HUD와 Zoom 브리지를 깨우는 중이에요..."
            : "스텔스 HUD를 준비하고 있어요..."

        let repo = URL(fileURLWithPath: repoPath, isDirectory: true)
        let contextPath = (repoPath as NSString).appendingPathComponent(persona.contextSubdir)
        let proc = Process()
        proc.currentDirectoryURL = repo

        var env = ProcessInfo.processInfo.environment
        let extraPath = "/opt/homebrew/bin:/usr/local/bin:\(NSHomeDirectory())/.local/bin:/usr/bin:/bin:/usr/sbin:/sbin"
        let helpers = SystemProbe.bundledCore.deletingLastPathComponent().path
        env["PATH"] = "\(helpers):\(repoPath)/native/.build:\(extraPath):" + (env["PATH"] ?? "")

        if mode == .zoomPractice {
            proc.executableURL = preflight.practicePython
            env["PYTHONUNBUFFERED"] = "1"
            var args = [
                (repoPath as NSString).appendingPathComponent("local/zoom_gemini_live.py"),
                "--zoom-url", trimmedURL,
                "--interviewer-name", persona.interviewerName,
                "--company", persona.company,
                "--context-dir", contextPath,
            ]
            if autoReveal { args.append("--auto-reveal") }
            if !earTTSEnabled { args.append("--no-ear-tts") }
            if allowCapture { args.append("--allow-capture") }
            proc.arguments = args
            appendLog("[Launch] AI 모의면접 시작 · \(persona.rawValue) · \(autoReveal ? "AUTO" : "PIN")")
        } else {
            proc.executableURL = preflight.rustBinary
            let keyringPath = ProcessInfo.processInfo.environment["RIKUGAN_KEYRING"] ?? ""
            var args = [
                "run",
                "--source", "both",
                "--backend", "tap",
                "--app", "us.zoom.xos",
                "--context", contextPath,
                "--asr", "gemini-audio",
                "--asr-model", "gemini-3.6-flash",
                "--translate-provider", "gemini",
                "--translate-model", "gemini-3.6-flash",
                "--answer-provider", "gemini",
                "--fast-model", "gemini-3.6-flash",
                "--answer-model", "gemini-4-neon",
                "--speaker", persona.rawValue,
                "--ear-voice", "Daniel",
                "--save-dir", (repoPath as NSString).appendingPathComponent("local/live-sessions"),
                "--hud",
            ]
            if autoReveal { args.append("--auto-reveal") }
            if !earTTSEnabled { args.append("--no-ear-tts") }
            if allowCapture { args.append("--allow-capture") }
            if !keyringPath.isEmpty && FileManager.default.fileExists(atPath: keyringPath) {
                args += ["--keyring", keyringPath]
            }
            proc.arguments = args
            appendLog("[Launch] 실전 면접 스텔스 HUD 시작 · \(persona.rawValue)")
        }

        proc.environment = env
        let pipe = Pipe()
        proc.standardOutput = pipe
        proc.standardError = pipe

        pipe.fileHandleForReading.readabilityHandler = { [weak self] handle in
            let data = handle.availableData
            guard !data.isEmpty, let chunk = String(data: data, encoding: .utf8) else { return }
            let lines = chunk.components(separatedBy: .newlines).filter { !$0.trimmingCharacters(in: .whitespaces).isEmpty }
            Task { @MainActor in
                for line in lines {
                    self?.handleProcessOutputLine(line)
                }
            }
        }

        proc.terminationHandler = { [weak self] p in
            pipe.fileHandleForReading.readabilityHandler = nil
            Task { @MainActor in
                guard let self else { return }
                self.isRunning = false
                self.childProcess = nil
                if self.phase != .error {
                    self.phase = .stopped
                    self.liveStatusPhrase = self.reportPath != nil
                        ? "세션이 끝났어요 · 피드백 리포트가 저장됐어요"
                        : "세션이 안전하게 종료되었어요"
                }
                self.appendLog("[Exit] 종료 완료 (code=\(p.terminationStatus))")
                self.loadReportPreviewIfPresent()
            }
        }

        do {
            if mode == .realMeeting {
                try FileManager.default.createDirectory(
                    at: URL(fileURLWithPath: contextPath, isDirectory: true),
                    withIntermediateDirectories: true
                )
            }
            try proc.run()
            self.childProcess = proc
        } catch {
            isRunning = false
            phase = .error
            liveStatusPhrase = "실행 중 문제가 생겼어요: \(error.localizedDescription)"
            appendLog("[Error] \(error.localizedDescription)")
        }
    }

    func stopSession() {
        guard let proc = childProcess else {
            cleanupStrayHelpers()
            isRunning = false
            phase = .stopped
            return
        }
        liveStatusPhrase = "세션을 정리하고 피드백 리포트를 작성하고 있어요..."
        appendLog("[Stop] 종료 요청 전송 (SIGTERM)...")
        kill(proc.processIdentifier, SIGTERM)

        let pid = proc.processIdentifier
        DispatchQueue.global(qos: .utility).asyncAfter(deadline: .now() + 8.0) {
            if kill(pid, 0) == 0 {
                kill(pid, SIGKILL)
            }
        }
    }

    func openReportFile() {
        guard let p = reportPath else { return }
        NSWorkspace.shared.open(URL(fileURLWithPath: p))
    }

    func revealSessionFolder() {
        if let p = reportPath {
            let folder = (p as NSString).deletingLastPathComponent
            NSWorkspace.shared.open(URL(fileURLWithPath: folder))
        } else {
            let folder = mode == .realMeeting ? "local/live-sessions" : "local/live-sim-sessions"
            let dir = (repoPath as NSString).appendingPathComponent(folder)
            NSWorkspace.shared.open(URL(fileURLWithPath: dir))
        }
    }

    private func cleanupStrayHelpers() {
        for name in ["RikuganHUD", "RikuganAudio"] {
            let p = Process()
            p.executableURL = URL(fileURLWithPath: "/usr/bin/pkill")
            p.arguments = ["-TERM", "-f", name]
            try? p.run()
            p.waitUntilExit()
        }
    }

    private func appendLog(_ line: String) {
        let clean = line.replacingOccurrences(of: "\r", with: "")
        guard !clean.isEmpty else { return }
        if clean.contains("Downloading bytes:") || clean.contains("Reconstructing (") || clean.contains("Fetching ") {
            return
        }
        logLines.append(clean)
        if logLines.count > 160 {
            logLines.removeFirst(logLines.count - 160)
        }
    }

    private func handleProcessOutputLine(_ line: String) {
        appendLog(line)

        if line.contains("[Audio] ready") {
            if mode == .realMeeting {
                phase = .live
                liveStatusPhrase = "스텔스 HUD가 Zoom 대화를 실시간으로 듣고 있어요"
            } else {
                phase = .connectingZoom
                liveStatusPhrase = "Zoom 회의실에 입장하는 중이에요..."
            }
        } else if line.contains("[ZoomBridge ERROR]") || line.contains("오류 - Zoom") {
            phase = .error
            liveStatusPhrase = "Zoom 링크가 만료되었어요 (3,001) · 새 링크를 넣어주세요"
        } else if line.contains("[ZoomBridge] Connected!") {
            if let taps = extractInt(after: "taps=", in: line) { bridgeTaps = taps }
            if !line.contains("오류") {
                phase = .connectingZoom
                liveStatusPhrase = "Zoom에 입장했어요 · \(persona.interviewerName) 음성을 연결 중이에요..."
            }
        } else if line.contains("[GeminiLive] Connected") {
            phase = .live
            liveStatusPhrase = "\(persona.interviewerName)와 실시간으로 대화하고 있어요"
        } else if line.contains("[ZoomBridge stats]") {
            if let taps = extractInt(after: "taps=", in: line) { bridgeTaps = taps }
        } else if line.contains("── Turn #") {
            turnCount += 1
            liveStatusPhrase = "\(persona.interviewerName)의 질문을 정리하고 있어요 · Turn #\(turnCount)"
        } else if line.contains("[FULL_DUPLEX_REPORT]") {
            let path = line.replacingOccurrences(of: "[FULL_DUPLEX_REPORT]", with: "").trimmingCharacters(in: .whitespaces)
            if !path.isEmpty {
                reportPath = path
                loadReportPreviewIfPresent()
            }
        } else if line.contains("Saved session report:") || line.contains("meeting_report.md") {
            if let range = line.range(of: repoPath) {
                let candidate = String(line[range.lowerBound...]).trimmingCharacters(in: .whitespacesAndNewlines)
                if FileManager.default.fileExists(atPath: candidate) {
                    reportPath = candidate
                    loadReportPreviewIfPresent()
                }
            }
        }
    }

    private func loadReportPreviewIfPresent() {
        guard let p = reportPath, let content = try? String(contentsOfFile: p, encoding: .utf8) else { return }
        reportPreview = String(content.prefix(2600))
    }

    private func extractInt(after key: String, in text: String) -> Int? {
        guard let r = text.range(of: key) else { return nil }
        return Int(text[r.upperBound...].prefix { $0.isNumber })
    }
}

// MARK: - Muse-Inspired Calm Native macOS Interface

private struct RikuganLauncherView: View {
    @ObservedObject var ctrl: RikuganSessionController

    var body: some View {
        VStack(spacing: 0) {
            museBrandHeader
            Rectangle().fill(MuseTheme.hairline).frame(height: 1)

            ScrollView {
                VStack(spacing: 14) {
                    preflightStrip
                    modeSelectorRow
                    sessionConfigCard
                    primaryActionRow
                    if ctrl.reportPath != nil && !ctrl.isRunning {
                        reportCard
                    }
                    if ctrl.showLogs {
                        deepDiveLogCard
                    }
                }
                .padding(.horizontal, 20)
                .padding(.top, 16)
                .padding(.bottom, 20)
            }
        }
        .frame(minWidth: 640, minHeight: 500)
        .background(MuseTheme.canvas)
        .preferredColorScheme(.dark)
    }

    // MARK: Layer 1 & 2 — Muse Brand Header (Mascot Avatar + Live Verb Phrase)

    private var museBrandHeader: some View {
        let dotColor: Color = {
            switch ctrl.phase {
            case .live: return MuseTheme.emerald
            case .starting, .connectingZoom: return MuseTheme.amber
            case .error: return MuseTheme.rose
            case .idle, .stopped: return MuseTheme.accent
            }
        }()

        return HStack(spacing: 14) {
            // Circular mascot avatar with Muse-style presence dot (zero double-box clutter)
            ZStack(alignment: .bottomTrailing) {
                Group {
                    if let img = ctrl.avatarImage {
                        Image(nsImage: img)
                            .resizable()
                            .aspectRatio(contentMode: .fill)
                    } else {
                        ZStack {
                            MuseTheme.surfaceElev
                            Text("六")
                                .font(.system(size: 19, weight: .semibold))
                                .foregroundStyle(MuseTheme.text)
                        }
                    }
                }
                .frame(width: 46, height: 46)
                .clipShape(Circle())
                .overlay(Circle().stroke(Color.white.opacity(0.14), lineWidth: 1))

                // Subtle presence dot tucked at bottom-right with canvas cutout ring
                Circle()
                    .fill(dotColor)
                    .frame(width: 11, height: 11)
                    .overlay(Circle().stroke(MuseTheme.canvas, lineWidth: 2.2))
                    .offset(x: 1, y: 1)
            }

            // Editorial two-line hierarchy: Name + live natural-language status phrase
            VStack(alignment: .leading, spacing: 3) {
                HStack(alignment: .firstTextBaseline, spacing: 7) {
                    Text("Rikugan")
                        .font(.system(size: 18, weight: .semibold))
                        .foregroundStyle(MuseTheme.text)
                    Text("六眼")
                        .font(.system(size: 12.5, weight: .medium))
                        .foregroundStyle(MuseTheme.tertiary)
                }

                Text(ctrl.liveStatusPhrase)
                    .font(.system(size: 12.5, weight: .regular))
                    .foregroundStyle(ctrl.phase == .error ? MuseTheme.rose : MuseTheme.secondary)
                    .lineLimit(1)
            }

            Spacer()

            // Minimal right utility action: sound check + subtle turn badge when live
            HStack(spacing: 8) {
                if ctrl.isRunning && ctrl.turnCount > 0 {
                    Text("Turn \(ctrl.turnCount)")
                        .font(.system(size: 11, weight: .medium, design: .monospaced))
                        .foregroundStyle(MuseTheme.emerald)
                        .padding(.horizontal, 9)
                        .padding(.vertical, 5)
                        .background(MuseTheme.emerald.opacity(0.12), in: Capsule())
                }

                Button(action: { ctrl.playSoundTest() }) {
                    HStack(spacing: 5) {
                        Image(systemName: "speaker.wave.2")
                            .font(.system(size: 11, weight: .medium))
                        Text("사운드 체크")
                            .font(.system(size: 11.5, weight: .medium))
                    }
                    .foregroundStyle(MuseTheme.secondary)
                    .padding(.horizontal, 11)
                    .padding(.vertical, 6)
                    .background(MuseTheme.surface, in: Capsule())
                    .overlay(Capsule().stroke(MuseTheme.hairline, lineWidth: 1))
                }
                .buttonStyle(.plain)
                .focusEffectDisabled()
            }
        }
        .padding(.horizontal, 20)
        .padding(.top, 36) // clean clearance under macOS traffic lights
        .padding(.bottom, 14)
        .background(
            // Subtle warm-mist gradient whisper at top (Muse restraint — zero loud neon glow)
            LinearGradient(
                colors: [Color.white.opacity(0.03), Color.clear],
                startPoint: .top,
                endPoint: .bottom
            )
        )
        .ignoresSafeArea(.container, edges: .top)
    }

    // MARK: Calm Environment Status Strip

    private var preflightStrip: some View {
        HStack(spacing: 8) {
            statusTag(
                dot: ctrl.preflight.zoomRunning ? MuseTheme.emerald : MuseTheme.amber,
                text: ctrl.preflight.zoomRunning ? "Zoom 실행 중" : "Zoom 열기"
            )
            .onTapGesture { if !ctrl.preflight.zoomRunning { ctrl.openZoomApp() } }

            statusTag(
                dot: (!ctrl.preflight.outputMuted && ctrl.preflight.outputSampleRate > 0) ? MuseTheme.emerald : MuseTheme.amber,
                text: "\(ctrl.preflight.outputDeviceName) · \(ctrl.preflight.outputSampleRate / 1000)kHz"
            )

            if ctrl.mode == .zoomPractice {
                statusTag(
                    dot: ctrl.isZoomURLValid ? MuseTheme.emerald : MuseTheme.tertiary,
                    text: ctrl.isZoomURLValid ? "Zoom 링크 확인됨" : "Zoom 링크 대기"
                )
            }

            Spacer()
        }
    }

    private func statusTag(dot: Color, text: String) -> some View {
        HStack(spacing: 6) {
            Circle().fill(dot).frame(width: 6, height: 6)
            Text(text)
                .font(.system(size: 11.5, weight: .medium))
                .foregroundStyle(MuseTheme.secondary)
                .lineLimit(1)
        }
        .padding(.horizontal, 10)
        .padding(.vertical, 5)
        .background(MuseTheme.surface, in: Capsule())
        .overlay(Capsule().stroke(MuseTheme.hairline, lineWidth: 1))
    }

    // MARK: Clean Mode Switcher

    private var modeSelectorRow: some View {
        HStack(spacing: 10) {
            ForEach(SessionMode.allCases.filter { $0 == .realMeeting || ctrl.practiceAvailable }) { m in
                let selected = (ctrl.mode == m)
                Button(action: { if !ctrl.isRunning { ctrl.mode = m } }) {
                    HStack(spacing: 11) {
                        ZStack {
                            Circle()
                                .fill(selected ? MuseTheme.accent.opacity(0.16) : Color.white.opacity(0.05))
                                .frame(width: 34, height: 34)
                            Image(systemName: m.iconName)
                                .font(.system(size: 14, weight: .medium))
                                .foregroundStyle(selected ? MuseTheme.accent : MuseTheme.secondary)
                        }
                        VStack(alignment: .leading, spacing: 2) {
                            Text(m.rawValue)
                                .font(.system(size: 13.5, weight: .semibold))
                                .foregroundStyle(selected ? MuseTheme.text : MuseTheme.secondary)
                            Text(m.subtitle)
                                .font(.system(size: 11))
                                .foregroundStyle(MuseTheme.tertiary)
                        }
                        Spacer()
                        if selected {
                            Image(systemName: "checkmark")
                                .font(.system(size: 11.5, weight: .bold))
                                .foregroundStyle(MuseTheme.text)
                        }
                    }
                    .padding(.horizontal, 13)
                    .padding(.vertical, 12)
                    .background(
                        selected ? MuseTheme.surfaceElev : MuseTheme.surface,
                        in: RoundedRectangle(cornerRadius: 14, style: .continuous)
                    )
                    .overlay(
                        RoundedRectangle(cornerRadius: 14, style: .continuous)
                            .stroke(selected ? MuseTheme.hairlineStrong : MuseTheme.hairline, lineWidth: 1)
                    )
                }
                .buttonStyle(.plain)
                .disabled(ctrl.isRunning)
            }
        }
    }

    // MARK: Session Configuration Card

    private var sessionConfigCard: some View {
        VStack(alignment: .leading, spacing: 14) {
            VStack(alignment: .leading, spacing: 7) {
                Text("인터뷰어 · 컨텍스트")
                    .font(.system(size: 11.5, weight: .medium))
                    .foregroundStyle(MuseTheme.tertiary)

                HStack(spacing: 8) {
                    ForEach(PersonaPreset.allCases) { p in
                        let sel = (ctrl.persona == p)
                        Button(action: { if !ctrl.isRunning { ctrl.persona = p } }) {
                            HStack(spacing: 6) {
                                Text(p.rawValue)
                                    .font(.system(size: 12.5, weight: sel ? .semibold : .regular))
                                    .foregroundStyle(sel ? MuseTheme.text : MuseTheme.secondary)
                                Text(p.shortBadge)
                                    .font(.system(size: 10, weight: .medium))
                                    .foregroundStyle(sel ? MuseTheme.accent : MuseTheme.tertiary)
                                    .padding(.horizontal, 6)
                                    .padding(.vertical, 2)
                                    .background(sel ? MuseTheme.accent.opacity(0.14) : Color.white.opacity(0.04), in: Capsule())
                            }
                            .frame(maxWidth: .infinity)
                            .padding(.vertical, 9)
                            .background(
                                sel ? MuseTheme.surfaceElev : MuseTheme.inputBg,
                                in: RoundedRectangle(cornerRadius: 10, style: .continuous)
                            )
                            .overlay(
                                RoundedRectangle(cornerRadius: 10, style: .continuous)
                                    .stroke(sel ? MuseTheme.hairlineStrong : MuseTheme.hairline, lineWidth: 1)
                            )
                        }
                        .buttonStyle(.plain)
                        .disabled(ctrl.isRunning)
                    }
                }
            }

            if ctrl.mode == .zoomPractice {
                VStack(alignment: .leading, spacing: 7) {
                    Text("Zoom 회의 초대 링크")
                        .font(.system(size: 11.5, weight: .medium))
                        .foregroundStyle(MuseTheme.tertiary)

                    HStack(spacing: 8) {
                        HStack(spacing: 8) {
                            Image(systemName: "link")
                                .font(.system(size: 11.5))
                                .foregroundStyle(ctrl.isZoomURLValid ? MuseTheme.emerald : MuseTheme.tertiary)
                            TextField("https://us04web.zoom.us/j/...?pwd=...", text: $ctrl.zoomURL)
                                .textFieldStyle(.plain)
                                .font(.system(size: 12.5, design: .monospaced))
                                .foregroundStyle(MuseTheme.text)
                                .disabled(ctrl.isRunning)
                        }
                        .padding(.horizontal, 12)
                        .padding(.vertical, 9.5)
                        .background(MuseTheme.inputBg, in: RoundedRectangle(cornerRadius: 10, style: .continuous))
                        .overlay(
                            RoundedRectangle(cornerRadius: 10, style: .continuous)
                                .stroke(ctrl.isZoomURLValid ? MuseTheme.emerald.opacity(0.45) : MuseTheme.hairline, lineWidth: 1)
                        )

                        Button(action: { ctrl.pasteZoomURLFromClipboard() }) {
                            Text("붙여넣기")
                                .font(.system(size: 12, weight: .medium))
                                .foregroundStyle(MuseTheme.text)
                                .padding(.horizontal, 13)
                                .padding(.vertical, 9.5)
                                .background(MuseTheme.surfaceElev, in: RoundedRectangle(cornerRadius: 10, style: .continuous))
                                .overlay(RoundedRectangle(cornerRadius: 10, style: .continuous).stroke(MuseTheme.hairline, lineWidth: 1))
                        }
                        .buttonStyle(.plain)
                        .disabled(ctrl.isRunning)
                    }
                }
            }

            Rectangle().fill(MuseTheme.hairline).frame(height: 1)

            HStack(spacing: 20) {
                Toggle("AUTO 자동 전환", isOn: $ctrl.autoReveal)
                    .toggleStyle(.switch)
                    .controlSize(.small)
                    .disabled(ctrl.isRunning)
                Toggle("이어폰 발음", isOn: $ctrl.earTTSEnabled)
                    .toggleStyle(.switch)
                    .controlSize(.small)
                    .disabled(ctrl.isRunning)
                Toggle("녹화 허용", isOn: $ctrl.allowCapture)
                    .toggleStyle(.switch)
                    .controlSize(.small)
                    .disabled(ctrl.isRunning)
                Spacer()
            }
            .font(.system(size: 12, weight: .regular))
            .foregroundStyle(MuseTheme.secondary)
        }
        .padding(16)
        .background(MuseTheme.surface, in: RoundedRectangle(cornerRadius: 16, style: .continuous))
        .overlay(RoundedRectangle(cornerRadius: 16, style: .continuous).stroke(MuseTheme.hairline, lineWidth: 1))
    }

    // MARK: Primary Action Row (Clean High-Craft Editorial CTA)

    private var primaryActionRow: some View {
        HStack(spacing: 10) {
            if !ctrl.isRunning {
                Button(action: { ctrl.startSession() }) {
                    HStack(spacing: 7) {
                        Image(systemName: "play.fill")
                            .font(.system(size: 11.5))
                        Text(ctrl.mode == .zoomPractice ? "Zoom 연결 및 리허설 시작" :
                            (ctrl.preflight.rustBinary == nil ? "Rust 엔진을 먼저 빌드해 주세요" : "실전 스텔스 HUD 시작"))
                            .font(.system(size: 13.5, weight: .semibold))
                    }
                    .foregroundStyle(ctrl.canStart ? MuseTheme.canvas : MuseTheme.tertiary)
                    .frame(maxWidth: .infinity)
                    .padding(.vertical, 12.5)
                    .background(
                        ctrl.canStart ? MuseTheme.text : MuseTheme.surface,
                        in: RoundedRectangle(cornerRadius: 12, style: .continuous)
                    )
                    .overlay(
                        RoundedRectangle(cornerRadius: 12, style: .continuous)
                            .stroke(ctrl.canStart ? Color.clear : MuseTheme.hairline, lineWidth: 1)
                    )
                }
                .buttonStyle(.plain)
                .disabled(!ctrl.canStart)
            } else {
                Button(action: { ctrl.stopSession() }) {
                    HStack(spacing: 7) {
                        Image(systemName: "stop.fill")
                            .font(.system(size: 11.5))
                        Text("세션 종료 및 리포트 생성")
                            .font(.system(size: 13.5, weight: .semibold))
                    }
                    .foregroundStyle(.white)
                    .frame(maxWidth: .infinity)
                    .padding(.vertical, 12.5)
                    .background(MuseTheme.rose, in: RoundedRectangle(cornerRadius: 12, style: .continuous))
                }
                .buttonStyle(.plain)
            }

            // Layer 3 (Deep Dive): Collapsible Logs Toggle
            Button(action: { ctrl.showLogs.toggle() }) {
                HStack(spacing: 5) {
                    Image(systemName: "terminal")
                        .font(.system(size: 11))
                    Text(ctrl.showLogs ? "로그 숨김" : "로그")
                        .font(.system(size: 12, weight: .medium))
                }
                .foregroundStyle(MuseTheme.secondary)
                .padding(.horizontal, 14)
                .padding(.vertical, 12.5)
                .background(MuseTheme.surface, in: RoundedRectangle(cornerRadius: 12, style: .continuous))
                .overlay(RoundedRectangle(cornerRadius: 12, style: .continuous).stroke(MuseTheme.hairline, lineWidth: 1))
            }
            .buttonStyle(.plain)
        }
    }

    // MARK: Session Debrief Card

    private var reportCard: some View {
        VStack(alignment: .leading, spacing: 10) {
            HStack {
                Label("피드백 리포트 준비 완료", systemImage: "doc.text")
                    .font(.system(size: 12.5, weight: .semibold))
                    .foregroundStyle(MuseTheme.emerald)
                Spacer()
                Button("리포트 열기") { ctrl.openReportFile() }
                    .controlSize(.small)
                Button("폴더") { ctrl.revealSessionFolder() }
                    .controlSize(.small)
            }
            if !ctrl.reportPreview.isEmpty {
                ScrollView {
                    Text(ctrl.reportPreview)
                        .font(.system(size: 12))
                        .foregroundStyle(MuseTheme.text.opacity(0.88))
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .textSelection(.enabled)
                }
                .frame(maxHeight: 150)
            }
        }
        .padding(14)
        .background(MuseTheme.surface, in: RoundedRectangle(cornerRadius: 14, style: .continuous))
        .overlay(RoundedRectangle(cornerRadius: 14, style: .continuous).stroke(MuseTheme.emerald.opacity(0.35), lineWidth: 1))
    }

    // MARK: Layer 3 — Deep Dive Telemetry Console

    private var deepDiveLogCard: some View {
        ScrollViewReader { proxy in
            ScrollView {
                LazyVStack(alignment: .leading, spacing: 3) {
                    if ctrl.logLines.isEmpty {
                        Text("실시간 연결 상태와 대화 로그가 여기에 표시됩니다.")
                            .font(.system(size: 11, design: .monospaced))
                            .foregroundStyle(MuseTheme.tertiary)
                    } else {
                        ForEach(Array(ctrl.logLines.enumerated()), id: \.offset) { idx, line in
                            Text(line)
                                .font(.system(size: 10.5, design: .monospaced))
                                .foregroundStyle(logColor(for: line))
                                .frame(maxWidth: .infinity, alignment: .leading)
                                .textSelection(.enabled)
                                .id(idx)
                        }
                    }
                }
                .padding(12)
            }
            .frame(minHeight: 140, maxHeight: 210)
            .background(MuseTheme.inputBg, in: RoundedRectangle(cornerRadius: 12, style: .continuous))
            .overlay(RoundedRectangle(cornerRadius: 12, style: .continuous).stroke(MuseTheme.hairline, lineWidth: 1))
            .onChange(of: ctrl.logLines.count) { _, newCount in
                if newCount > 0 { proxy.scrollTo(newCount - 1, anchor: .bottom) }
            }
        }
    }

    private func logColor(for line: String) -> Color {
        if line.contains("ERROR") || line.contains("실패") || line.contains("오류") { return MuseTheme.rose }
        if line.contains("WARN") { return MuseTheme.amber }
        if line.contains("Connected") || line.contains("[Audio] ready") || line.contains("SAY :") { return MuseTheme.emerald }
        if line.contains("── Turn #") || line.contains("[NEON") { return MuseTheme.accent }
        return MuseTheme.secondary
    }
}

// MARK: - App Delegate & Entrypoint

final class RikuganAppDelegate: NSObject, NSApplicationDelegate {
    private var window: NSWindow?
    private var controller: RikuganSessionController?

    @MainActor
    func applicationDidFinishLaunching(_ notification: Notification) {
        let ctrl = RikuganSessionController()
        self.controller = ctrl

        let root = RikuganLauncherView(ctrl: ctrl)
        let hosting = NSHostingView(rootView: root)
        let win = NSWindow(
            contentRect: NSRect(x: 0, y: 0, width: 660, height: 505),
            styleMask: [.titled, .closable, .miniaturizable, .resizable, .fullSizeContentView],
            backing: .buffered,
            defer: false
        )
        win.title = ""
        win.titleVisibility = .hidden
        win.titlebarAppearsTransparent = true
        win.isMovableByWindowBackground = true
        win.backgroundColor = NSColor(red: 0.067, green: 0.071, blue: 0.082, alpha: 1.0)
        win.contentView = hosting
        win.center()
        win.makeKeyAndOrderFront(nil)
        NSApp.activate(ignoringOtherApps: true)
        self.window = win
    }

    @MainActor
    func applicationWillTerminate(_ notification: Notification) {
        controller?.stopSession()
    }

    func applicationShouldTerminateAfterLastWindowClosed(_ sender: NSApplication) -> Bool {
        true
    }
}

@main
struct RikuganStandaloneAppMain {
    static func main() {
        let app = NSApplication.shared
        app.setActivationPolicy(.regular)
        let delegate = RikuganAppDelegate()
        app.delegate = delegate
        app.run()
    }
}
