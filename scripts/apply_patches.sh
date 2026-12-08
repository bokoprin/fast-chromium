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
RUST_DIR="$ROOT_DIR/rust/fast_adblock"
HUGEPAGE_DIR="$ROOT_DIR/native/text_hugepage"
COMP_DST="$CHROMIUM_SRC/components/fast_adblock"

echo "[1/4] Building Rust fast_adblock v0.4.0 staticlib + compiler (-C target-cpu=native) ..."
(
  cd "$RUST_DIR"
  RUSTFLAGS="-C target-cpu=native" cargo build --release
)

echo "[2/4] Building libtext_hugepage.so (2 MiB .text Transparent HugePage preloader) ..."
(
  cd "$HUGEPAGE_DIR"
  gcc -O3 -Wall -Wextra -shared -fPIC libtext_hugepage.c -o libtext_hugepage.so
)

echo "[3/4] Syncing components/fast_adblock into $COMP_DST ..."
mkdir -p "$COMP_DST/include" "$COMP_DST/lib"
cp -v "$ROOT_DIR"/chromium/components/fast_adblock/*.{h,cc} "$COMP_DST/"
cp -v "$ROOT_DIR/chromium/components/fast_adblock/BUILD.gn" "$COMP_DST/"
cp -v "$RUST_DIR/include/fast_adblock_ffi.h" "$COMP_DST/include/"
cp -v "$RUST_DIR/target/release/libfast_adblock.a" "$COMP_DST/lib/"

echo "[4/4] Integrating Renderer-side (zero-IPC) & Browser-side hooks into Chromium ..."
python3 - "$CHROMIUM_SRC" "$ENABLE_RAPTORLAKE" << 'PYEOF'
import pathlib, sys

src = pathlib.Path(sys.argv[1])
raptorlake = (len(sys.argv) > 2 and sys.argv[2] == "--raptorlake")

def insert_once(path: pathlib.Path, anchor: str, addition: str, before: bool = True):
    text = path.read_text(encoding="utf-8")
    if addition.strip() in text:
        print(f"  [skip] already patched: {path.relative_to(src)}")
        return
    idx = text.find(anchor)
    if idx == -1:
        print(f"  [WARN] anchor not found in {path.relative_to(src)}; apply patches/ manually.")
        return
    if before:
        new_text = text[:idx] + addition + text[idx:]
    else:
        end = idx + len(anchor)
        new_text = text[:end] + addition + text[end:]
    path.write_text(new_text, encoding="utf-8")
    print(f"  [ok] patched: {path.relative_to(src)}")

# 1. Renderer-side zero-IPC hook: chrome/renderer/url_loader_throttle_provider_impl.cc
rtp = src / "chrome/renderer/url_loader_throttle_provider_impl.cc"
if rtp.exists():
    insert_once(
        rtp,
        '#include "chrome/renderer/url_loader_throttle_provider_impl.h"\n',
        '#include "components/fast_adblock/adblock_url_loader_throttle.h"\n',
        before=False,
    )
    text = rtp.read_text(encoding="utf-8")
    if "fast_adblock::AdblockURLLoaderThrottle" not in text:
        fn_idx = text.find("URLLoaderThrottleProviderImpl::CreateThrottles(")
        if fn_idx != -1:
            ret_idx = text.find("return throttles;", fn_idx)
            if ret_idx != -1:
                hook = (
                    "  // Fast-Chromium v0.4.0: cancel ad subresources in Renderer before Mojo IPC.\n"
                    "  throttles.emplace_back(std::make_unique<fast_adblock::AdblockURLLoaderThrottle>(\n"
                    "      request.site_for_cookies.RepresentativeUrl()));\n\n  "
                )
                rtp.write_text(text[:ret_idx] + hook + text[ret_idx:], encoding="utf-8")
                print("  [ok] hooked Renderer CreateThrottles (zero-IPC) in url_loader_throttle_provider_impl.cc")

# 2. Browser-side hook: chrome/browser/chrome_content_browser_client.cc
cbc = src / "chrome/browser/chrome_content_browser_client.cc"
if cbc.exists():
    insert_once(
        cbc,
        '#include "chrome/browser/chrome_content_browser_client.h"\n',
        '#include "components/fast_adblock/adblock_url_loader_throttle.h"\n',
        before=False,
    )
    text = cbc.read_text(encoding="utf-8")
    if "fast_adblock::AdblockURLLoaderThrottle" not in text:
        fn_idx = text.find("ChromeContentBrowserClient::CreateURLLoaderThrottles(")
        if fn_idx != -1:
            ret_idx = text.find("return result;", fn_idx)
            if ret_idx != -1:
                hook = (
                    "  // Fast-Chromium: native lock-free Rust adblock throttle.\n"
                    "  GURL fast_adblock_initiator = request.request_initiator.has_value()\n"
                    "      ? request.request_initiator->GetURL()\n"
                    "      : request.site_for_cookies.RepresentativeUrl();\n"
                    "  result.push_back(std::make_unique<fast_adblock::AdblockURLLoaderThrottle>(\n"
                    "      fast_adblock_initiator));\n\n  "
                )
                cbc.write_text(text[:ret_idx] + hook + text[ret_idx:], encoding="utf-8")
                print("  [ok] hooked Browser CreateURLLoaderThrottles in chrome_content_browser_client.cc")

# 3. Cosmetic CSS helper: chrome/browser/ui/tab_helpers.cc
th = src / "chrome/browser/ui/tab_helpers.cc"
if th.exists():
    insert_once(
        th,
        '#include "chrome/browser/ui/tab_helpers.h"\n',
        '#include "components/fast_adblock/adblock_cosmetic_helper.h"\n',
        before=False,
    )
    insert_once(
        th,
        "TabHelpers::AttachTabHelpers(WebContents* web_contents) {\n",
        "  fast_adblock::AdblockCosmeticHelper::CreateForWebContents(web_contents);\n",
        before=False,
    )

# 4. BUILD.gn dependencies (browser, ui, renderer)
for rel in ("chrome/browser/BUILD.gn", "chrome/browser/ui/BUILD.gn", "chrome/renderer/BUILD.gn"):
    gn = src / rel
    if gn.exists():
        insert_once(
            gn,
            '"//components/content_settings/',
            '"//components/fast_adblock",\n    ',
            before=True,
        )

# 5. Optional Raptor Lake CPU tuning in build/config/compiler/BUILD.gn
if raptorlake:
    comp_gn = src / "build/config/compiler/BUILD.gn"
    if comp_gn.exists():
        insert_once(
            comp_gn,
            'if (current_cpu == "x64") {\n',
            '    if (is_linux) {\n'
            '      cflags += [ "-march=raptorlake", "-mtune=raptorlake", "-O3", "-fno-semantic-interposition" ]\n'
            '    }\n',
            before=False,
        )
PYEOF

echo "[Fast-Chromium] v0.4.0 patch & native library sync complete."
