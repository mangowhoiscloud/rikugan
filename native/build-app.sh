#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "$0")" && pwd)"
REPO_DIR="$(cd "$ROOT/.." && pwd)"
OUT="$ROOT/.build"
cd "$REPO_DIR"
APP_LOCAL="native/.build/Rikugan.app"
INSTALL_DIR="${RIKUGAN_INSTALL_DIR:-/Applications}"
APP_INSTALL="$INSTALL_DIR/Rikugan.app"
ICON_SRC="${RIKUGAN_ICON_SRC:-$REPO_DIR/assets/rikugan_icon.jpg}"

mkdir -p "$OUT"
export MACOSX_DEPLOYMENT_TARGET=14.2
export CLANG_MODULE_CACHE_PATH="$OUT/ModuleCache"

if [[ ! -x "$OUT/RikuganAudio" || ! -x "$OUT/RikuganHUD" ||
      "$ROOT/AudioCapture.swift" -nt "$OUT/RikuganAudio" ||
      "$ROOT/RikuganHUD.swift" -nt "$OUT/RikuganHUD" ||
      "$ROOT/build.sh" -nt "$OUT/RikuganAudio" ]]; then
  bash "$ROOT/build.sh"
elif [[ -f Cargo.toml ]]; then
  bash "$ROOT/build.sh" --core-only
fi

echo "Building standalone Rikugan.app (SwiftUI + CoreAudio Preflight + Zoom Session Manager)..."
swiftc -O -parse-as-library \
  -framework AppKit -framework SwiftUI -framework CoreAudio \
  "$ROOT/RikuganApp.swift" -o "$OUT/RikuganApp"

rm -rf "$APP_LOCAL"
mkdir -p "$APP_LOCAL/Contents/MacOS" "$APP_LOCAL/Contents/Resources"
MACOS="$APP_LOCAL/Contents/MacOS"
install -m 755 "$OUT/RikuganApp" "$MACOS/Rikugan"
for helper in RikuganAudio RikuganHUD CaptureCheck; do
  install -m 755 "$OUT/$helper" "$MACOS/$helper"
  codesign --force --sign - "$MACOS/$helper"
done
if [[ -f "$OUT/rikugan-core" ]]; then
  install -m 755 "$OUT/rikugan-core" "$MACOS/rikugan-core"
  codesign --force --sign - "$MACOS/rikugan-core"
else
  echo "Rust core unavailable. This development build cannot start real meetings." >&2
fi

# Copy mascot avatar & Six-Eyes artwork into Resources
HERO_SRC="${RIKUGAN_HERO_SRC:-$REPO_DIR/assets/rikugan_hero.jpg}"
AVATAR_SRC="${RIKUGAN_AVATAR_SRC:-$REPO_DIR/assets/rikugan_avatar.jpg}"
if [[ -f "$AVATAR_SRC" ]]; then
  cp -f "$AVATAR_SRC" "$APP_LOCAL/Contents/Resources/rikugan_avatar.jpg"
fi
if [[ -f "$ICON_SRC" ]]; then
  cp -f "$ICON_SRC" "$APP_LOCAL/Contents/Resources/rikugan_icon.jpg"
fi
if [[ -f "$HERO_SRC" ]]; then
  cp -f "$HERO_SRC" "$APP_LOCAL/Contents/Resources/rikugan_hero.jpg"
fi

# Build macOS .icns icon if source artwork exists
ICNS_KEY=""
if [[ -f "$ICON_SRC" ]]; then
  ICONSET="native/.build/Rikugan.iconset"
  rm -rf "$ICONSET"
  mkdir -p "$ICONSET"
  for sz in 16 32 128 256 512; do
    sips -s format png -z "$sz" "$sz" "$ICON_SRC" --out "$ICONSET/icon_${sz}x${sz}.png" >/dev/null
    sz2=$((sz * 2))
    sips -s format png -z "$sz2" "$sz2" "$ICON_SRC" --out "$ICONSET/icon_${sz}x${sz}@2x.png" >/dev/null
  done
  ICNS="$APP_LOCAL/Contents/Resources/Rikugan.icns"
  if ! iconutil -c icns "$ICONSET" -o "$ICNS" 2>/dev/null; then
    # iconutil can reject valid icon sets in a sandbox.
    echo "Using tiff2icns for the application icon."
    for sz in 16 32 128 256 512; do
      sips -s format tiff "$ICONSET/icon_${sz}x${sz}.png" --out "$ICONSET/$sz.tiff" >/dev/null
    done
    tiffutil -catnosizecheck "$ICONSET"/*.tiff -out "$ICONSET/all.tiff" >/dev/null
    tiff2icns "$ICONSET/all.tiff" "$ICNS"
  fi
  rm -rf "$ICONSET"
  ICNS_KEY="<key>CFBundleIconFile</key><string>Rikugan</string>"
fi

cat > "$APP_LOCAL/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleExecutable</key><string>Rikugan</string>
  <key>CFBundleIdentifier</key><string>app.rikugan.desktop</string>
  <key>CFBundleName</key><string>Rikugan</string>
  <key>CFBundleDisplayName</key><string>Rikugan</string>
  <key>CFBundleShortVersionString</key><string>1.0.0</string>
  <key>CFBundleVersion</key><string>1</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>LSMinimumSystemVersion</key><string>14.2</string>
  <key>NSHighResolutionCapable</key><true/>
  ${ICNS_KEY}
  <key>NSAudioCaptureUsageDescription</key><string>Rikugan captures meeting audio for live captions.</string>
  <key>NSMicrophoneUsageDescription</key><string>Rikugan uses the microphone to detect when you speak.</string>
</dict>
</plist>
PLIST

codesign --force --sign - "$APP_LOCAL"
codesign --verify --deep --strict "$APP_LOCAL"
echo "Built and verified $APP_LOCAL"

if [[ ! -x "$MACOS/rikugan-core" && -d "$APP_INSTALL" ]]; then
  echo "Keeping the existing $APP_INSTALL until the Rust core is available." >&2
  exit 0
fi

# Stage the verified copy on the destination volume before replacing the old app.
STAGE="$(mktemp -d "$INSTALL_DIR/.rikugan.XXXXXXXX")"
ditto "$APP_LOCAL" "$STAGE/Rikugan.app"
codesign --verify --deep --strict "$STAGE/Rikugan.app"
if [[ -e "$APP_INSTALL" ]]; then
  mv "$APP_INSTALL" "$STAGE/previous.app"
fi
if ! mv "$STAGE/Rikugan.app" "$APP_INSTALL"; then
  if [[ -d "$STAGE/previous.app" ]]; then
    mv "$STAGE/previous.app" "$APP_INSTALL"
  fi
  exit 1
fi
rm -rf "$STAGE"

echo "Installed $APP_INSTALL"
