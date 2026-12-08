#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "$0")/.." && pwd)"
CONFIG_ROOT="${XDG_CONFIG_HOME:-$HOME/.config}/fast-chromium"
FILTER_DIR="$CONFIG_ROOT/filters"
BIN_OUT="$CONFIG_ROOT/filters.bin"
mkdir -p "$FILTER_DIR"

echo "[Fast-Chromium] Downloading filter lists into $FILTER_DIR ..."

curl -fsSL --retry 3 "https://easylist.to/easylist/easylist.txt" \
  -o "$FILTER_DIR/01-easylist.txt"

curl -fsSL --retry 3 "https://easylist.to/easylist/easyprivacy.txt" \
  -o "$FILTER_DIR/02-easyprivacy.txt"

# Japanese adblock list (280blocker)
curl -fsSL --retry 3 "https://280blocker.net/files/280blocker_adblock.txt" \
  -o "$FILTER_DIR/03-280blocker-jp.txt" || \
  echo "[WARN] Could not fetch 280blocker (URL may vary by month); continuing."

# Pre-compile into zero-copy mmap(MAP_SHARED) binary snapshot (filters.bin)
COMPILER="$ROOT_DIR/rust/fast_adblock/target/release/fast_adblock_compiler"
if [[ ! -x "$COMPILER" ]] && command -v cargo >/dev/null 2>&1; then
  echo "[Fast-Chromium] Building fast_adblock_compiler..."
  (cd "$ROOT_DIR/rust/fast_adblock" && RUSTFLAGS="-C target-cpu=native" cargo build --release --bin fast_adblock_compiler)
fi

if [[ -x "$COMPILER" ]]; then
  "$COMPILER" "$BIN_OUT" "$FILTER_DIR"/*.txt
fi

ls -lh "$FILTER_DIR" "$BIN_OUT" 2>/dev/null || ls -lh "$FILTER_DIR"
echo "[Fast-Chromium] Filter update & mmap binary compilation complete."
