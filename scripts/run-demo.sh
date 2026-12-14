#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT"

BIN="$ROOT/target/release/rikugan"
if [[ ! -x "$BIN" ]]; then
  BIN="$ROOT/native/.build/rikugan-core"
fi
if [[ ! -x "$BIN" && -f "$ROOT/Cargo.toml" ]] && command -v cargo >/dev/null 2>&1; then
  cargo build --release --bin rikugan
  BIN="${CARGO_TARGET_DIR:-$ROOT/target}/release/rikugan"
fi
if [[ ! -x "$BIN" ]]; then
  echo "No Rikugan binary found. Build with cargo build --release --bin rikugan in a Rust checkout." >&2
  exit 1
fi

export PATH="$ROOT/native/.build:$PATH"
exec "$BIN" "$@"
