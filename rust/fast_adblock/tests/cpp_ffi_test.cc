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
      "||adservice.google.com^$third-party\n"
      "@@||doubleclick.net/safe.js\n"
      "news.example.jp##.sponsored-box\n";

  size_t loaded =
      fast_adblock_load_filter_text(handle, filters.data(), filters.size());
  assert(loaded == 4);

  // Compile flat tables, reclaim builder RAM, and freeze into lock-free snapshot
  fast_adblock_freeze(handle);

  // Post-freeze writes must be ignored safely
  const std::string extra = "||should-not-load.example^\n";
  assert(fast_adblock_load_filter_text(handle, extra.data(), extra.size()) ==
         0);

  const std::string ad_url = "https://pubads.g.doubleclick.net/gampad/ads";
  const std::string src_url = "https://news.example.jp/top";
  assert(fast_adblock_should_block(handle, ad_url.data(), ad_url.size(),
                                   src_url.data(), src_url.size(),
                                   FAST_ADBLOCK_RESOURCE_SCRIPT));

  const std::string allowed_url = "https://doubleclick.net/safe.js";
  assert(!fast_adblock_should_block(handle, allowed_url.data(),
                                    allowed_url.size(), src_url.data(),
                                    src_url.size(),
                                    FAST_ADBLOCK_RESOURCE_SCRIPT));

  const std::string normal_url = "https://news.example.jp/assets/app.js";
  assert(!fast_adblock_should_block(handle, normal_url.data(),
                                    normal_url.size(), src_url.data(),
                                    src_url.size(),
                                    FAST_ADBLOCK_RESOURCE_SCRIPT));

  const std::string host = "news.example.jp";
  size_t css_len = 0;
  char* css = fast_adblock_cosmetic_css(handle, host.data(), host.size(), false,
                                        &css_len);
  assert(css != nullptr);
  assert(std::string(css, css_len) ==
         ".sponsored-box{display:none!important;}");
  fast_adblock_free_string(css);

  uint64_t checked = 0, blocked = 0, rules = 0;
  fast_adblock_stats(handle, &checked, &blocked, &rules);
  // Allow-path skips atomic RMW; verify blocked & loaded rule counters
  assert(blocked == 1);
  assert(rules == 4);

  fast_adblock_destroy(handle);
  std::cout << "C++ FFI lock-free v0.3.0 integration test PASSED (blocked="
            << blocked << ", rules=" << rules << ")\n";
  return 0;
}
