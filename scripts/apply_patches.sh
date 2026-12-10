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
CHROMIUM_RUSTC="$CHROMIUM_SRC/third_party/rust-toolchain/bin/rustc"

if [[ ! -x "$CHROMIUM_RUSTC" ]]; then
  echo "[ERROR] Chromium's Rust compiler is missing. Run gclient sync and gclient runhooks." >&2
  exit 1
fi

echo "[1/4] Building Rust fast_adblock staticlib and filter compiler ..."
RUSTC="$CHROMIUM_RUSTC" CARGO_TARGET_DIR="$RUST_DIR/target" RUSTFLAGS="-C target-cpu=native" \
  cargo build --locked --release --manifest-path "$RUST_DIR/Cargo.toml"

echo "[2/4] Building the text huge-page preloader ..."
gcc -O3 -Wall -Wextra -shared -fPIC "$HUGEPAGE_DIR/libtext_hugepage.c" \
  -o "$HUGEPAGE_DIR/libtext_hugepage.so"

echo "[3/4] Syncing components/fast_adblock into $COMP_DST ..."
mkdir -p "$COMP_DST/include" "$COMP_DST/lib"
cp "$ROOT_DIR"/chromium/components/fast_adblock/*.{h,cc} "$COMP_DST/"
cp "$ROOT_DIR/chromium/components/fast_adblock/BUILD.gn" "$COMP_DST/"
cp "$RUST_DIR/include/fast_adblock_ffi.h" "$COMP_DST/include/"
cp "$RUST_DIR/target/release/libfast_adblock.a" "$COMP_DST/lib/"

echo "[4/4] Integrating Fast-Chromium hooks ..."
python3 - "$CHROMIUM_SRC" "$ENABLE_RAPTORLAKE" << 'PYEOF'
import pathlib
import sys

root = pathlib.Path(sys.argv[1])
edits = {}


def source(rel):
    path = root / rel
    if path not in edits:
        edits[path] = path.read_text(encoding="utf-8")
    return path, edits[path]


def insert_at(rel, anchor, addition, *, after=False, section=None, last=False):
    path, text = source(rel)
    start = text.find(section) if section else 0
    if start == -1:
        sys.exit(f"{rel}: missing Chromium integration section {section!r}")
    end = text.find("\n}", start) if section else len(text)
    if end == -1:
        sys.exit(f"{rel}: could not locate end of {section!r}")
    if addition in text[start:end]:
        return
    index = text.rfind(anchor, start, end) if last else text.find(anchor, start, end)
    if index == -1:
        sys.exit(f"{rel}: missing Chromium integration anchor {anchor!r}")
    if after:
        index += len(anchor)
    edits[path] = text[:index] + addition + text[index:]


def include(rel, own_header, header):
    insert_at(rel, f'#include "{own_header}"\n', f'#include "{header}"\n',
              after=True)


throttle = "components/fast_adblock/adblock_url_loader_throttle.h"
gn_dep = '"//components/fast_adblock",\n'

renderer = "chrome/renderer/url_loader_throttle_provider_impl"
include(renderer + ".cc", renderer + ".h", throttle)
insert_at(renderer + ".cc", "  return throttles;",
          "  if (!is_frame_resource) {\n"
          "    throttles.emplace_back(\n"
          "        std::make_unique<fast_adblock::AdblockURLLoaderThrottle>(GURL()));\n"
          "  }\n\n",
          section="URLLoaderThrottleProviderImpl::CreateThrottles(")
insert_at("chrome/renderer/BUILD.gn", "  deps = [\n", "    " + gn_dep,
          after=True, section='static_library("renderer")')

browser = "chrome/browser/chrome_content_browser_client"
include(browser + ".cc", browser + ".h", throttle)
insert_at(browser + ".cc", "  return result;",
          "  result.push_back(\n"
          "      std::make_unique<fast_adblock::AdblockURLLoaderThrottle>(GURL()));\n\n",
          section="ChromeContentBrowserClient::CreateURLLoaderThrottles(", last=True)
insert_at("chrome/browser/BUILD.gn", "  deps = [\n",
          "    " + gn_dep + '    "//components/fast_adblock:cosmetic",\n',
          after=True, section='source_set("core")')

observers = "chrome/browser/universal_web_contents_observers"
include(observers + ".cc", observers + ".h",
        "components/fast_adblock/adblock_cosmetic_helper.h")
insert_at(observers + ".cc", "\n  if (auto* pm_registry",
          "\n  fast_adblock::AdblockCosmeticHelper::CreateForWebContents(web_contents);\n",
          section="void AttachUniversalWebContentsObservers(")

main = "chrome/app/chrome_main_delegate"
include(main + ".cc", main + ".h", "components/fast_adblock/adblock_engine.h")
insert_at(main + ".cc",
          "      command_line.GetSwitchValueASCII(switches::kProcessType);\n",
          "\n  // Load the filters before the renderer loses access to the config directory.\n"
          "  if (process_type == switches::kZygoteProcess ||\n"
          "      process_type == switches::kRendererProcess) {\n"
          "    fast_adblock::AdblockEngine::GetInstance();\n"
          "  }\n",
          after=True, section="void ChromeMainDelegate::PreSandboxStartup()")
insert_at("chrome/BUILD.gn", '        "//content/public/app",\n',
          "        " + gn_dep,
          section="    if (is_linux || is_chromeos) {\n      sources += [\n"
                  '        "app/chrome_dll_resource.h",')
insert_at("chrome/BUILD.gn", "  _chrome_renderer_deps = [\n", "    " + gn_dep,
          after=True, section="if (enable_separate_renderer_binary) {\n"
                               "  _chrome_renderer_sources = [")

if sys.argv[2] == "--raptorlake":
    insert_at("build/config/compiler/BUILD.gn", 'if (current_cpu == "x64") {\n',
              '    if (is_linux) {\n'
              '      cflags += [ "-march=raptorlake", "-mtune=raptorlake" ]\n'
              '    }\n', after=True)

for path, updated in edits.items():
    if updated != path.read_text(encoding="utf-8"):
        path.write_text(updated, encoding="utf-8")
        print(f"  [ok] patched: {path.relative_to(root)}")
PYEOF
