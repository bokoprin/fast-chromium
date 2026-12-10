#!/usr/bin/env bash
set -euo pipefail

# Usage: ./scripts/build_chromium.sh /path/to/chromium/src [out_dir_name]
CHROMIUM_SRC="${1:-}"
OUT_NAME="${2:-FastRelease}"

if [[ -z "$CHROMIUM_SRC" || ! -d "$CHROMIUM_SRC/chrome" ]]; then
  echo "Usage: $0 /path/to/chromium/src [out_dir_name]"
  exit 1
fi

ROOT_DIR="$(cd "$(dirname "$0")/.." && pwd)"
CHROMIUM_SRC="$(cd "$CHROMIUM_SRC" && pwd)"
OUT_DIR="$CHROMIUM_SRC/out/$OUT_NAME"

# 1. Build Rust staticlib and filter compiler, then apply Chromium hooks
"$ROOT_DIR/scripts/apply_patches.sh" "$CHROMIUM_SRC"

# 2. Build a filter snapshot using the current compiler
"$ROOT_DIR/scripts/update_filters.sh"

# 3. Prepare GN build directory
mkdir -p "$OUT_DIR"
if [[ ! -f "$OUT_DIR/args.gn" ]]; then
  cp -v "$ROOT_DIR/config/args.gn" "$OUT_DIR/args.gn"
  echo "[INFO] Copied default config/args.gn -> $OUT_DIR/args.gn"
fi

# 4. Generate Ninja files and build chrome
cd "$CHROMIUM_SRC"
gn gen "$OUT_DIR" --fail-on-unused-args

NINJA_ARGS=()
if [[ -n "${FAST_CHROMIUM_JOBS:-}" ]]; then
  NINJA_ARGS+=(-j "$FAST_CHROMIUM_JOBS")
fi
echo "[Fast-Chromium] Starting autoninja build..."
autoninja -C "$OUT_DIR" "${NINJA_ARGS[@]}" chrome

echo ""
echo "============================================================"
echo "Build complete: $OUT_DIR/chrome"
echo "Run on Wayland + GPU acceleration:"
echo "  $ROOT_DIR/scripts/launch_fast_chromium.sh $OUT_DIR/chrome"
echo "============================================================"
