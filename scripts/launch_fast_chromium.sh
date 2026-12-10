#!/usr/bin/env bash
set -euo pipefail

# ==============================================================================
# Fast-Chromium v0.5.0 Extreme Runtime Launcher
# Modes:
#   --turbo        : Enables FAST_CHROMIUM_TURBO=1 (blocks JS, Web Fonts, Pings,
#                    and 3rd-party iframes by default outside allow_js.txt ->
#                    5x-10x faster loads & massive V8 RAM drop on article/doc sites)
#   --ultra-light  : Combines --turbo + --process-per-site + tighter V8 heap
#                    caps (max RAM reduction; relaxes strict Site Isolation)
#   --ram-profile  : Runs ENTIRE User Data Dir in /dev/shm tmpfs (zero fsync)
# ==============================================================================

RAM_PROFILE=0
TURBO_MODE=0
ULTRA_LIGHT=0

while [[ $# -gt 0 ]]; do
  case "$1" in
    --ram-profile) RAM_PROFILE=1; shift ;;
    --turbo)       TURBO_MODE=1; shift ;;
    --ultra-light) TURBO_MODE=1; ULTRA_LIGHT=1; shift ;;
    *) break ;;
  esac
done

CHROME_BIN="${1:-$HOME/chromium/src/out/FastRelease/chrome}"
if [[ ! -x "$CHROME_BIN" ]]; then
  echo "Usage: $0 [--turbo] [--ultra-light] [--ram-profile] /path/to/chrome [extra args...]"
  exit 1
fi
shift || true

ROOT_DIR="$(cd "$(dirname "$0")/.." && pwd)"
CONFIG_ROOT="${XDG_CONFIG_HOME:-$HOME/.config}/fast-chromium"
mkdir -p "$CONFIG_ROOT"

# Seed allow_js.txt if missing
if [[ ! -f "$CONFIG_ROOT/allow_js.txt" && -f "$ROOT_DIR/config/allow_js.txt" ]]; then
  cp "$ROOT_DIR/config/allow_js.txt" "$CONFIG_ROOT/allow_js.txt"
fi

if [[ "$TURBO_MODE" -eq 1 ]]; then
  export FAST_CHROMIUM_TURBO=1
  echo "[Fast-Chromium] Turbo Mode ON (default-deny JS/Fonts/Pings/3P-Frames; edit $CONFIG_ROOT/allow_js.txt)"
fi

# 2 MiB .text Transparent HugePage preloader
HUGEPAGE_SO="$ROOT_DIR/native/text_hugepage/libtext_hugepage.so"
if [[ ! -f "$HUGEPAGE_SO" ]] && command -v gcc >/dev/null 2>&1; then
  gcc -O3 -shared -fPIC "$ROOT_DIR/native/text_hugepage/libtext_hugepage.c" -o "$HUGEPAGE_SO" || true
fi
if [[ -f "$HUGEPAGE_SO" ]]; then
  export LD_PRELOAD="${HUGEPAGE_SO}${LD_PRELOAD:+:$LD_PRELOAD}"
fi

RAM_CACHE_DIR="/dev/shm/fast-chromium-cache-$USER"
mkdir -p "$RAM_CACHE_DIR"
CACHE_SIZE_BYTES=$((1024 * 1024 * 1024))

EXTRA_ARGS=()
if [[ "$ULTRA_LIGHT" -eq 1 ]]; then
  echo "[Fast-Chromium] Ultra-Light Mode ON (--process-per-site + 4 renderer limit + tight V8 heap)"
  EXTRA_ARGS+=(
    --process-per-site
    --renderer-process-limit=4
    --js-flags="--max-old-space-size=256 --max-semi-space-size=8"
    --disable-smooth-scrolling
    --blink-settings="lazyFrameLoading=true,lazyImageLoading=true"
  )
else
  EXTRA_ARGS+=(
    --renderer-process-limit=10
    --js-flags="--max-semi-space-size=16"
  )
fi

if [[ "$RAM_PROFILE" -eq 1 ]]; then
  DISK_PROFILE="$CONFIG_ROOT/profile"
  RAM_PROFILE_DIR="/dev/shm/fast-chromium-profile-$USER"
  mkdir -p "$DISK_PROFILE" "$RAM_PROFILE_DIR"
  echo "[Fast-Chromium] Syncing profile SSD -> RAM ($RAM_PROFILE_DIR) ..."
  rsync -a --delete "$DISK_PROFILE/" "$RAM_PROFILE_DIR/"
  sync_back() {
    echo "[Fast-Chromium] Syncing profile RAM -> SSD ($DISK_PROFILE) ..."
    rsync -a --delete "$RAM_PROFILE_DIR/" "$DISK_PROFILE/"
  }
  trap sync_back EXIT INT TERM
  EXTRA_ARGS+=(--user-data-dir="$RAM_PROFILE_DIR")
else
  EXTRA_ARGS+=(--user-data-dir="$CONFIG_ROOT/user-data")
fi

# Apply CPU affinity when requested for the host.
CPU_SET="${FAST_CHROMIUM_CPUS:-}"
PREFIX=()
if [[ -n "$CPU_SET" ]]; then
  PREFIX=(taskset -c "$CPU_SET")
fi

CMD=(
  "${PREFIX[@]}"
  "$CHROME_BIN"
  "${EXTRA_ARGS[@]}"
  --ozone-platform=wayland
  --disk-cache-dir="$RAM_CACHE_DIR"
  --disk-cache-size="$CACHE_SIZE_BYTES"
  --media-cache-size=$((256 * 1024 * 1024))
  --enable-gpu-rasterization
  --enable-zero-copy
  --ignore-gpu-blocklist
  --enable-features="Vulkan,DefaultANGLEVulkan,VulkanFromANGLE,VaapiVideoDecodeLinuxGL,CanvasOopRasterization,HighEfficiencyModeAvailable,MemorySaverModeAggressiveness"
  --disable-features="MediaRouter,OptimizationHints,OptimizationGuideModelDownloading,InterestFeedContentSuggestions,Translate,AutofillServerCommunication,HeavyAdIntervention,PrivacySandboxSettings4,Prerender2,SpeculationRulesPrefetchFuture,PreloadMediaEngagementData"
  --disable-background-networking
  --disable-component-update
  --disable-domain-reliability
  --disable-sync
  --metrics-recording-only
  --no-first-run
  --no-default-browser-check
  "$@"
)

if [[ "$RAM_PROFILE" -eq 1 ]]; then
  "${CMD[@]}"
else
  exec "${CMD[@]}"
fi
