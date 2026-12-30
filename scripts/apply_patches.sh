#!/usr/bin/env bash
set -euo pipefail

# Usage: ./scripts/apply_patches.sh /path/to/chromium/src [--raptorlake]
CHROMIUM_SRC="${1:-}"
ENABLE_RAPTORLAKE="${2:-}"

if [[ -z "$CHROMIUM_SRC" || ! -d "$CHROMIUM_SRC/chrome/browser" ]]; then
  echo "Usage: $0 /path/to/chromium/src [--raptorlake]"
  exit 1
fi

ROOT_DIR="$(cd "$(dirname "$0")/.." && pwd)"
CHROMIUM_SRC="$(cd "$CHROMIUM_SRC" && pwd)"
RUST_DIR="$ROOT_DIR/rust/fast_adblock"
HUGEPAGE_DIR="$ROOT_DIR/native/text_hugepage"
COMP_DST="$CHROMIUM_SRC/components/fast_adblock"

echo "[1/4] Building the standalone filter compiler ..."
CARGO_TARGET_DIR="$RUST_DIR/target" RUSTFLAGS="-C target-cpu=native" \
  cargo build --locked --release --bin fast_adblock_compiler \
    --manifest-path "$RUST_DIR/Cargo.toml"

echo "[2/4] Building the text huge-page preloader ..."
gcc -O3 -Wall -Wextra -shared -fPIC "$HUGEPAGE_DIR/libtext_hugepage.c" \
  -o "$HUGEPAGE_DIR/libtext_hugepage.so"

echo "[3/4] Syncing components/fast_adblock & [4/4] Integrating Fast-Chromium hooks ..."
EXTRA_ARGS=()
if [[ "$ENABLE_RAPTORLAKE" == "--raptorlake" ]]; then
  EXTRA_ARGS+=(--raptorlake)
fi
python3 "$ROOT_DIR/scripts/apply_patches.py" "$CHROMIUM_SRC" "${EXTRA_ARGS[@]}"
