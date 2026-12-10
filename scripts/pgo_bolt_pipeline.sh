#!/usr/bin/env bash
set -euo pipefail

# ==============================================================================
# Fast-Chromium v0.4.0 Custom Workload 2-Stage PGO + LLVM BOLT Pipeline
# Target: Ubuntu 24.04 / Core i9-14900KF (LBR) / 64 GiB RAM
#
# Stage 1: Build instrumented `chrome` (chrome_pgo_phase = 1)
# Stage 2: Launch browser so you exercise YOUR real workload (Speedometer 3,
#          GitHub, YouTube, X, etc.), then merge raw profiles with llvm-profdata
# Stage 3: Rebuild `chrome` with your custom PGO profile (chrome_pgo_phase = 2)
#          + ThinLTO + `-Wl,--emit-relocs`
# Stage 4: Run Intel LBR `perf` + `llvm-bolt` to reorder hot basic blocks
# ==============================================================================

CHROMIUM_SRC="${1:-}"
if [[ -z "$CHROMIUM_SRC" || ! -d "$CHROMIUM_SRC/chrome" ]]; then
  echo "Usage: $0 /path/to/chromium/src"
  exit 1
fi

ROOT_DIR="$(cd "$(dirname "$0")/.." && pwd)"
PGO_OUT="$CHROMIUM_SRC/out/FastPGO1"
FINAL_OUT="$CHROMIUM_SRC/out/FastReleaseBOLT"
PROF_DIR="$CHROMIUM_SRC/out/pgo_profiles"
LLVM_PROFDATA="$CHROMIUM_SRC/third_party/llvm-build/Release+Asserts/bin/llvm-profdata"

mkdir -p "$PGO_OUT" "$FINAL_OUT" "$PROF_DIR"

# Sync filters + patches + Raptor Lake flags
"$ROOT_DIR/scripts/apply_patches.sh" "$CHROMIUM_SRC" --raptorlake
"$ROOT_DIR/scripts/update_filters.sh"

# --- Stage 1: Instrumented PGO Phase 1 Build ---
echo "[Stage 1/4] Building PGO Phase 1 instrumented binary..."
sed 's/^chrome_pgo_phase = .*/chrome_pgo_phase = 1/' "$ROOT_DIR/config/args.gn" > "$PGO_OUT/args.gn"
(
  cd "$CHROMIUM_SRC"
  gn gen "$PGO_OUT"
  autoninja -C "$PGO_OUT" chrome
)

# --- Stage 2: Capture Real Workload Profile ---
echo "[Stage 2/4] Launching instrumented browser to capture YOUR real workload..."
echo "            Browse your usual sites + Speedometer 3 for 60-90s, then close the browser."
rm -f "$PROF_DIR"/*.profraw "$PROF_DIR/custom.profdata"
LLVM_PROFILE_FILE="$PROF_DIR/fast-%p-%m.profraw" \
  "$PGO_OUT/chrome" --ozone-platform=wayland --no-first-run \
  https://browserbench.org/Speedometer3.0/

echo "[Stage 2/4] Merging raw PGO profiles -> $PROF_DIR/custom.profdata ..."
if [[ -x "$LLVM_PROFDATA" ]]; then
  "$LLVM_PROFDATA" merge -output="$PROF_DIR/custom.profdata" "$PROF_DIR"/*.profraw
else
  llvm-profdata merge -output="$PROF_DIR/custom.profdata" "$PROF_DIR"/*.profraw
fi

# --- Stage 3: Final PGO Phase 2 + ThinLTO + --emit-relocs Build ---
echo "[Stage 3/4] Building final PGO Phase 2 + ThinLTO + --emit-relocs binary..."
cp "$ROOT_DIR/config/args.gn" "$FINAL_OUT/args.gn"
sed -i -e '/^chrome_pgo_phase = /d' -e '/^use_thin_lto = /d' "$FINAL_OUT/args.gn"
cat >> "$FINAL_OUT/args.gn" << EOF

# Custom workload PGO profile & BOLT relocation metadata
chrome_pgo_phase = 2
use_thin_lto = true
pgo_data_path = "$PROF_DIR/custom.profdata"
ldflags = [ "-Wl,--emit-relocs" ]
EOF

(
  cd "$CHROMIUM_SRC"
  gn gen "$FINAL_OUT"
  autoninja -C "$FINAL_OUT" chrome
)

# --- Stage 4: Intel LBR + LLVM BOLT Post-Link Optimization ---
echo "[Stage 4/4] Running LLVM BOLT binary layout optimization..."
"$ROOT_DIR/scripts/bolt_optimize.sh" "$FINAL_OUT/chrome" "$FINAL_OUT/chrome.bolt"

echo ""
echo "============================================================"
echo "Custom PGO + BOLT pipeline complete!"
echo "Launch with P-core pinning + RAM profile + 2MiB .text HugePages:"
echo "  $ROOT_DIR/scripts/launch_fast_chromium.sh --ram-profile $FINAL_OUT/chrome.bolt"
echo "============================================================"
