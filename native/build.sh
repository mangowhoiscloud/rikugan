#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "$0")" && pwd)"
OUT="$ROOT/.build"
mkdir -p "$OUT"

echo "Building RikuganAudio (CoreAudio Process Tap + SCK + Hardware AEC)..."
swiftc -O -parse-as-library \
  -framework AppKit -framework AVFoundation -framework CoreAudio -framework CoreGraphics -framework CoreMedia -framework ScreenCaptureKit \
  "$ROOT/AudioCapture.swift" -o "$OUT/RikuganAudio"

echo "Building RikuganHUD (Fixed-bounds sharingType=none NSPanel)..."
swiftc -O -parse-as-library \
  -framework AppKit -framework SwiftUI \
  "$ROOT/RikuganHUD.swift" -o "$OUT/RikuganHUD"

echo "Building CaptureCheck..."
swiftc -O -parse-as-library \
  -framework AppKit -framework ScreenCaptureKit \
  "$ROOT/CaptureCheck.swift" -o "$OUT/CaptureCheck"

# Package lightweight .app bundles so macOS TCC remembers System Audio / Microphone permissions cleanly
build_app() {
  local name="$1"
  local bin="$2"
  local bundle_id="$3"
  local app_dir="$OUT/${name}.app"
  mkdir -p "$app_dir/Contents/MacOS"
  cp -f "$bin" "$app_dir/Contents/MacOS/$name"
  cat > "$app_dir/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleExecutable</key><string>${name}</string>
  <key>CFBundleIdentifier</key><string>${bundle_id}</string>
  <key>CFBundleName</key><string>${name}</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>0.2.0</string>
  <key>LSUIElement</key><true/>
  <key>NSAudioCaptureUsageDescription</key><string>Rikugan captures Zoom or system speaker audio to display real-time Korean captions and interview answers.</string>
  <key>NSMicrophoneUsageDescription</key><string>Rikugan listens to your microphone with hardware echo cancellation to lock answer cards while you speak.</string>
</dict>
</plist>
PLIST
  codesign --force --deep --sign - "$app_dir" >/dev/null 2>&1 || true
}

build_app "RikuganAudio" "$OUT/RikuganAudio" "ai.mangowhois.rikugan.audio"
build_app "RikuganHUD" "$OUT/RikuganHUD" "ai.mangowhois.rikugan.hud"

echo "Built native binaries & signed .app bundles in $OUT"
ls -lh "$OUT"
