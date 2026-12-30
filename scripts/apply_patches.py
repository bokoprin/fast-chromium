#!/usr/bin/env python3
"""Cross-platform patch applicator for Fast-Chromium."""

import argparse
import pathlib
import shutil
import sys


def sync_component(repo_root: pathlib.Path, chromium_src: pathlib.Path) -> None:
    comp_src = repo_root / "chromium" / "components" / "fast_adblock"
    rust_dir = repo_root / "rust" / "fast_adblock"
    comp_dst = chromium_src / "components" / "fast_adblock"
    (comp_dst / "include").mkdir(parents=True, exist_ok=True)
    (comp_dst / "src").mkdir(parents=True, exist_ok=True)

    for pattern in ("*.h", "*.cc"):
        for path in sorted(comp_src.glob(pattern)):
            shutil.copy2(path, comp_dst / path.name)

    shutil.copy2(comp_src / "BUILD.gn", comp_dst / "BUILD.gn")
    shutil.copy2(
        rust_dir / "include" / "fast_adblock_ffi.h",
        comp_dst / "include" / "fast_adblock_ffi.h",
    )
    for path in sorted((rust_dir / "src").glob("*.rs")):
        shutil.copy2(path, comp_dst / "src" / path.name)


def apply_hooks(chromium_src: pathlib.Path, enable_raptorlake: bool) -> None:
    edits: dict[pathlib.Path, str] = {}

    def source(rel: str) -> tuple[pathlib.Path, str]:
        path = chromium_src / rel
        if path not in edits:
            edits[path] = path.read_text(encoding="utf-8")
        return path, edits[path]

    def insert_at(
        rel: str,
        anchor: str,
        addition: str,
        *,
        after: bool = False,
        section: str | None = None,
        last: bool = False,
        end_marker: str = "\n}",
    ) -> None:
        path, text = source(rel)
        start = text.find(section) if section else 0
        if start == -1:
            sys.exit(f"{rel}: missing Chromium integration section {section!r}")
        end = text.find(end_marker, start) if section else len(text)
        if end == -1:
            sys.exit(f"{rel}: could not locate end of {section!r}")
        if addition in text[start:end]:
            return
        index = (
            text.rfind(anchor, start, end)
            if last
            else text.find(anchor, start, end)
        )
        if index == -1:
            sys.exit(f"{rel}: missing Chromium integration anchor {anchor!r}")
        if after:
            index += len(anchor)
        edits[path] = text[:index] + addition + text[index:]

    def include(rel: str, own_header: str, header: str) -> None:
        insert_at(
            rel,
            f'#include "{own_header}"\n',
            f'#include "{header}"\n',
            after=True,
        )

    throttle = "components/fast_adblock/adblock_url_loader_throttle.h"
    gn_dep = '"//components/fast_adblock",\n'

    renderer = "chrome/renderer/url_loader_throttle_provider_impl"
    include(renderer + ".cc", renderer + ".h", throttle)
    insert_at(
        renderer + ".cc",
        "  return throttles;",
        "  if (!is_frame_resource) {\n"
        "    throttles.emplace_back(\n"
        "        std::make_unique<fast_adblock::AdblockURLLoaderThrottle>(GURL()));\n"
        "  }\n\n",
        section="URLLoaderThrottleProviderImpl::CreateThrottles(",
    )
    insert_at(
        "chrome/renderer/BUILD.gn",
        "  deps = [\n",
        "    " + gn_dep,
        after=True,
        section='static_library("renderer")',
    )
    insert_at(
        "chrome/renderer/BUILD.gn",
        "  deps = [\n",
        '    "//components/fast_adblock:renderer_observer",\n',
        after=True,
        section='static_library("renderer")',
    )

    renderer_client = "chrome/renderer/chrome_content_renderer_client"
    include(
        renderer_client + ".cc",
        renderer_client + ".h",
        "components/fast_adblock/adblock_render_frame_observer.h",
    )
    insert_at(
        renderer_client + ".cc",
        "  new prerender::NoStatePrefetchRenderFrameObserver(render_frame);\n",
        "  new fast_adblock::AdblockRenderFrameObserver(render_frame);\n",
        after=True,
        section="void ChromeContentRendererClient::RenderFrameCreated(",
    )

    browser = "chrome/browser/chrome_content_browser_client"
    include(browser + ".cc", browser + ".h", throttle)
    insert_at(
        browser + ".cc",
        "  return result;",
        "  result.push_back(\n"
        "      std::make_unique<fast_adblock::AdblockURLLoaderThrottle>(GURL()));\n\n",
        section="ChromeContentBrowserClient::CreateURLLoaderThrottles(",
        last=True,
    )
    browser_gn_path, browser_gn_text = source("chrome/browser/BUILD.gn")
    browser_gn_text = browser_gn_text.replace(
        '    "//components/fast_adblock:cosmetic",\n', ""
    )
    edits[browser_gn_path] = browser_gn_text
    insert_at(
        "chrome/browser/BUILD.gn",
        "  deps = [\n",
        "    " + gn_dep,
        after=True,
        section='source_set("core")',
    )
    insert_at(
        "chrome/browser/BUILD.gn",
        "  deps = [\n",
        '    "//components/fast_adblock:hover_prefetch",\n',
        after=True,
        section='source_set("core")',
    )

    observers = "chrome/browser/universal_web_contents_observers"
    # Remove legacy V8-spawning AdblockCosmeticHelper hook if previously patched.
    obs_path, obs_text = source(observers + ".cc")
    obs_text = obs_text.replace(
        '#include "components/fast_adblock/adblock_cosmetic_helper.h"\n', ""
    )
    obs_text = obs_text.replace(
        "\n  fast_adblock::AdblockCosmeticHelper::CreateForWebContents(web_contents);\n",
        "",
    )
    edits[obs_path] = obs_text
    include(
        observers + ".cc",
        observers + ".h",
        "components/fast_adblock/turbo_hover_prefetch.h",
    )
    insert_at(
        observers + ".cc",
        "\n  if (auto* pm_registry",
        "\n  fast_adblock::TurboHoverPrefetch::CreateForWebContents(web_contents);\n",
        section="void AttachUniversalWebContentsObservers(",
    )

    bwcd = "chrome/browser/ui/browser_web_contents_delegate/browser_web_contents_delegate"
    include(
        bwcd + ".cc",
        bwcd + ".h",
        "components/fast_adblock/turbo_hover_prefetch.h",
    )
    insert_at(
        bwcd + ".cc",
        "  std::vector<StatusBubble*> status_bubbles =",
        "  if (source) {\n"
        "    if (auto* prefetch =\n"
        "            fast_adblock::TurboHoverPrefetch::FromWebContents(source)) {\n"
        "      prefetch->OnHoverUrlChanged(url);\n"
        "    }\n"
        "  }\n",
        section="void BrowserWebContentsDelegate::UpdateTargetURL(",
    )
    insert_at(
        "chrome/browser/ui/browser_web_contents_delegate/BUILD.gn",
        "    deps = [\n",
        '      "//components/fast_adblock:hover_prefetch",\n',
        after=True,
        section='source_set("browser_web_contents_delegate")',
    )

    main = "chrome/app/chrome_main_delegate"
    include(main + ".cc", main + ".h", "components/fast_adblock/adblock_engine.h")
    insert_at(
        main + ".cc",
        "      command_line.GetSwitchValueASCII(switches::kProcessType);\n",
        "\n  // Load the filters before the renderer loses access to the config directory.\n"
        "#if BUILDFLAG(IS_LINUX) || BUILDFLAG(IS_CHROMEOS)\n"
        "  if (process_type == switches::kZygoteProcess ||\n"
        "      process_type == switches::kRendererProcess) {\n"
        "    fast_adblock::AdblockEngine::GetInstance();\n"
        "  }\n"
        "#else\n"
        "  if (process_type == switches::kRendererProcess) {\n"
        "    fast_adblock::AdblockEngine::GetInstance();\n"
        "  }\n"
        "#endif\n",
        after=True,
        section="void ChromeMainDelegate::PreSandboxStartup()",
    )

    # Linux / ChromeOS chrome_dll target
    insert_at(
        "chrome/BUILD.gn",
        '        "//content/public/app",\n',
        "        " + gn_dep,
        section="    if (is_linux || is_chromeos) {\n"
        "      sources += [\n"
        '        "app/chrome_dll_resource.h",',
    )

    # Windows chrome_dll target
    insert_at(
        "chrome/BUILD.gn",
        '      "//content/public/app",\n',
        "      " + gn_dep,
        section='if (is_win) {\n  shared_library("chrome_dll") {',
        end_marker="\n  }",
    )

    insert_at(
        "chrome/BUILD.gn",
        "  _chrome_renderer_deps = [\n",
        "    " + gn_dep,
        after=True,
        section="if (enable_separate_renderer_binary) {\n"
        "  _chrome_renderer_sources = [",
    )

    if enable_raptorlake:
        insert_at(
            "build/config/compiler/BUILD.gn",
            'if (current_cpu == "x64") {\n',
            "    if (is_linux) {\n"
            '      cflags += [ "-march=raptorlake", "-mtune=raptorlake" ]\n'
            "    }\n"
            "    if (is_win) {\n"
            '      cflags += [ "-march=raptorlake" ]\n'
            "    }\n",
            after=True,
        )

    for path, updated in edits.items():
        if updated != path.read_text(encoding="utf-8"):
            path.write_text(updated, encoding="utf-8")
            print(f"  [ok] patched: {path.relative_to(chromium_src)}")


def main() -> None:
    parser = argparse.ArgumentParser(
        description="Sync components/fast_adblock and apply Fast-Chromium hooks."
    )
    parser.add_argument("chromium_src", help="Path to Chromium src/ directory")
    parser.add_argument(
        "--raptorlake",
        action="store_true",
        help="Add -march=raptorlake compiler flags for x64",
    )
    args = parser.parse_args()

    repo_root = pathlib.Path(__file__).resolve().parent.parent
    chromium_src = pathlib.Path(args.chromium_src).resolve()
    if not (chromium_src / "chrome" / "browser").is_dir():
        sys.exit(f"Invalid Chromium src directory: {chromium_src}")

    print(f"[Fast-Chromium] Syncing components/fast_adblock into {chromium_src / 'components' / 'fast_adblock'} ...")
    sync_component(repo_root, chromium_src)
    print("[Fast-Chromium] Integrating Fast-Chromium hooks ...")
    apply_hooks(chromium_src, args.raptorlake)
    print("[Fast-Chromium] Patch application complete.")


if __name__ == "__main__":
    main()
