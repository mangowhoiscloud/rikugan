#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "$0")" && pwd)"
REPO_DIR="$(cd "$ROOT/.." && pwd)"
OUT="$ROOT/.build"
APP_LOCAL="$OUT/Rikugan.app"
APP_INSTALL="/Applications/Rikugan.app"
ICON_SRC="${RIKUGAN_ICON_SRC:-$REPO_DIR/assets/rikugan_icon.jpg}"

mkdir -p "$OUT"

# Ensure native helper bundles (RikuganAudio.app, RikuganHUD.app) are up-to-date
if [[ ! -x "$OUT/RikuganAudio.app/Contents/MacOS/RikuganAudio" || ! -x "$OUT/RikuganHUD.app/Contents/MacOS/RikuganHUD" ]]; then
  bash "$ROOT/build.sh"
fi

echo "Building standalone Rikugan.app (SwiftUI + CoreAudio Preflight + Zoom Session Manager)..."
swiftc -O -parse-as-library \
  -framework AppKit -framework SwiftUI -framework CoreAudio \
  "$ROOT/RikuganApp.swift" -o "$OUT/RikuganApp"

rm -rf "$APP_LOCAL"
mkdir -p "$APP_LOCAL/Contents/MacOS" "$APP_LOCAL/Contents/Resources"
cp -f "$OUT/RikuganApp" "$APP_LOCAL/Contents/MacOS/Rikugan"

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
  ICONSET="$OUT/Rikugan.iconset"
  rm -rf "$ICONSET"
  mkdir -p "$ICONSET"
  for sz in 16 32 128 256 512; do
    sips -s format png -z "$sz" "$sz" "$ICON_SRC" --out "$ICONSET/icon_${sz}x${sz}.png" >/dev/null
    sz2=$((sz * 2))
    sips -s format png -z "$sz2" "$sz2" "$ICON_SRC" --out "$ICONSET/icon_${sz}x${sz}@2x.png" >/dev/null
  done
  iconutil -c icns "$ICONSET" -o "$APP_LOCAL/Contents/Resources/Rikugan.icns"
  rm -rf "$ICONSET"
  ICNS_KEY="<key>CFBundleIconFile</key><string>Rikugan</string>"
fi

cat > "$APP_LOCAL/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleExecutable</key><string>Rikugan</string>
  <key>CFBundleIdentifier</key><string>ai.mangowhois.rikugan.app</string>
  <key>CFBundleName</key><string>Rikugan</string>
  <key>CFBundleDisplayName</key><string>Rikugan</string>
  <key>CFBundleShortVersionString</key><string>1.0.0</string>
  <key>CFBundleVersion</key><string>1</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>LSMinimumSystemVersion</key><string>14.2</string>
  <key>NSHighResolutionCapable</key><true/>
  ${ICNS_KEY}
  <key>RikuganRepoPath</key><string>${REPO_DIR}</string>
</dict>
</plist>
PLIST

codesign --force --deep --sign - "$APP_LOCAL" >/dev/null 2>&1 || true

# Install into /Applications/Rikugan.app for Spotlight / Launchpad / Finder double-click
rm -rf "$APP_INSTALL"
cp -R "$APP_LOCAL" "$APP_INSTALL"
codesign --force --deep --sign - "$APP_INSTALL" >/dev/null 2>&1 || true

echo "Installed standalone app: $APP_INSTALL"
ls -ld "$APP_INSTALL" "$APP_INSTALL/Contents/MacOS/Rikugan" "$APP_INSTALL/Contents/Resources/Rikugan.icns" 2>/dev/null || true
