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
  CARGO_TARGET_DIR="$ROOT_DIR/rust/fast_adblock/target" RUSTFLAGS="-C target-cpu=native" \
    cargo build --locked --release --bin fast_adblock_compiler \
      --manifest-path "$ROOT_DIR/rust/fast_adblock/Cargo.toml"
fi

if [[ ! -x "$COMPILER" ]]; then
  echo "[ERROR] Filter compiler unavailable. Install Cargo and rerun." >&2
  exit 1
fi

BIN_TMP="$(mktemp "$BIN_OUT.XXXXXX")"
trap 'rm -f -- "$BIN_TMP"' EXIT
"$COMPILER" "$BIN_TMP" "$FILTER_DIR"/*.txt
mv -f -- "$BIN_TMP" "$BIN_OUT"

ls -lh "$FILTER_DIR" "$BIN_OUT"
echo "[Fast-Chromium] Filter update & mmap binary compilation complete."
