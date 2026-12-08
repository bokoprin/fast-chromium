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
OUT_DIR="$CHROMIUM_SRC/out/$OUT_NAME"

# 1. Ensure filter lists exist
"$ROOT_DIR/scripts/update_filters.sh"

# 2. Build Rust staticlib & apply Chromium hooks
"$ROOT_DIR/scripts/apply_patches.sh" "$CHROMIUM_SRC"

# 3. Prepare GN build directory
mkdir -p "$OUT_DIR"
if [[ ! -f "$OUT_DIR/args.gn" ]]; then
  cp -v "$ROOT_DIR/config/args.gn" "$OUT_DIR/args.gn"
  echo "[INFO] Copied default config/args.gn -> $OUT_DIR/args.gn"
fi

# 4. Generate Ninja files and build chrome
cd "$CHROMIUM_SRC"
gn gen "$OUT_DIR"

# Core i9-14900KF (32 threads) + 64 GiB RAM: autoninja auto-tunes concurrency
echo "[Fast-Chromium] Starting autoninja build..."
autoninja -C "$OUT_DIR" chrome

echo ""
echo "============================================================"
echo "Build complete: $OUT_DIR/chrome"
echo "Run on Wayland + GPU acceleration:"
echo "  $OUT_DIR/chrome --ozone-platform=wayland --enable-features=VaapiVideoDecodeLinuxGL --disable-features=MediaRouter"
echo "============================================================"
