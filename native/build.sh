#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "$0")" && pwd)"
cd "$ROOT/.."
OUT="$ROOT/.build"
mkdir -p "$OUT"
export MACOSX_DEPLOYMENT_TARGET=14.2
export CLANG_MODULE_CACHE_PATH="$OUT/ModuleCache"

if [[ -f Cargo.toml ]] && command -v cargo >/dev/null 2>&1; then
  cargo build --release --bin rikugan
  install -m 755 "${CARGO_TARGET_DIR:-target}/release/rikugan" native/.build/rikugan-core
  codesign --force --sign - native/.build/rikugan-core
  codesign --verify --strict native/.build/rikugan-core
  echo "Built and signed native/.build/rikugan-core"
else
  echo "Skipping Rust build (requires Cargo.toml and cargo)."
fi
if [[ "${1:-}" == --core-only ]]; then
  exit 0
fi

echo "Building RikuganAudio (CoreAudio Process Tap + SCK + Hardware AEC)..."
# Use the app's namespace for the transient aggregate device UID in the compiled helper.
sed -E 's/(let aggUID = ")[[:alnum:].-]+\.rikugan\.tap\./\1app.rikugan.tap./' "$ROOT/AudioCapture.swift" |
swiftc -O -parse-as-library \
  -framework AppKit -framework AVFoundation -framework CoreAudio -framework CoreGraphics -framework CoreMedia -framework ScreenCaptureKit \
  - -o "$OUT/RikuganAudio"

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
  local app_dir="native/.build/${name}.app"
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
  codesign --force --sign - "$app_dir"
  codesign --verify --strict "$app_dir"
}

build_app "RikuganAudio" "$OUT/RikuganAudio" "app.rikugan.audio"
build_app "RikuganHUD" "$OUT/RikuganHUD" "app.rikugan.hud"
echo "Built native binaries and signed helper apps in native/.build"
