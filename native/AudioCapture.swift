import AppKit
import AVFoundation
import CoreAudio
import CoreGraphics
import CoreMedia
import Darwin
import Foundation
import ScreenCaptureKit

// RikuganAudio: production low-latency dual-channel macOS audio capture.
//
// Remote speaker channel (source=0):
//   - Default backend ("tap"): Core Audio Process Tap (AudioHardwareCreateProcessTap, macOS 14.2+),
//     identical to Cluely & Smooth's audiotee architecture. Captures Zoom (us.zoom.xos) speaker audio
//     or full system speaker audio WITHOUT requiring Screen Recording permission, keeping playback unmuted.
//   - Optional fallback backend ("sck"): ScreenCaptureKit audio-only SCStream.
//
// Local microphone channel (source=1):
//   - AVAudioEngine with Apple Voice Processing (hardware AEC) + mid-meeting device switch auto-recovery.
//
// Output framing on stdout: [1-byte tag][4-byte little-endian uint32 length][payload]
//   tag 0: remote 16kHz mono Float32 PCM
//   tag 1: local mic 16kHz mono Float32 PCM
//   tag 4: warning/error UTF-8 message
//   tag 5: status/ready UTF-8 message
//   tag 6: telemetry UTF-8 message (e.g. "rms|-28.4|1")
//   tag 7: opt-in --vision 0.5fps change-diff JPEG keyframe (<=1024px)

private struct CaptureError: LocalizedError {
    let message: String
    var errorDescription: String? { message }
    init(_ message: String) { self.message = message }
}

private final class VisionCaptureController: @unchecked Sendable {
    private let queue = DispatchQueue(label: "rikugan.vision.control", qos: .utility)
    private let bundleID: String?
    private let emitJpeg: @Sendable (Data) -> Void
    private let emitStatus: @Sendable (String) -> Void
    private let emitWarning: @Sendable (String) -> Void
    private var timer: DispatchSourceTimer?
    private var lastThumb: [UInt8]? = nil
    private var inFlight: Bool = false

    init(
        bundleID: String?,
        emitJpeg: @escaping @Sendable (Data) -> Void,
        emitStatus: @escaping @Sendable (String) -> Void,
        emitWarning: @escaping @Sendable (String) -> Void
    ) {
        self.bundleID = bundleID
        self.emitJpeg = emitJpeg
        self.emitStatus = emitStatus
        self.emitWarning = emitWarning
    }

    private func computeLumaThumb(_ cgImage: CGImage) -> [UInt8]? {
        let w = 16
        let h = 16
        var pixels = [UInt8](repeating: 0, count: w * h)
        let colorSpace = CGColorSpaceCreateDeviceGray()
        let ok: Bool = pixels.withUnsafeMutableBytes { rawBuf in
            guard let base = rawBuf.baseAddress,
                  let ctx = CGContext(
                      data: base,
                      width: w,
                      height: h,
                      bitsPerComponent: 8,
                      bytesPerRow: w,
                      space: colorSpace,
                      bitmapInfo: CGImageAlphaInfo.none.rawValue
                  ) else { return false }
            ctx.interpolationQuality = .low
            ctx.draw(cgImage, in: CGRect(x: 0, y: 0, width: w, height: h))
            return true
        }
        return ok ? pixels : nil
    }

    private func thumbDiffRatio(_ a: [UInt8], _ b: [UInt8]) -> Double {
        guard a.count == b.count, !a.isEmpty else { return 1.0 }
        var sum = 0
        for idx in 0..<a.count {
            sum += abs(Int(a[idx]) - Int(b[idx]))
        }
        return Double(sum) / (Double(a.count) * 255.0)
    }

    private func encodeScaledJpeg(_ cgImage: CGImage, maxWidth: Int = 1024) -> Data? {
        let srcW = cgImage.width
        let srcH = cgImage.height
        guard srcW > 0, srcH > 0 else { return nil }
        let scale = srcW > maxWidth ? Double(maxWidth) / Double(srcW) : 1.0
        let dstW = max(1, Int(Double(srcW) * scale))
        let dstH = max(1, Int(Double(srcH) * scale))
        let colorSpace = CGColorSpaceCreateDeviceRGB()
        guard let ctx = CGContext(
            data: nil,
            width: dstW,
            height: dstH,
            bitsPerComponent: 8,
            bytesPerRow: 0,
            space: colorSpace,
            bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue
        ) else { return nil }
        ctx.interpolationQuality = .medium
        ctx.draw(cgImage, in: CGRect(x: 0, y: 0, width: dstW, height: dstH))
        guard let scaled = ctx.makeImage() else { return nil }
        let rep = NSBitmapImageRep(cgImage: scaled)
        return rep.representation(using: .jpeg, properties: [.compressionFactor: NSNumber(value: 0.65)])
    }

    func start() {
        queue.async { [weak self] in
            guard let self, self.timer == nil else { return }
            let t = DispatchSource.makeTimerSource(queue: self.queue)
            t.schedule(deadline: .now() + 1.0, repeating: 2.0)
            t.setEventHandler { [weak self] in
                guard let self, !self.inFlight else { return }
                self.inFlight = true
                Task {
                    defer { self.queue.async { self.inFlight = false } }
                    do {
                        let content = try await SCShareableContent.excludingDesktopWindows(false, onScreenWindowsOnly: true)
                        let filter: SCContentFilter
                        let cfg = SCStreamConfiguration()
                        cfg.showsCursor = false
                        // Fail-closed window scope: when --app <bundleID> is set, ONLY capture that app's
                        // visible window (never fall back to leaking the entire desktop if minimized/closed).
                        if let bid = self.bundleID, !bid.isEmpty {
                            guard let targetWin = content.windows.first(where: {
                                ($0.owningApplication?.bundleIdentifier == bid ||
                                 ($0.owningApplication?.bundleIdentifier.hasPrefix(bid + ".") ?? false)) &&
                                $0.isOnScreen && $0.frame.width >= 320 && $0.frame.height >= 240
                            }) else {
                                return
                            }
                            filter = SCContentFilter(desktopIndependentWindow: targetWin)
                            cfg.width = min(Int(targetWin.frame.width), 1024)
                            cfg.height = max(1, Int(targetWin.frame.height * Double(cfg.width) / max(1.0, targetWin.frame.width)))
                        } else if let display = content.displays.first {
                            filter = SCContentFilter(display: display, excludingWindows: [])
                            cfg.width = min(display.width, 1024)
                            cfg.height = max(1, Int(Double(display.height) * Double(cfg.width) / Double(max(1, display.width))))
                        } else {
                            return
                        }
                        let image = try await SCScreenshotManager.captureImage(contentFilter: filter, configuration: cfg)
                        if let thumb = self.computeLumaThumb(image) {
                            let shouldEmit = self.queue.sync { () -> Bool in
                                if let prev = self.lastThumb, self.thumbDiffRatio(prev, thumb) < 0.05 {
                                    return false
                                }
                                self.lastThumb = thumb
                                return true
                            }
                            if !shouldEmit { return }
                        }
                        if let jpeg = self.encodeScaledJpeg(image, maxWidth: 1024), jpeg.count <= 500_000 {
                            self.emitJpeg(jpeg)
                        }
                    } catch {
                        self.emitWarning("Vision keyframe capture failed: \(error.localizedDescription)")
                    }
                }
            }
            t.resume()
            self.timer = t
            let scope = self.bundleID ?? "display"
            self.emitStatus("vision|enabled|0.5fps|\(scope)")
        }
    }

    func stop() {
        queue.async { [weak self] in
            self?.timer?.cancel()
            self?.timer = nil
            self?.lastThumb = nil
        }
    }
}

private final class DualAudioCapture: NSObject, SCStreamOutput, SCStreamDelegate {
    private let ioQueue = DispatchQueue(label: "rikugan.audio.io", qos: .userInteractive)
    private let writeQueue = DispatchQueue(label: "rikugan.audio.write", qos: .userInteractive)
    private let controlQueue = DispatchQueue(label: "rikugan.audio.control", qos: .utility)
    private let converterLock = NSLock()
    private var scStream: SCStream?
    private var engine: AVAudioEngine?
    private var converters: [UInt8: AVAudioConverter] = [:]
    private var configObserver: NSObjectProtocol?
    private var enableAECFlag: Bool = false
    private var lastMicStartUptime: TimeInterval = 0
    private var recentConfigChanges: [TimeInterval] = []
    private let targetFormat = AVAudioFormat(commonFormat: .pcmFormatFloat32, sampleRate: 16000, channels: 1, interleaved: false)!

    // Core Audio Process Tap resources & hot-swap state (Smooth/AudioTee REA pattern)
    private var tapID: AudioObjectID = kAudioObjectUnknown
    private var aggregateDeviceID: AudioObjectID = kAudioObjectUnknown
    private var ioProcID: AudioDeviceIOProcID?
    private var lastLevelEmit: TimeInterval = 0
    private var tapBundleID: String? = nil
    private var wantTap: Bool = false
    private var wantMic: Bool = false

    // Serialized restart coalescing (Smooth.app pattern: isRestarting + pendingDeviceChange)
    private var isRestartingTap: Bool = false
    private var pendingTapRestart: Bool = false
    private var tapDebounceWork: DispatchWorkItem?
    private var tapRetryCount: Int = 0

    private var isRestartingMic: Bool = false
    private var pendingMicRestart: Bool = false
    private var micDebounceWork: DispatchWorkItem?
    private var micRetryCount: Int = 0

    // Health-check telemetry (Smooth.app healthCheckInterval + Bluetooth HFP zero-stall detection)
    private var lastTapFrameUptime: TimeInterval = 0
    private var lastMicFrameUptime: TimeInterval = 0
    private var micZeroStartUptime: TimeInterval = 0
    private var lastZeroStallRecoveryUptime: TimeInterval = 0
    private var healthTimer: DispatchSourceTimer?
    private var hardwareListenersInstalled: Bool = false
    private var listenerBlocks: [(AudioObjectPropertyAddress, AudioObjectPropertyListenerBlock)] = []
    // Otter SystemAudioCapture pattern: persistent sample-rate listener on active output device (48kHz <-> 16kHz BT HFP)
    private var watchedOutputDeviceID: AudioObjectID = kAudioObjectUnknown
    private var outputRateListenerBlock: AudioObjectPropertyListenerBlock?
    private var signalSources: [DispatchSourceSignal] = []

    // Opt-in --vision 0.5fps ScreenCaptureKit change-diff controller (isolated state)
    private var visionController: VisionCaptureController?

    func emit(_ tag: UInt8, payload: Data) {
        var len = UInt32(payload.count).littleEndian
        var header = Data([tag])
        withUnsafeBytes(of: &len) { header.append(contentsOf: $0) }
        writeQueue.async {
            FileHandle.standardOutput.write(header)
            if !payload.isEmpty {
                FileHandle.standardOutput.write(payload)
            }
        }
    }

    func emitStatus(_ message: String) {
        emit(5, payload: Data(message.utf8))
    }

    func emitWarning(_ message: String) {
        emit(4, payload: Data(message.utf8))
    }

    func emitLevel(rmsDb: Double, active: Bool) {
        let now = ProcessInfo.processInfo.systemUptime
        if now - lastLevelEmit < 0.25 { return }
        lastLevelEmit = now
        let msg = String(format: "rms|%.1f|%d", rmsDb, active ? 1 : 0)
        emit(6, payload: Data(msg.utf8))
    }

    // MARK: - Core Audio Process Lookup Helpers

    private func translatePIDToProcessObject(_ pid: pid_t) -> AudioObjectID? {
        var addr = AudioObjectPropertyAddress(
            mSelector: kAudioHardwarePropertyTranslatePIDToProcessObject,
            mScope: kAudioObjectPropertyScopeGlobal,
            mElement: kAudioObjectPropertyElementMain
        )
        var pidVal = pid
        var objID: AudioObjectID = kAudioObjectUnknown
        var outSize = UInt32(MemoryLayout<AudioObjectID>.size)
        let st = AudioObjectGetPropertyData(
            AudioObjectID(kAudioObjectSystemObject),
            &addr,
            UInt32(MemoryLayout<pid_t>.size),
            &pidVal,
            &outSize,
            &objID
        )
        return (st == noErr && objID != kAudioObjectUnknown) ? objID : nil
    }

    private func allAudioProcessObjects() -> [AudioObjectID] {
        var addr = AudioObjectPropertyAddress(
            mSelector: kAudioHardwarePropertyProcessObjectList,
            mScope: kAudioObjectPropertyScopeGlobal,
            mElement: kAudioObjectPropertyElementMain
        )
        var size: UInt32 = 0
        guard AudioObjectGetPropertyDataSize(AudioObjectID(kAudioObjectSystemObject), &addr, 0, nil, &size) == noErr,
              size > 0 else { return [] }
        let count = Int(size) / MemoryLayout<AudioObjectID>.size
        var list = [AudioObjectID](repeating: kAudioObjectUnknown, count: count)
        guard AudioObjectGetPropertyData(AudioObjectID(kAudioObjectSystemObject), &addr, 0, nil, &size, &list) == noErr else {
            return []
        }
        return list
    }

    private func bundleIDForAudioProcess(_ objID: AudioObjectID) -> String? {
        var addr = AudioObjectPropertyAddress(
            mSelector: kAudioProcessPropertyBundleID,
            mScope: kAudioObjectPropertyScopeGlobal,
            mElement: kAudioObjectPropertyElementMain
        )
        var cfStr: Unmanaged<CFString>?
        var size = UInt32(MemoryLayout<Unmanaged<CFString>?>.size)
        let st = AudioObjectGetPropertyData(objID, &addr, 0, nil, &size, &cfStr)
        guard st == noErr, let str = cfStr?.takeRetainedValue() else { return nil }
        return str as String
    }

    private func findAudioProcessObjects(bundlePrefix: String) -> [AudioObjectID] {
        var matched = Set<AudioObjectID>()
        // 1. Direct CoreAudio process objects matching bundle ID (catches Zoom audio helper child processes too)
        for obj in allAudioProcessObjects() {
            if let bid = bundleIDForAudioProcess(obj),
               bid == bundlePrefix || bid.hasPrefix(bundlePrefix + ".") {
                matched.insert(obj)
            }
        }
        // 2. Fallback via NSRunningApplication PID translation
        for app in NSRunningApplication.runningApplications(withBundleIdentifier: bundlePrefix) {
            if let obj = translatePIDToProcessObject(app.processIdentifier) {
                matched.insert(obj)
            }
        }
        return Array(matched)
    }

    // MARK: - Core Audio Hardware Hot-Swap Listeners & Health Watchdog (Smooth / AudioTee REA)

    private func defaultAudioDeviceID(scope: AudioObjectPropertySelector) -> AudioObjectID {
        var addr = AudioObjectPropertyAddress(
            mSelector: scope,
            mScope: kAudioObjectPropertyScopeGlobal,
            mElement: kAudioObjectPropertyElementMain
        )
        var devID: AudioObjectID = kAudioObjectUnknown
        var size = UInt32(MemoryLayout<AudioObjectID>.size)
        let st = AudioObjectGetPropertyData(AudioObjectID(kAudioObjectSystemObject), &addr, 0, nil, &size, &devID)
        return st == noErr ? devID : kAudioObjectUnknown
    }

    private func deviceName(_ devID: AudioObjectID) -> String {
        guard devID != kAudioObjectUnknown else { return "none" }
        var addr = AudioObjectPropertyAddress(
            mSelector: kAudioObjectPropertyName,
            mScope: kAudioObjectPropertyScopeGlobal,
            mElement: kAudioObjectPropertyElementMain
        )
        var cfStr: Unmanaged<CFString>?
        var size = UInt32(MemoryLayout<Unmanaged<CFString>?>.size)
        let st = AudioObjectGetPropertyData(devID, &addr, 0, nil, &size, &cfStr)
        guard st == noErr, let s = cfStr?.takeRetainedValue() else { return "dev#\(devID)" }
        return s as String
    }

    private func attachOutputSampleRateListener() {
        // Otter SystemAudioCapture pattern: watch active output device nominal sample rate (48kHz A2DP <-> 16kHz HFP)
        if watchedOutputDeviceID != kAudioObjectUnknown, let oldBlock = outputRateListenerBlock {
            var oldAddr = AudioObjectPropertyAddress(
                mSelector: kAudioDevicePropertyNominalSampleRate,
                mScope: kAudioObjectPropertyScopeGlobal,
                mElement: kAudioObjectPropertyElementMain
            )
            AudioObjectRemovePropertyListenerBlock(watchedOutputDeviceID, &oldAddr, controlQueue, oldBlock)
            watchedOutputDeviceID = kAudioObjectUnknown
            outputRateListenerBlock = nil
        }
        let outID = defaultAudioDeviceID(scope: kAudioHardwarePropertyDefaultOutputDevice)
        guard outID != kAudioObjectUnknown else { return }
        var addr = AudioObjectPropertyAddress(
            mSelector: kAudioDevicePropertyNominalSampleRate,
            mScope: kAudioObjectPropertyScopeGlobal,
            mElement: kAudioObjectPropertyElementMain
        )
        let block: AudioObjectPropertyListenerBlock = { [weak self] _, _ in
            guard let self, self.wantTap else { return }
            let name = self.deviceName(outID)
            self.emitWarning("Output sample rate changed on \(name) (BT A2DP<->HFP); rebinding system tap...")
            self.scheduleTapRestart(reason: "output_sample_rate_changed:\(name)", delay: 0.45)
        }
        if AudioObjectAddPropertyListenerBlock(outID, &addr, controlQueue, block) == noErr {
            watchedOutputDeviceID = outID
            outputRateListenerBlock = block
        }
    }

    func installSignalHandlers() {
        // AudioTee pattern: always tear down CoreAudio Process Tap & Aggregate Device cleanly on SIGINT/SIGTERM
        for sig in [SIGINT, SIGTERM] {
            signal(sig, SIG_IGN)
            let src = DispatchSource.makeSignalSource(signal: sig, queue: controlQueue)
            src.setEventHandler { [weak self] in
                guard let self else { exit(0) }
                self.gracefulShutdown()
                exit(0)
            }
            src.resume()
            signalSources.append(src)
        }
    }

    func gracefulShutdown() {
        wantTap = false
        wantMic = false
        tapDebounceWork?.cancel()
        micDebounceWork?.cancel()
        healthTimer?.cancel()
        healthTimer = nil
        visionController?.stop()
        visionController = nil
        if watchedOutputDeviceID != kAudioObjectUnknown, let oldBlock = outputRateListenerBlock {
            var oldAddr = AudioObjectPropertyAddress(
                mSelector: kAudioDevicePropertyNominalSampleRate,
                mScope: kAudioObjectPropertyScopeGlobal,
                mElement: kAudioObjectPropertyElementMain
            )
            AudioObjectRemovePropertyListenerBlock(watchedOutputDeviceID, &oldAddr, controlQueue, oldBlock)
            watchedOutputDeviceID = kAudioObjectUnknown
            outputRateListenerBlock = nil
        }
        for (addr, block) in listenerBlocks {
            var mutableAddr = addr
            AudioObjectRemovePropertyListenerBlock(AudioObjectID(kAudioObjectSystemObject), &mutableAddr, controlQueue, block)
        }
        listenerBlocks.removeAll()
        stopMicOnly()
        cleanupProcessTap()
    }

    func installHardwareListenersAndWatchdog() {
        controlQueue.async { [weak self] in
            guard let self, !self.hardwareListenersInstalled else { return }
            self.hardwareListenersInstalled = true
            self.attachOutputSampleRateListener()

            let selectors: [(AudioObjectPropertySelector, String)] = [
                (kAudioHardwarePropertyDefaultOutputDevice, "default_output"),
                (kAudioHardwarePropertyDefaultInputDevice, "default_input"),
                (kAudioHardwarePropertyDevices, "devices_topology"),
            ]
            for (sel, label) in selectors {
                var addr = AudioObjectPropertyAddress(
                    mSelector: sel,
                    mScope: kAudioObjectPropertyScopeGlobal,
                    mElement: kAudioObjectPropertyElementMain
                )
                let block: AudioObjectPropertyListenerBlock = { [weak self] _, _ in
                    guard let self else { return }
                    let outName = self.deviceName(self.defaultAudioDeviceID(scope: kAudioHardwarePropertyDefaultOutputDevice))
                    let inName = self.deviceName(self.defaultAudioDeviceID(scope: kAudioHardwarePropertyDefaultInputDevice))
                    if sel == kAudioHardwarePropertyDefaultOutputDevice {
                        self.attachOutputSampleRateListener()
                        self.emitWarning("Output device switched (\(outName)); rebinding system tap...")
                        if self.wantTap { self.scheduleTapRestart(reason: "\(label):\(outName)", delay: 0.45) }
                        if self.wantMic { self.scheduleMicRestart(reason: "\(label):\(inName)", delay: 0.65) }
                    } else if sel == kAudioHardwarePropertyDefaultInputDevice {
                        self.emitWarning("Input device switched (\(inName)); rebinding mic...")
                        if self.wantMic { self.scheduleMicRestart(reason: "\(label):\(inName)", delay: 0.45) }
                    } else {
                        // kAudioHardwarePropertyDevices: headset plugged/unplugged/reconnected
                        if self.wantMic && self.engine == nil {
                            self.scheduleMicRestart(reason: "device_reconnected:\(inName)", delay: 0.35)
                        }
                        if self.wantTap && self.aggregateDeviceID == kAudioObjectUnknown {
                            self.scheduleTapRestart(reason: "device_reconnected:\(outName)", delay: 0.35)
                        }
                    }
                }
                let st = AudioObjectAddPropertyListenerBlock(AudioObjectID(kAudioObjectSystemObject), &addr, self.controlQueue, block)
                if st == noErr {
                    self.listenerBlocks.append((addr, block))
                }
            }

            // 2.0s Health Watchdog (Smooth.app pattern: detect orphaned tap IOProc or Bluetooth HFP zero-buffer stall)
            let timer = DispatchSource.makeTimerSource(queue: self.controlQueue)
            timer.schedule(deadline: .now() + 3.0, repeating: 2.0)
            timer.setEventHandler { [weak self] in
                guard let self else { return }
                let now = ProcessInfo.processInfo.systemUptime
                if self.wantTap && !self.isRestartingTap {
                    if self.aggregateDeviceID == kAudioObjectUnknown {
                        self.scheduleTapRestart(reason: "tap_missing_watchdog", delay: 0.2)
                    } else if self.lastTapFrameUptime > 0 && (now - self.lastTapFrameUptime) > 5.0 {
                        self.emitWarning("System tap stalled (>5s without frames); rebuilding tap...")
                        self.scheduleTapRestart(reason: "tap_io_stall", delay: 0.2)
                    }
                }
                if self.wantMic && !self.isRestartingMic {
                    if self.engine == nil || !(self.engine?.isRunning ?? false) {
                        self.scheduleMicRestart(reason: "mic_stopped_watchdog", delay: 0.2)
                    } else if self.lastMicFrameUptime > 0 && (now - self.lastMicFrameUptime) > 5.0 {
                        self.emitWarning("Mic stream stalled (>5s without frames); rebuilding mic...")
                        self.scheduleMicRestart(reason: "mic_io_stall", delay: 0.2)
                    }
                }
            }
            timer.resume()
            self.healthTimer = timer
        }
    }

    func scheduleTapRestart(reason: String, delay: TimeInterval = 0.45) {
        controlQueue.async { [weak self] in
            guard let self, self.wantTap else { return }
            if self.isRestartingTap {
                self.pendingTapRestart = true
                return
            }
            self.tapDebounceWork?.cancel()
            let work = DispatchWorkItem { [weak self] in
                guard let self, self.wantTap else { return }
                self.performTapRestart(reason: reason)
            }
            self.tapDebounceWork = work
            self.controlQueue.asyncAfter(deadline: .now() + delay, execute: work)
        }
    }

    private func performTapRestart(reason: String) {
        guard #available(macOS 14.2, *) else { return }
        if isRestartingTap {
            pendingTapRestart = true
            return
        }
        isRestartingTap = true
        pendingTapRestart = false
        cleanupProcessTap()
        do {
            try startProcessTap(bundleID: tapBundleID)
            tapRetryCount = 0
            emitStatus("tap_rebound|\(reason)")
        } catch {
            tapRetryCount += 1
            let backoff = min(5.0, 0.5 * pow(1.6, Double(min(tapRetryCount, 6))))
            emitWarning("Tap rebind failed (\(reason), attempt \(tapRetryCount)): \(error.localizedDescription); retrying in \(String(format: "%.1f", backoff))s...")
            isRestartingTap = false
            scheduleTapRestart(reason: "retry_\(tapRetryCount)", delay: backoff)
            return
        }
        isRestartingTap = false
        if pendingTapRestart {
            pendingTapRestart = false
            scheduleTapRestart(reason: "coalesced_followup", delay: 0.15)
        }
    }

    func scheduleMicRestart(reason: String, delay: TimeInterval = 0.45) {
        controlQueue.async { [weak self] in
            guard let self, self.wantMic else { return }
            if self.isRestartingMic {
                self.pendingMicRestart = true
                return
            }
            self.micDebounceWork?.cancel()
            let work = DispatchWorkItem { [weak self] in
                guard let self, self.wantMic else { return }
                self.performMicRestart(reason: reason)
            }
            self.micDebounceWork = work
            self.controlQueue.asyncAfter(deadline: .now() + delay, execute: work)
        }
    }

    private func performMicRestart(reason: String) {
        if isRestartingMic {
            pendingMicRestart = true
            return
        }
        isRestartingMic = true
        pendingMicRestart = false
        stopMicOnly()
        do {
            try startMic(enableAEC: enableAECFlag)
            micRetryCount = 0
            emitStatus("mic_rebound|\(reason)")
        } catch {
            micRetryCount += 1
            let backoff = min(5.0, 0.6 * pow(1.6, Double(min(micRetryCount, 6))))
            emitWarning("Mic rebind failed (\(reason), attempt \(micRetryCount)): \(error.localizedDescription); retrying in \(String(format: "%.1f", backoff))s...")
            isRestartingMic = false
            scheduleMicRestart(reason: "retry_\(micRetryCount)", delay: backoff)
            return
        }
        isRestartingMic = false
        if pendingMicRestart {
            pendingMicRestart = false
            scheduleMicRestart(reason: "coalesced_followup", delay: 0.15)
        }
    }

    private func stopMicOnly() {
        if let oldObs = configObserver {
            NotificationCenter.default.removeObserver(oldObs)
            configObserver = nil
        }
        if let eng = engine {
            eng.inputNode.removeTap(onBus: 0)
            eng.stop()
            eng.reset()
        }
        engine = nil
        converterLock.lock()
        converters.removeValue(forKey: 1)
        converterLock.unlock()
    }

    // MARK: - Core Audio Process Tap (macOS 14.2+, Cluely/Smooth audiotee architecture)

    @available(macOS 14.2, *)
    func startProcessTap(bundleID: String?) throws {
        self.tapBundleID = bundleID
        self.wantTap = true
        let tapDesc: CATapDescription
        var resolvedTarget = "system"

        if let bundleID, !bundleID.isEmpty {
            let targets = findAudioProcessObjects(bundlePrefix: bundleID)
            if !targets.isEmpty {
                tapDesc = CATapDescription(monoMixdownOfProcesses: targets)
                resolvedTarget = "\(bundleID) (\(targets.count) proc)"
            } else {
                emitWarning("Application \(bundleID) not running or no audio process yet; tapping global system speaker.")
                let selfObjs = translatePIDToProcessObject(getpid()).map { [$0] } ?? []
                tapDesc = CATapDescription(monoGlobalTapButExcludeProcesses: selfObjs)
                resolvedTarget = "system (fallback)"
            }
        } else {
            let selfObjs = translatePIDToProcessObject(getpid()).map { [$0] } ?? []
            tapDesc = CATapDescription(monoGlobalTapButExcludeProcesses: selfObjs)
            resolvedTarget = "system"
        }

        let tapUUID = UUID()
        tapDesc.name = "RikuganProcessTap"
        tapDesc.uuid = tapUUID
        tapDesc.isPrivate = true
        tapDesc.muteBehavior = .unmuted

        var createdTapID: AudioObjectID = kAudioObjectUnknown
        let tapStatus = AudioHardwareCreateProcessTap(tapDesc, &createdTapID)
        guard tapStatus == noErr, createdTapID != kAudioObjectUnknown else {
            throw CaptureError("AudioHardwareCreateProcessTap failed (OSStatus \(tapStatus)). Grant 'System Audio Recording Only' permission in System Settings > Privacy & Security.")
        }
        self.tapID = createdTapID

        // AudioTee readiness pattern: poll tap stream format with retries while Bluetooth device settles
        var asbd = AudioStreamBasicDescription()
        var fmtStatus: OSStatus = -1
        var fmtAddr = AudioObjectPropertyAddress(
            mSelector: kAudioTapPropertyFormat,
            mScope: kAudioObjectPropertyScopeGlobal,
            mElement: kAudioObjectPropertyElementMain
        )
        for attempt in 0..<8 {
            var asbdSize = UInt32(MemoryLayout<AudioStreamBasicDescription>.size)
            fmtStatus = AudioObjectGetPropertyData(createdTapID, &fmtAddr, 0, nil, &asbdSize, &asbd)
            if fmtStatus == noErr && asbd.mSampleRate > 0 && asbd.mChannelsPerFrame > 0 {
                break
            }
            if attempt < 7 {
                usleep(120_000) // 120ms settle wait (AudioTee readiness retry)
            }
        }
        guard fmtStatus == noErr, asbd.mSampleRate > 0, let tapFormat = AVAudioFormat(streamDescription: &asbd) else {
            cleanupProcessTap()
            throw CaptureError("Failed to read tap audio format after retries (OSStatus \(fmtStatus), sr=\(asbd.mSampleRate)).")
        }
        guard let converter = AVAudioConverter(from: tapFormat, to: targetFormat) else {
            cleanupProcessTap()
            throw CaptureError("Failed to create AVAudioConverter for tap format \(tapFormat).")
        }
        converterLock.lock()
        self.converters[0] = converter
        converterLock.unlock()

        // Create private aggregate device bound to the process tap
        let aggUID = "app.rikugan.tap.\(tapUUID.uuidString)"
        let tapEntry: [String: Any] = [
            kAudioSubTapUIDKey as String: tapUUID.uuidString,
            kAudioSubTapDriftCompensationKey as String: true,
        ]
        let aggDesc: [String: Any] = [
            kAudioAggregateDeviceNameKey as String: "RikuganTapDevice",
            kAudioAggregateDeviceUIDKey as String: aggUID,
            kAudioAggregateDeviceIsPrivateKey as String: true,
            kAudioAggregateDeviceTapAutoStartKey as String: true,
            kAudioAggregateDeviceTapListKey as String: [tapEntry],
        ]

        var aggID: AudioObjectID = kAudioObjectUnknown
        let aggStatus = AudioHardwareCreateAggregateDevice(aggDesc as CFDictionary, &aggID)
        guard aggStatus == noErr, aggID != kAudioObjectUnknown else {
            cleanupProcessTap()
            throw CaptureError("AudioHardwareCreateAggregateDevice failed (OSStatus \(aggStatus)).")
        }
        self.aggregateDeviceID = aggID

        // Attach IOProc block to pull tapped PCM frames at hardware cadence (~10-20ms)
        var procID: AudioDeviceIOProcID?
        let ioStatus = AudioDeviceCreateIOProcIDWithBlock(&procID, aggID, ioQueue) { [weak self] _, inInputData, _, _, _ in
            guard let self else { return }
            self.lastTapFrameUptime = ProcessInfo.processInfo.systemUptime
            let bufList = UnsafeMutableAudioBufferListPointer(UnsafeMutablePointer(mutating: inInputData))
            guard let firstBuf = bufList.first, firstBuf.mDataByteSize > 0, firstBuf.mData != nil else { return }

            let bytesPerFrame = max(1, Int(tapFormat.streamDescription.pointee.mBytesPerFrame))
            let frameCount = AVAudioFrameCount(Int(firstBuf.mDataByteSize) / bytesPerFrame)
            guard frameCount > 0,
                  let pcm = AVAudioPCMBuffer(pcmFormat: tapFormat, frameCapacity: frameCount) else { return }
            pcm.frameLength = frameCount
            let dstList = UnsafeMutableAudioBufferListPointer(pcm.mutableAudioBufferList)
            for idx in 0..<min(bufList.count, dstList.count) {
                if let src = bufList[idx].mData, let dst = dstList[idx].mData {
                    let n = min(Int(bufList[idx].mDataByteSize), Int(dstList[idx].mDataByteSize))
                    memcpy(dst, src, n)
                }
            }
            self.convertAndEmit(buffer: pcm, source: 0)
        }
        guard ioStatus == noErr, let procID else {
            cleanupProcessTap()
            throw CaptureError("AudioDeviceCreateIOProcIDWithBlock failed (OSStatus \(ioStatus)).")
        }
        self.ioProcID = procID

        let startStatus = AudioDeviceStart(aggID, procID)
        guard startStatus == noErr else {
            cleanupProcessTap()
            throw CaptureError("AudioDeviceStart failed (OSStatus \(startStatus)).")
        }
        self.lastTapFrameUptime = ProcessInfo.processInfo.systemUptime
        emitStatus("tap|\(resolvedTarget)|sr=\(Int(tapFormat.sampleRate))")
    }

    func cleanupProcessTap() {
        if let procID = ioProcID, aggregateDeviceID != kAudioObjectUnknown {
            AudioDeviceStop(aggregateDeviceID, procID)
            AudioDeviceDestroyIOProcID(aggregateDeviceID, procID)
            ioProcID = nil
        }
        if aggregateDeviceID != kAudioObjectUnknown {
            AudioHardwareDestroyAggregateDevice(aggregateDeviceID)
            aggregateDeviceID = kAudioObjectUnknown
        }
        if #available(macOS 14.2, *), tapID != kAudioObjectUnknown {
            AudioHardwareDestroyProcessTap(tapID)
            tapID = kAudioObjectUnknown
        }
    }

    // MARK: - Optional ScreenCaptureKit Fallback (--backend sck)

    @MainActor
    func startSystemSCK(bundleID: String?) async throws {
        let content = try await SCShareableContent.excludingDesktopWindows(false, onScreenWindowsOnly: false)
        guard let display = content.displays.first else {
            throw CaptureError("No active display found for ScreenCaptureKit audio capture.")
        }

        let filter: SCContentFilter
        var resolvedTarget = "system"
        if let bundleID, !bundleID.isEmpty {
            let matched = content.applications.filter {
                $0.bundleIdentifier == bundleID || $0.bundleIdentifier.hasPrefix(bundleID + ".")
            }
            if !matched.isEmpty {
                filter = SCContentFilter(display: display, including: matched, exceptingWindows: [])
                resolvedTarget = bundleID
            } else {
                emitWarning("Application \(bundleID) not running; falling back to system audio.")
                filter = SCContentFilter(display: display, excludingWindows: [])
            }
        } else {
            filter = SCContentFilter(display: display, excludingWindows: [])
        }

        let config = SCStreamConfiguration()
        config.capturesAudio = true
        config.excludesCurrentProcessAudio = true
        config.channelCount = 1
        config.sampleRate = 16000

        let sc = SCStream(filter: filter, configuration: config, delegate: self)
        try sc.addStreamOutput(self, type: .audio, sampleHandlerQueue: ioQueue)
        try await sc.startCapture()
        self.scStream = sc
        emitStatus("sck|\(resolvedTarget)")
    }

    // MARK: - Local Microphone (AVAudioEngine + Hardware AEC + Hot-Swap Recovery)

    func startMic(enableAEC: Bool) throws {
        self.wantMic = true
        self.enableAECFlag = enableAEC
        var auth = AVCaptureDevice.authorizationStatus(for: .audio)
        if auth == .notDetermined {
            let sem = DispatchSemaphore(value: 0)
            AVCaptureDevice.requestAccess(for: .audio) { _ in sem.signal() }
            _ = sem.wait(timeout: .now() + 20)
            auth = AVCaptureDevice.authorizationStatus(for: .audio)
        }
        guard auth == .authorized else {
            throw CaptureError("Microphone permission not granted. Allow Microphone access in System Settings > Privacy & Security > Microphone.")
        }
        let audioEngine = AVAudioEngine()
        let inputNode = audioEngine.inputNode
        if enableAEC {
            do {
                try inputNode.setVoiceProcessingEnabled(true)
            } catch {
                emitWarning("Hardware AEC unavailable: \(error.localizedDescription)")
            }
        }
        let hwFormat = inputNode.outputFormat(forBus: 0)
        guard hwFormat.sampleRate > 0, hwFormat.channelCount > 0 else {
            throw CaptureError("No active microphone input format (headset transitioning).")
        }
        guard let converter = AVAudioConverter(from: hwFormat, to: targetFormat) else {
            throw CaptureError("Could not build microphone resampler.")
        }
        converterLock.lock()
        converters[1] = converter
        converterLock.unlock()

        inputNode.installTap(onBus: 0, bufferSize: 1024, format: hwFormat) { [weak self] buffer, _ in
            guard let self else { return }
            self.lastMicFrameUptime = ProcessInfo.processInfo.systemUptime
            self.convertAndEmit(buffer: buffer, source: 1)
        }
        self.lastMicStartUptime = ProcessInfo.processInfo.systemUptime
        self.lastMicFrameUptime = self.lastMicStartUptime
        self.micZeroStartUptime = 0
        audioEngine.prepare()
        try audioEngine.start()
        self.engine = audioEngine
        if let oldObs = configObserver { NotificationCenter.default.removeObserver(oldObs) }
        configObserver = NotificationCenter.default.addObserver(
            forName: .AVAudioEngineConfigurationChange,
            object: audioEngine,
            queue: nil
        ) { [weak self] _ in
            guard let self else { return }
            let now = ProcessInfo.processInfo.systemUptime
            // Ignore self-triggered Bluetooth profile change immediately after startMic
            if now - self.lastMicStartUptime < 1.2 { return }
            self.recentConfigChanges = self.recentConfigChanges.filter { now - $0 < 10.0 }
            self.recentConfigChanges.append(now)
            if self.recentConfigChanges.count >= 2 && self.enableAECFlag {
                self.enableAECFlag = false
                self.emitWarning("Bluetooth/audio reconfiguration loop detected; disabling hardware AEC for stable headset audio.")
            } else {
                self.emitWarning("Audio engine config changed; scheduling serialized mic rebind...")
            }
            self.scheduleMicRestart(reason: "engine_config_change", delay: 0.45)
        }
        let devLabel = deviceName(defaultAudioDeviceID(scope: kAudioHardwarePropertyDefaultInputDevice))
        emitStatus("mic|aec=\(enableAEC)|dev=\(devLabel)|sr=\(Int(hwFormat.sampleRate))")
    }

    private func convertAndEmit(buffer: AVAudioPCMBuffer, source: UInt8) {
        converterLock.lock()
        let converter = converters[source]
        converterLock.unlock()
        guard let converter else { return }
        let ratio = targetFormat.sampleRate / buffer.format.sampleRate
        let outFrames = max(1, AVAudioFrameCount(ceil(Double(buffer.frameLength) * ratio)) + 16)
        guard let outBuffer = AVAudioPCMBuffer(pcmFormat: targetFormat, frameCapacity: outFrames) else { return }

        var consumed = false
        var err: NSError?
        converter.convert(to: outBuffer, error: &err) { _, outStatus in
            if consumed {
                outStatus.pointee = .noDataNow
                return nil
            }
            consumed = true
            outStatus.pointee = .haveData
            return buffer
        }
        if err == nil, outBuffer.frameLength > 0, let channelData = outBuffer.floatChannelData?[0] {
            let count = Int(outBuffer.frameLength)
            var sumSq: Float = 0
            for idx in 0..<count {
                let s = channelData[idx]
                sumSq += s * s
            }
            if source == 0 {
                let rms = sqrt(Double(sumSq) / Double(max(1, count)) + 1e-12)
                let db = 20.0 * log10(rms)
                emitLevel(rmsDb: db, active: db > -48.0)
            } else if source == 1 {
                if sumSq == 0.0 {
                    if micZeroStartUptime == 0 {
                        micZeroStartUptime = ProcessInfo.processInfo.systemUptime
                    }
                } else {
                    micZeroStartUptime = 0
                }
            }
            let byteCount = count * MemoryLayout<Float>.size
            let data = Data(bytes: channelData, count: byteCount)
            emit(source, payload: data)
        }
    }

    func stream(_ stream: SCStream, didOutputSampleBuffer sampleBuffer: CMSampleBuffer, of type: SCStreamOutputType) {
        guard type == .audio, CMSampleBufferIsValid(sampleBuffer) else { return }
        guard let formatDesc = CMSampleBufferGetFormatDescription(sampleBuffer),
              let asbdPtr = CMAudioFormatDescriptionGetStreamBasicDescription(formatDesc) else { return }
        var asbd = asbdPtr.pointee
        guard let inFormat = AVAudioFormat(streamDescription: &asbd) else { return }
        let numSamples = CMSampleBufferGetNumSamples(sampleBuffer)
        guard numSamples > 0,
              let pcmBuffer = AVAudioPCMBuffer(pcmFormat: inFormat, frameCapacity: AVAudioFrameCount(numSamples)) else { return }
        pcmBuffer.frameLength = AVAudioFrameCount(numSamples)

        let status = CMSampleBufferCopyPCMDataIntoAudioBufferList(
            sampleBuffer, at: 0, frameCount: Int32(numSamples), into: pcmBuffer.mutableAudioBufferList
        )
        guard status == noErr else { return }

        converterLock.lock()
        if converters[0] == nil || converters[0]?.inputFormat != inFormat {
            converters[0] = AVAudioConverter(from: inFormat, to: targetFormat)
        }
        converterLock.unlock()
        convertAndEmit(buffer: pcmBuffer, source: 0)
    }

    func stream(_ stream: SCStream, didStopWithError error: Error) {
        emitWarning("SCStream stopped: \(error.localizedDescription)")
    }

    func startVisionCapture(bundleID: String?) {
        let writeQ = writeQueue
        let emitRaw: @Sendable (UInt8, Data) -> Void = { tag, payload in
            var len = UInt32(payload.count).littleEndian
            var header = Data([tag])
            withUnsafeBytes(of: &len) { header.append(contentsOf: $0) }
            writeQ.async {
                FileHandle.standardOutput.write(header)
                if !payload.isEmpty {
                    FileHandle.standardOutput.write(payload)
                }
            }
        }
        let ctrl = VisionCaptureController(
            bundleID: bundleID,
            emitJpeg: { data in emitRaw(7, data) },
            emitStatus: { msg in emitRaw(5, Data(msg.utf8)) },
            emitWarning: { msg in emitRaw(4, Data(msg.utf8)) }
        )
        self.visionController = ctrl
        ctrl.start()
    }
}

@main
struct RikuganAudioCLI {
    static func main() {
        var source = "both"
        var backend = "tap" // "tap" (Core Audio Process Tap) | "sck" (ScreenCaptureKit)
        var appBundle: String? = "us.zoom.xos"
        // Default hardware AEC off when running alongside Zoom (us.zoom.xos already owns VoiceProcessingIO;
        // enabling a second VoiceProcessingIO on Bluetooth headsets causes CoreAudio graph aborts).
        var enableAEC = false
        var enableVision = false
        var checkPermissions = false

        var i = 1
        let args = CommandLine.arguments
        while i < args.count {
            switch args[i] {
            case "--source":
                i += 1; if i < args.count { source = args[i] }
            case "--backend":
                i += 1; if i < args.count { backend = args[i] }
            case "--app":
                i += 1; if i < args.count { appBundle = args[i] == "all" ? nil : args[i] }
            case "--aec":
                enableAEC = true
            case "--no-aec":
                enableAEC = false
            case "--vision":
                enableVision = true
            case "--permissions":
                checkPermissions = true
            default:
                break
            }
            i += 1
        }

        if checkPermissions {
            let screenOK = CGPreflightScreenCaptureAccess()
            let micStatus = AVCaptureDevice.authorizationStatus(for: .audio)
            let micStr: String = {
                switch micStatus {
                case .authorized: return "granted"
                case .denied: return "denied"
                case .restricted: return "restricted"
                case .notDetermined: return "notDetermined"
                @unknown default: return "unknown"
                }
            }()
            let zoomRunning = !NSRunningApplication.runningApplications(withBundleIdentifier: "us.zoom.xos").isEmpty
            print("{\"process_tap_supported\":true,\"screen_capture\":\(screenOK),\"microphone\":\"\(micStr)\",\"zoom_running\":\(zoomRunning)}")
            exit(0)
        }

        let capture = DualAudioCapture()
        let app = NSApplication.shared
        app.setActivationPolicy(.accessory)

        Task { @MainActor in
            if source == "system" || source == "both" {
                do {
                    if backend == "tap", #available(macOS 14.2, *) {
                        try capture.startProcessTap(bundleID: appBundle)
                    } else {
                        try await capture.startSystemSCK(bundleID: appBundle)
                    }
                } catch {
                    capture.emitWarning("System capture (\(backend)) initial start failed: \(error.localizedDescription); watchdog will keep retrying.")
                    if backend == "tap" {
                        capture.scheduleTapRestart(reason: "initial_retry", delay: 1.0)
                    } else if source == "system" {
                        exit(1)
                    }
                }
            }
            if source == "mic" || source == "both" {
                do {
                    try capture.startMic(enableAEC: enableAEC)
                } catch {
                    capture.emitWarning("Mic capture initial start failed: \(error.localizedDescription); watchdog will keep retrying.")
                    capture.scheduleMicRestart(reason: "initial_retry", delay: 1.0)
                }
            }
            if enableVision {
                capture.startVisionCapture(bundleID: appBundle)
            }
            capture.installSignalHandlers()
            capture.installHardwareListenersAndWatchdog()
            capture.emitStatus("ready")
        }
        app.run()
    }
}
