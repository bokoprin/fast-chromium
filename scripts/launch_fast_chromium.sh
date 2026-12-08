#!/usr/bin/env bash
set -euo pipefail

# ==============================================================================
# Fast-Chromium v0.4.0 Extreme Runtime Launcher
# - 2 MiB `.text` Transparent HugePage LD_PRELOAD (`libtext_hugepage.so`) -> slashes iTLB misses
# - P-Core Pinning (`taskset -c 0-15` for Intel Core i9-14900KF 8 P-cores)
# - Optional `--ram-profile`: runs ENTIRE User Data Dir (SQLite History, Cookies,
#   LocalStorage, Extensions) in `/dev/shm` tmpfs -> ZERO fsync stalls, rsyncs back on exit
# - 1 GiB RAM-disk HTTP + JS bytecode cache (`/dev/shm`)
# - Native Wayland + Vulkan + Zero-Copy GPU rasterization (RTX 4080)
# ==============================================================================

RAM_PROFILE=0
if [[ "${1:-}" == "--ram-profile" ]]; then
  RAM_PROFILE=1
  shift
fi

CHROME_BIN="${1:-$HOME/chromium/src/out/FastRelease/chrome}"
if [[ ! -x "$CHROME_BIN" ]]; then
  echo "Usage: $0 [--ram-profile] /path/to/out/FastRelease/chrome [extra chrome args...]"
  exit 1
fi
shift || true

ROOT_DIR="$(cd "$(dirname "$0")/.." && pwd)"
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

EXTRA_PROFILE_ARGS=()
if [[ "$RAM_PROFILE" -eq 1 ]]; then
  DISK_PROFILE="${XDG_CONFIG_HOME:-$HOME/.config}/fast-chromium/profile"
  RAM_PROFILE_DIR="/dev/shm/fast-chromium-profile-$USER"
  mkdir -p "$DISK_PROFILE" "$RAM_PROFILE_DIR"
  echo "[Fast-Chromium] Syncing profile SSD -> RAM ($RAM_PROFILE_DIR) ..."
  rsync -a --delete "$DISK_PROFILE/" "$RAM_PROFILE_DIR/"
  sync_back() {
    echo "[Fast-Chromium] Syncing profile RAM -> SSD ($DISK_PROFILE) ..."
    rsync -a --delete "$RAM_PROFILE_DIR/" "$DISK_PROFILE/"
  }
  trap sync_back EXIT INT TERM
  EXTRA_PROFILE_ARGS+=(--user-data-dir="$RAM_PROFILE_DIR")
fi

# Pin to Intel Core i9-14900KF P-cores (logical CPUs 0-15) unless overridden
CPU_SET="${FAST_CHROMIUM_CPUS:-0-15}"
PREFIX=()
if command -v taskset >/dev/null 2>&1; then
  PREFIX=(taskset -c "$CPU_SET")
fi

CMD=(
  "${PREFIX[@]}"
  "$CHROME_BIN"
  "${EXTRA_PROFILE_ARGS[@]}"
  --ozone-platform=wayland
  --disk-cache-dir="$RAM_CACHE_DIR"
  --disk-cache-size="$CACHE_SIZE_BYTES"
  --media-cache-size=$((256 * 1024 * 1024))
  --js-flags="--max-semi-space-size=16"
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
  --renderer-process-limit=10
  "$@"
)

if [[ "$RAM_PROFILE" -eq 1 ]]; then
  "${CMD[@]}"
else
  exec "${CMD[@]}"
fi
