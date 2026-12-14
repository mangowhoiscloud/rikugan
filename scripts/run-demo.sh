#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT"

if [ ! -x "$ROOT/native/.build/RikuganHUD" ] || [ ! -x "$ROOT/native/.build/RikuganAudio" ]; then
  "$ROOT/native/build.sh"
fi

exec uv run rikugan "$@"
