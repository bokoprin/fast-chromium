#include "components/fast_adblock/adblock_engine.h"

#include <cstdlib>
#include <filesystem>
#include <string>

#include "base/logging.h"
#include "components/fast_adblock/include/fast_adblock_ffi.h"

namespace fast_adblock {

namespace {

uint32_t ToFfiResourceType(network::mojom::RequestDestination dest) {
  using Dest = network::mojom::RequestDestination;
  switch (dest) {
    case Dest::kDocument:
      return FAST_ADBLOCK_RESOURCE_DOCUMENT;
    case Dest::kIframe:
    case Dest::kFrame:
    case Dest::kFencedframe:
      return FAST_ADBLOCK_RESOURCE_SUBDOCUMENT;
    case Dest::kScript:
    case Dest::kServiceWorker:
    case Dest::kSharedWorker:
    case Dest::kWorker:
      return FAST_ADBLOCK_RESOURCE_SCRIPT;
    case Dest::kStyle:
      return FAST_ADBLOCK_RESOURCE_STYLESHEET;
    case Dest::kImage:
      return FAST_ADBLOCK_RESOURCE_IMAGE;
    case Dest::kFont:
      return FAST_ADBLOCK_RESOURCE_FONT;
    case Dest::kEmpty:
      return FAST_ADBLOCK_RESOURCE_XHR;
    case Dest::kAudio:
    case Dest::kVideo:
    case Dest::kTrack:
      return FAST_ADBLOCK_RESOURCE_MEDIA;
    case Dest::kReport:
      return FAST_ADBLOCK_RESOURCE_PING;
    default:
      return FAST_ADBLOCK_RESOURCE_OTHER;
  }
}

std::filesystem::path GetConfigRoot() {
  if (const char* xdg = std::getenv("XDG_CONFIG_HOME"); xdg && *xdg) {
    return std::filesystem::path(xdg) / "fast-chromium";
  }
  if (const char* home = std::getenv("HOME"); home && *home) {
    return std::filesystem::path(home) / ".config" / "fast-chromium";
  }
  return {};
}

}  // namespace

// static
AdblockEngine* AdblockEngine::GetInstance() {
  static base::NoDestructor<AdblockEngine> instance;
  return instance.get();
}

AdblockEngine::AdblockEngine()
    : handle_(fast_adblock_init(), fast_adblock_destroy) {
  LoadFiltersFromConfigDir();
  // Compile flat lookup tables and freeze into lock-free AtomicPtr snapshot.
  fast_adblock_freeze(handle_.get());
}

AdblockEngine::~AdblockEngine() = default;

void AdblockEngine::LoadFiltersFromConfigDir() {
  if (!handle_) {
    return;
  }
  std::filesystem::path root = GetConfigRoot();
  std::error_code ec;
  if (root.empty()) {
    return;
  }

  // Turbo Mode: default-deny JS, Web Fonts, Pings, and 3rd-party iframes
  // outside ~/.config/fast-chromium/allow_js.txt when FAST_CHROMIUM_TURBO=1.
  if (const char* turbo = std::getenv("FAST_CHROMIUM_TURBO");
      turbo && std::string_view(turbo) == "1") {
    fast_adblock_set_turbo_mode(handle_.get(), FAST_ADBLOCK_TURBO_ALL);
    std::filesystem::path allow_path = root / "allow_js.txt";
    if (std::filesystem::is_regular_file(allow_path, ec)) {
      int64_t allowed = fast_adblock_load_js_allowlist_file(
          handle_.get(), allow_path.string().c_str());
      LOG(INFO) << "[FastAdblock] Turbo Mode ACTIVE (allowlisted " << allowed
                << " JS domains from " << allow_path.string() << ")";
    } else {
      LOG(INFO) << "[FastAdblock] Turbo Mode ACTIVE (strict: only localhost JS allowed)";
    }
  }

  // Fast path: zero-copy POSIX mmap(MAP_SHARED) of pre-compiled filters.bin.
  std::filesystem::path bin_path = root / "filters.bin";
  if (std::filesystem::is_regular_file(bin_path, ec)) {
    const std::string bin_str = bin_path.string();
    int64_t mapped = fast_adblock_load_mmap(handle_.get(), bin_str.c_str());
    if (mapped > 0) {
      LOG(INFO) << "[FastAdblock] mmap-loaded " << mapped
                << " rules (MAP_SHARED) from " << bin_str;
      return;
    }
  }

  // Fallback: parse raw *.txt lists if filters.bin has not been compiled yet.
  std::filesystem::path dir = root / "filters";
  if (!std::filesystem::exists(dir, ec)) {
    LOG(WARNING) << "[FastAdblock] Filter directory not found: " << dir.string()
                 << " (run scripts/update_filters.sh)";
    return;
  }

  int64_t total_loaded = 0;
  for (const auto& entry : std::filesystem::directory_iterator(dir, ec)) {
    if (!entry.is_regular_file(ec) || entry.path().extension() != ".txt") {
      continue;
    }
    const std::string path_str = entry.path().string();
    int64_t count = fast_adblock_load_filter_file(handle_.get(), path_str.c_str());
    if (count > 0) {
      total_loaded += count;
    }
  }
  LOG(INFO) << "[FastAdblock] Parsed " << total_loaded << " rules from "
            << dir.string();
}

bool AdblockEngine::ShouldBlock(
    const GURL& url,
    const GURL& source_url,
    network::mojom::RequestDestination destination) const {
  if (!handle_ || !url.is_valid() || !url.SchemeIsHTTPOrHTTPS()) {
    return false;
  }
  if (source_url.is_valid() &&
      (source_url.SchemeIs("chrome") ||
       source_url.SchemeIs("chrome-extension") ||
       source_url.SchemeIs("devtools"))) {
    return false;
  }

  const std::string_view url_spec = url.spec();
  const std::string_view src_spec =
      source_url.is_valid() ? std::string_view(source_url.spec()) : std::string_view();
  return fast_adblock_should_block(handle_.get(), url_spec.data(), url_spec.size(),
                                   src_spec.data(), src_spec.size(),
                                   ToFfiResourceType(destination));
}

std::optional<std::string> AdblockEngine::GetCosmeticCss(
    std::string_view host,
    bool include_generic) const {
  if (!handle_ || host.empty()) {
    return std::nullopt;
  }
  size_t out_len = 0;
  char* raw = fast_adblock_cosmetic_css(handle_.get(), host.data(), host.size(),
                                        include_generic, &out_len);
  if (!raw) {
    return std::nullopt;
  }
  std::string css(raw, out_len);
  fast_adblock_free_string(raw);
  return css;
}

EngineStats AdblockEngine::GetStats() const {
  EngineStats stats;
  if (handle_) {
    fast_adblock_stats(handle_.get(), &stats.checked, &stats.blocked,
                       &stats.rule_count);
  }
  return stats;
}

}  // namespace fast_adblock
