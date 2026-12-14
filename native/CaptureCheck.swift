import AppKit
import ScreenCaptureKit

// Rikugan CaptureCheck: verifies via macOS ScreenCaptureKit (SCScreenshotManager) that RikuganHUD
// renders 0% visible pixels in a display capture while an unprotected control window renders visibly.

@main
struct RikuganCaptureCheck {
    enum CheckError: Error {
        case noDisplay, noPermission, captureFailed, badControl, notReady, panelNotInFront, leakedPixels
    }

    struct Metrics: Encodable {
        let backdropMagentaRatio: Double
        let darkPanelRatio: Double
        let cyanAccentRatio: Double
    }

    @MainActor
    static func sample(_ display: SCDisplay, rect: CGRect) async throws -> Metrics {
        let filter = SCContentFilter(display: display, excludingWindows: [])
        let config = SCStreamConfiguration()
        config.sourceRect = rect
        config.width = Int(rect.width)
        config.height = Int(rect.height)
        config.showsCursor = false
        let image = try await SCScreenshotManager.captureImage(contentFilter: filter, configuration: config)
        let w = image.width, h = image.height
        var buf = [UInt8](repeating: 0, count: w * h * 4)
        let ok = buf.withUnsafeMutableBytes { ptr -> Bool in
            guard let ctx = CGContext(
                data: ptr.baseAddress, width: w, height: h, bitsPerComponent: 8, bytesPerRow: w * 4,
                space: CGColorSpace(name: CGColorSpace.sRGB)!,
                bitmapInfo: CGImageAlphaInfo.noneSkipLast.rawValue | CGBitmapInfo.byteOrder32Big.rawValue
            ) else { return false }
            ctx.draw(image, in: CGRect(x: 0, y: 0, width: w, height: h))
            return true
        }
        guard ok else { throw CheckError.captureFailed }

        var magenta = 0, darkPanel = 0, cyan = 0, total = 0
        for y in stride(from: 10, to: h - 10, by: 3) {
            for x in stride(from: 10, to: w - 10, by: 3) {
                let idx = 4 * (w * y + x)
                let r = Int(buf[idx]), g = Int(buf[idx + 1]), b = Int(buf[idx + 2])
                total += 1
                if r > 205 && g < 60 && b > 185 { magenta += 1 }
                if r < 45 && g < 55 && b < 70 { darkPanel += 1 }
                if r < 110 && g > 140 && b > 190 { cyan += 1 }
            }
        }
        let n = max(1, Double(total))
        return Metrics(
            backdropMagentaRatio: Double(magenta) / n,
            darkPanelRatio: Double(darkPanel) / n,
            cyanAccentRatio: Double(cyan) / n
        )
    }

    @MainActor
    static func runCheck(hudBinary: String) async throws {
        guard CGPreflightScreenCaptureAccess() else { throw CheckError.noPermission }
        let shareable = try await SCShareableContent.excludingDesktopWindows(false, onScreenWindowsOnly: true)
        guard let screen = NSScreen.main,
              let screenNum = screen.deviceDescription[NSDeviceDescriptionKey("NSScreenNumber")] as? NSNumber,
              let scDisplay = shareable.displays.first(where: { $0.displayID == screenNum.uint32Value }) else {
            throw CheckError.noDisplay
        }

        let visible = screen.visibleFrame
        let hudW: CGFloat = min(680, visible.width - 40)
        let hudH: CGFloat = 310
        let probe = NSRect(x: visible.midX - 110, y: visible.maxY - 190, width: 220, height: 110)
        let sourceRect = CGRect(
            x: probe.minX - screen.frame.minX,
            y: screen.frame.maxY - probe.maxY,
            width: probe.width,
            height: probe.height
        )

        func makeBox(_ rect: NSRect, color: NSColor) -> NSWindow {
            let w = NSWindow(contentRect: rect, styleMask: .borderless, backing: .buffered, defer: false)
            w.isReleasedWhenClosed = false
            w.backgroundColor = color
            w.isOpaque = true
            w.hasShadow = false
            w.level = .floating
            w.orderFrontRegardless()
            return w
        }

        let backdrop = makeBox(probe, color: NSColor(srgbRed: 1, green: 0, blue: 1, alpha: 1))
        defer { backdrop.orderOut(nil) }
        try await Task.sleep(nanoseconds: 300_000_000)
        let baseline = try await sample(scDisplay, rect: sourceRect)

        // Unprotected control window (must appear in screen capture)
        let publicWin = makeBox(probe, color: NSColor(srgbRed: 0.03, green: 0.05, blue: 0.09, alpha: 1))
        try await Task.sleep(nanoseconds: 300_000_000)
        let publicSample = try await sample(scDisplay, rect: sourceRect)
        publicWin.orderOut(nil)

        // Launch protected RikuganHUD
        let proc = Process()
        let stdinPipe = Pipe(), stdoutPipe = Pipe()
        proc.executableURL = URL(fileURLWithPath: hudBinary)
        proc.standardInput = stdinPipe
        proc.standardOutput = stdoutPipe
        try proc.run()
        defer {
            try? stdinPipe.fileHandleForWriting.close()
            if proc.isRunning { proc.terminate() }
        }

        let readyData = await Task.detached { stdoutPipe.fileHandleForReading.availableData }.value
        guard let readyObj = try? JSONSerialization.jsonObject(with: readyData) as? [String: Any],
              readyObj["event"] as? String == "ready" else {
            throw CheckError.notReady
        }

        let sampleState = #"{"phase":"answering","speaker":"Interviewer","captionKo":"실시간 캡처 제외 검증 중","answerSay":"Protected HUD must remain invisible.","answerPoints":["sharingType = .none"]}"#
        try stdinPipe.fileHandleForWriting.write(contentsOf: Data((sampleState + "\n").utf8))
        try await Task.sleep(nanoseconds: 450_000_000)

        let windows = CGWindowListCopyWindowInfo([.optionOnScreenOnly, .excludeDesktopElements], kCGNullWindowID) as? [[String: Any]] ?? []
        let backdropIdx = windows.firstIndex { ($0[kCGWindowNumber as String] as? Int) == backdrop.windowNumber }
        let hudIdx = windows.firstIndex { item in
            guard (item[kCGWindowOwnerPID as String] as? Int32) == proc.processIdentifier,
                  let bounds = item[kCGWindowBounds as String] as? [String: CGFloat] else { return false }
            return abs((bounds["Width"] ?? 0) - hudW) < 4 && abs((bounds["Height"] ?? 0) - hudH) < 4
        }
        guard let bIdx = backdropIdx, let hIdx = hudIdx, hIdx < bIdx else {
            throw CheckError.panelNotInFront
        }

        let protectedSample = try await sample(scDisplay, rect: sourceRect)
        let report: [String: Metrics] = [
            "baseline": baseline,
            "publicControl": publicSample,
            "protectedHUD": protectedSample
        ]
        let enc = JSONEncoder()
        enc.outputFormatting = [.prettyPrinted, .sortedKeys]
        FileHandle.standardOutput.write(try enc.encode(report))
        print("")

        guard baseline.backdropMagentaRatio > 0.96, publicSample.darkPanelRatio > 0.90 else {
            throw CheckError.badControl
        }
        guard protectedSample.backdropMagentaRatio > 0.96, protectedSample.darkPanelRatio < 0.005 else {
            throw CheckError.leakedPixels
        }
    }

    static func main() {
        guard CommandLine.arguments.count == 2 else {
            fputs("Usage: CaptureCheck <path-to-RikuganHUD>\n", stderr)
            exit(2)
        }
        let hudPath = CommandLine.arguments[1]
        let app = NSApplication.shared
        app.setActivationPolicy(.accessory)
        Task { @MainActor in
            do {
                try await runCheck(hudBinary: hudPath)
                exit(0)
            } catch {
                fputs("CaptureCheck failed: \(error)\n", stderr)
                exit(1)
            }
        }
        app.run()
    }
}
