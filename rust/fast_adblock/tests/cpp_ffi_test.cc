#include <cassert>
#include <cstring>
#include <iostream>
#include <string>

#include "fast_adblock_ffi.h"

int main() {
  FastAdblockHandle* handle = fast_adblock_init();
  assert(handle != nullptr);

  const std::string filters =
      "! Test filters\n"
      "||doubleclick.net^\n"
      "@@||doubleclick.net/safe.js\n"
      "news.example.jp##.sponsored-box\n";

  size_t loaded =
      fast_adblock_load_filter_text(handle, filters.data(), filters.size());
  assert(loaded == 3);

  // Enable Turbo Mode (default-deny JS/Fonts/Pings/3P-Frames) + allow github.com
  fast_adblock_set_turbo_mode(handle, FAST_ADBLOCK_TURBO_ALL);
  const std::string allow_gh = "github.com";
  fast_adblock_add_js_allow_domain(handle, allow_gh.data(), allow_gh.size());

  fast_adblock_freeze(handle);

  // Unknown heavy site: JS & Web Fonts blocked immediately by Turbo Mode
  const std::string news_js = "https://news.example.jp/heavy.js";
  const std::string news_font = "https://fonts.gstatic.com/noto.woff2";
  const std::string news_img = "https://news.example.jp/photo.webp";
  const std::string news_src = "https://news.example.jp/article";
  assert(fast_adblock_should_block(handle, news_js.data(), news_js.size(),
                                   news_src.data(), news_src.size(),
                                   FAST_ADBLOCK_RESOURCE_SCRIPT));
  assert(fast_adblock_should_block(handle, news_font.data(), news_font.size(),
                                   news_src.data(), news_src.size(),
                                   FAST_ADBLOCK_RESOURCE_FONT));
  assert(!fast_adblock_should_block(handle, news_img.data(), news_img.size(),
                                    news_src.data(), news_src.size(),
                                    FAST_ADBLOCK_RESOURCE_IMAGE));

  // Allowlisted github.com: JS allowed, but ads still blocked
  const std::string gh_js = "https://github.githubassets.com/app.js";
  const std::string gh_src = "https://github.com/bokoprin";
  const std::string ad_url = "https://pubads.g.doubleclick.net/gampad/ads";
  assert(!fast_adblock_should_block(handle, gh_js.data(), gh_js.size(),
                                    gh_src.data(), gh_src.size(),
                                    FAST_ADBLOCK_RESOURCE_SCRIPT));
  assert(fast_adblock_should_block(handle, ad_url.data(), ad_url.size(),
                                   gh_src.data(), gh_src.size(),
                                   FAST_ADBLOCK_RESOURCE_SCRIPT));

  fast_adblock_destroy(handle);
  std::cout << "C++ FFI v0.5.0 Turbo Mode integration test PASSED!\n";
  return 0;
}
