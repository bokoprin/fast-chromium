#!/usr/bin/env bash
set -euo pipefail

# ==============================================================================
# LLVM BOLT Post-Link Binary Layout Optimizer for Intel Core i9-14900KF (LBR)
# Reorders hot basic blocks & functions in the `chrome` binary using hardware
# Last Branch Record (LBR) samples for an additional +5% to +12% speedup on top
# of ThinLTO + PGO.
#
# Prerequisite:
#   1. Build chrome with `ldflags = [ "-Wl,--emit-relocs" ]` in args.gn
#   2. Install llvm-bolt & linux-tools-generic (perf) on Ubuntu 24.04
# ==============================================================================

CHROME_BIN="${1:-$HOME/chromium/src/out/FastRelease/chrome}"
OUT_BIN="${2:-${CHROME_BIN}.bolt}"

if [[ ! -x "$CHROME_BIN" ]]; then
  echo "Usage: $0 /path/to/chrome [/path/to/chrome.bolt]"
  exit 1
fi

command -v perf >/dev/null || { echo "Install perf: sudo apt install linux-tools-common linux-tools-$(uname -r)"; exit 1; }
command -v llvm-bolt >/dev/null || { echo "Install llvm-bolt (LLVM 18+)"; exit 1; }
command -v perf2bolt >/dev/null || { echo "Install perf2bolt (bundled with llvm-bolt)"; exit 1; }

WORK_DIR="$(mktemp -d /tmp/fast-chromium-bolt.XXXXXX)"
trap 'rm -rf "$WORK_DIR"' EXIT

echo "[1/3] Recording LBR hardware branch profile while you browse (Speedometer 3 / heavy sites)..."
echo "      Close the browser window when done profiling (~30-60s of browsing)."
perf record -e cycles:u -j any,u -o "$WORK_DIR/perf.data" -- \
  "$CHROME_BIN" --ozone-platform=wayland --no-first-run https://browserbench.org/Speedometer3.0/

echo "[2/3] Converting perf LBR samples to BOLT profile..."
perf2bolt -p "$WORK_DIR/perf.data" -o "$WORK_DIR/perf.fdata" "$CHROME_BIN"

echo "[3/3] Optimizing binary layout with llvm-bolt -> $OUT_BIN ..."
llvm-bolt "$CHROME_BIN" \
  -o "$OUT_BIN" \
  -data="$WORK_DIR/perf.fdata" \
  -reorder-blocks=ext-tsp \
  -reorder-functions=cdsort \
  -split-functions \
  -split-all-cold \
  -icf=1 \
  -dyno-stats

echo "[Fast-Chromium] BOLT-optimized binary ready: $OUT_BIN"
