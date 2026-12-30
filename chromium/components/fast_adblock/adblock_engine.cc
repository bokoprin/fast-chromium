#include "components/fast_adblock/adblock_engine.h"

#include <filesystem>
#include <string>

#include "base/environment.h"
#include "base/logging.h"
#include "build/build_config.h"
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

std::string PathToUtf8(const std::filesystem::path& p) {
  auto u8 = p.u8string();
  return std::string(reinterpret_cast<const char*>(u8.data()), u8.size());
}

#if BUILDFLAG(IS_WIN)
std::filesystem::path Utf8ToPath(const std::string& s) {
  return std::filesystem::path(
      std::u8string(reinterpret_cast<const char8_t*>(s.data()), s.size()));
}
#endif

std::filesystem::path GetConfigRoot() {
  auto env = base::Environment::Create();
  std::string val;
#if BUILDFLAG(IS_WIN)
  if (env->GetVar("LOCALAPPDATA", &val) && !val.empty()) {
    return Utf8ToPath(val) / "fast-chromium";
  }
  if (env->GetVar("USERPROFILE", &val) && !val.empty()) {
    return Utf8ToPath(val) / ".config" / "fast-chromium";
  }
#else
  if (env->GetVar("XDG_CONFIG_HOME", &val) && !val.empty()) {
    return std::filesystem::path(val) / "fast-chromium";
  }
  if (env->GetVar("HOME", &val) && !val.empty()) {
    return std::filesystem::path(val) / ".config" / "fast-chromium";
  }
#endif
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
  // outside the config dir's allow_js.txt when FAST_CHROMIUM_TURBO=1.
  auto env = base::Environment::Create();
  std::string turbo;
  std::string image_lite;
  const bool turbo_enabled =
      env->GetVar("FAST_CHROMIUM_TURBO", &turbo) && turbo == "1";
  const bool image_lite_enabled =
      env->GetVar("FAST_CHROMIUM_IMAGE_LITE", &image_lite) && image_lite == "1";
  if (turbo_enabled || image_lite_enabled) {
    uint32_t turbo_flags = 0;
    if (turbo_enabled) {
      turbo_flags |= FAST_ADBLOCK_TURBO_ALL;
    }
    if (image_lite_enabled) {
      turbo_flags |= FAST_ADBLOCK_TURBO_BLOCK_3P_IMAGES;
    }
    std::filesystem::path allow_path = root / "allow_js.txt";
    std::error_code allow_ec;
    const bool allow_exists = std::filesystem::is_regular_file(allow_path, allow_ec);
    if (allow_ec) {
      LOG(WARNING) << "[FastAdblock] Failed to access allow_js.txt ("
                   << allow_ec.message()
                   << "); disabling Turbo JS block to avoid fail-closed outage.";
      turbo_flags &= ~FAST_ADBLOCK_TURBO_BLOCK_SCRIPTS;
    }
    fast_adblock_set_turbo_mode(handle_.get(), turbo_flags);
    if (allow_exists) {
      const std::string allow_str = PathToUtf8(allow_path);
      int64_t allowed =
          fast_adblock_load_js_allowlist_file(handle_.get(), allow_str.c_str());
      if (allowed < 0) {
        LOG(WARNING) << "[FastAdblock] Failed to read " << allow_str
                     << "; JS allowlist may be empty.";
      }
      LOG(INFO) << "[FastAdblock] Turbo Mode ACTIVE (allowlisted " << allowed
                << " JS domains from " << allow_str << ")";
    } else if (!allow_ec) {
      LOG(INFO) << "[FastAdblock] Turbo Mode ACTIVE (strict: only localhost JS allowed)";
    }
  }

  // Fast path: zero-copy mmap / CreateFileMappingW of pre-compiled filters.bin.
  std::filesystem::path bin_path = root / "filters.bin";
  if (std::filesystem::is_regular_file(bin_path, ec)) {
    const std::string bin_str = PathToUtf8(bin_path);
    int64_t mapped = fast_adblock_load_mmap(handle_.get(), bin_str.c_str());
    if (mapped > 0) {
      LOG(INFO) << "[FastAdblock] mmap-loaded " << mapped
                << " rules (MAP_SHARED) from " << bin_str;
      return;
    }
  }

  // Fallback: parse raw *.txt lists if filters.bin has not been compiled yet.
  std::filesystem::path dir = root / "filters";
  const std::string dir_str = PathToUtf8(dir);
  if (!std::filesystem::exists(dir, ec)) {
    LOG(WARNING) << "[FastAdblock] Filter directory not found: " << dir_str
                 << " (run scripts/update_filters.ps1 or .sh)";
    return;
  }

  int64_t total_loaded = 0;
  for (const auto& entry : std::filesystem::directory_iterator(dir, ec)) {
    if (!entry.is_regular_file(ec) || entry.path().extension() != ".txt") {
      continue;
    }
    const std::string path_str = PathToUtf8(entry.path());
    int64_t count = fast_adblock_load_filter_file(handle_.get(), path_str.c_str());
    if (count > 0) {
      total_loaded += count;
    }
  }
  LOG(INFO) << "[FastAdblock] Parsed " << total_loaded << " rules from "
            << dir_str;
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

bool AdblockEngine::ShouldBlockDocumentJs(std::string_view host) const {
  if (!handle_ || host.empty()) {
    return false;
  }
  return fast_adblock_should_block_document_js(handle_.get(), host.data(),
                                               host.size());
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
