#include "components/fast_adblock/turbo_hover_prefetch.h"

#include <algorithm>
#include <array>
#include <optional>
#include <string>
#include <string_view>

#include "base/environment.h"
#include "base/functional/bind.h"
#include "base/strings/string_util.h"
#include "base/unguessable_token.h"
#include "components/fast_adblock/adblock_engine.h"
#include "content/public/browser/browser_context.h"
#include "content/public/browser/render_frame_host.h"
#include "content/public/browser/storage_partition.h"
#include "content/public/browser/web_contents.h"
#include "mojo/public/cpp/bindings/pending_remote.h"
#include "net/base/isolation_info.h"
#include "net/base/load_flags.h"
#include "net/base/network_anonymization_key.h"
#include "net/base/schemeful_site.h"
#include "net/cookies/site_for_cookies.h"
#include "net/http/http_response_headers.h"
#include "net/traffic_annotation/network_traffic_annotation.h"
#include "services/network/public/cpp/resource_request.h"
#include "services/network/public/cpp/shared_url_loader_factory.h"
#include "services/network/public/cpp/simple_url_loader.h"
#include "services/network/public/mojom/fetch_api.mojom-shared.h"
#include "services/network/public/mojom/network_context.mojom.h"
#include "services/network/public/mojom/url_response_head.mojom.h"
#include "url/origin.h"

namespace fast_adblock {

namespace {

constexpr base::TimeDelta kHoverDebounce = base::Milliseconds(65);
constexpr base::TimeDelta kCooldown = base::Seconds(30);
constexpr size_t kMaxRecentUrls = 32;
constexpr size_t kMaxPrefetchBytes = 512 * 1024;

constexpr net::NetworkTrafficAnnotationTag kHoverPrefetchAnnotation =
    net::DefineNetworkTrafficAnnotation("fast_chromium_hover_prefetch", R"(
        semantics {
          sender: "Fast-Chromium TurboHoverPrefetch"
          description: "Preconnects and optionally prefetches HTML on link hover."
          trigger: "User hovers over a hyperlink for at least 65 ms."
          data: "Target URL only."
          destination: WEBSITE
        }
        policy {
          cookies_allowed: YES
          setting: "Controlled by FAST_CHROMIUM_TURBO / FAST_CHROMIUM_HOVER_PREFETCH."
          policy_exception_justification: "User-initiated local optimization."
        })");

bool HasBlockedKeyword(std::string_view text) {
  static constexpr std::array<std::string_view, 11> kKeywords = {
      "logout",    "signout",  "sign_out", "sign-out",
      "delete",    "remove",   "checkout", "buy",
      "download",  "unsubscribe", "cancel",
  };
  const std::string lower = base::ToLowerASCII(text);
  for (std::string_view kw : kKeywords) {
    if (lower.find(kw) != std::string::npos) {
      return true;
    }
  }
  return false;
}

bool HasNonHtmlExtension(std::string_view path) {
  static constexpr std::array<std::string_view, 17> kExtensions = {
      ".zip", ".7z",  ".tar", ".gz",  ".exe",  ".msi",
      ".dmg", ".iso", ".pdf", ".mp4", ".mkv",  ".mp3",
      ".png", ".jpg", ".jpeg", ".gif", ".webp",
  };
  const std::string lower = base::ToLowerASCII(path);
  for (std::string_view ext : kExtensions) {
    if (lower.ends_with(ext)) {
      return true;
    }
  }
  return false;
}

GURL StripRef(const GURL& url) {
  if (!url.has_ref()) {
    return url;
  }
  GURL::Replacements rep;
  rep.ClearRef();
  return url.ReplaceComponents(rep);
}

bool IsHtmlPrefetchEnvEnabled() {
  auto env = base::Environment::Create();
  if (env->GetVar("FAST_CHROMIUM_TURBO") == "1") {
    return true;
  }
  if (env->GetVar("FAST_CHROMIUM_HOVER_PREFETCH") == "1") {
    return true;
  }
  return false;
}

}  // namespace

WEB_CONTENTS_USER_DATA_KEY_IMPL(TurboHoverPrefetch);

TurboHoverPrefetch::TurboHoverPrefetch(content::WebContents* web_contents)
    : content::WebContentsObserver(web_contents),
      content::WebContentsUserData<TurboHoverPrefetch>(*web_contents),
      html_prefetch_enabled_(IsHtmlPrefetchEnvEnabled()) {}

TurboHoverPrefetch::~TurboHoverPrefetch() = default;

void TurboHoverPrefetch::WebContentsDestroyed() {
  debounce_timer_.Stop();
  active_loader_.reset();
}

void TurboHoverPrefetch::OnHoverUrlChanged(const GURL& url) {
  debounce_timer_.Stop();
  pending_url_ = url;

  if (!ShouldPrefetchUrl(url)) {
    return;
  }
  const std::string key = StripRef(url).spec();
  if (WasRecentlyPrefetched(key)) {
    return;
  }
  debounce_timer_.Start(FROM_HERE, kHoverDebounce,
                        base::BindOnce(&TurboHoverPrefetch::TriggerPrefetch,
                                       base::Unretained(this)));
}

bool TurboHoverPrefetch::ShouldPrefetchUrl(const GURL& url) const {
  if (!web_contents() || !url.is_valid() || !url.SchemeIsHTTPOrHTTPS()) {
    return false;
  }
  const GURL current_url = web_contents()->GetLastCommittedURL();
  if (current_url.is_valid() && StripRef(url) == StripRef(current_url)) {
    return false;
  }
  if (HasBlockedKeyword(url.path()) || HasBlockedKeyword(url.query())) {
    return false;
  }
  if (HasNonHtmlExtension(url.path())) {
    return false;
  }
  if (AdblockEngine::GetInstance()->ShouldBlock(
          url, current_url, network::mojom::RequestDestination::kDocument)) {
    return false;
  }
  return true;
}

bool TurboHoverPrefetch::WasRecentlyPrefetched(const std::string& key) {
  const base::TimeTicks now = base::TimeTicks::Now();
  while (!recent_urls_.empty() && now - recent_urls_.front().second > kCooldown) {
    recent_urls_.pop_front();
  }
  for (const auto& entry : recent_urls_) {
    if (entry.first == key && now - entry.second <= kCooldown) {
      return true;
    }
  }
  return false;
}

void TurboHoverPrefetch::RecordPrefetched(const std::string& key) {
  recent_urls_.erase(
      std::remove_if(recent_urls_.begin(), recent_urls_.end(),
                     [&key](const auto& e) { return e.first == key; }),
      recent_urls_.end());
  recent_urls_.emplace_back(key, base::TimeTicks::Now());
  while (recent_urls_.size() > kMaxRecentUrls) {
    recent_urls_.pop_front();
  }
}

void TurboHoverPrefetch::TriggerPrefetch() {
  if (!web_contents() || !ShouldPrefetchUrl(pending_url_)) {
    return;
  }
  const GURL target_url = StripRef(pending_url_);
  const std::string key = target_url.spec();
  if (WasRecentlyPrefetched(key)) {
    return;
  }
  RecordPrefetched(key);

  content::RenderFrameHost* rfh = web_contents()->GetPrimaryMainFrame();
  if (!rfh) {
    return;
  }
  content::StoragePartition* partition = rfh->GetStoragePartition();
  if (!partition) {
    return;
  }

  // 1. Preconnect socket (always active in all modes).
  if (network::mojom::NetworkContext* net_ctx = partition->GetNetworkContext()) {
    net::SchemefulSite site(target_url);
    net_ctx->PreconnectSockets(
        /*num_streams=*/1, target_url,
        network::mojom::CredentialsMode::kInclude,
        net::NetworkAnonymizationKey::CreateSameSite(site),
        /*network_restrictions_id=*/base::UnguessableToken::Null(),
        net::MutableNetworkTrafficAnnotationTag(kHoverPrefetchAnnotation),
        /*keepalive_config=*/std::nullopt, mojo::NullRemote());
  }

  // 2. HTML-only lightweight prefetch:
  //    Restrict to same-site, query-free, non-incognito navigations so cookies
  //    are never leaked cross-site and cache keys match the real navigation.
  content::BrowserContext* browser_context =
      web_contents()->GetBrowserContext();
  if (!html_prefetch_enabled_ || !browser_context ||
      browser_context->IsOffTheRecord() || target_url.has_query()) {
    return;
  }
  const GURL current_url = web_contents()->GetLastCommittedURL();
  if (!current_url.is_valid() ||
      net::SchemefulSite(current_url) != net::SchemefulSite(target_url)) {
    return;
  }

  auto loader_factory = partition->GetURLLoaderFactoryForBrowserProcess();
  if (!loader_factory) {
    return;
  }

  const url::Origin origin = url::Origin::Create(target_url);
  const net::SiteForCookies site_for_cookies =
      net::SiteForCookies::FromOrigin(origin);

  auto req = std::make_unique<network::ResourceRequest>();
  req->url = target_url;
  req->method = "GET";
  req->load_flags = net::LOAD_PREFETCH;
  req->destination = network::mojom::RequestDestination::kDocument;
  req->credentials_mode = network::mojom::CredentialsMode::kInclude;
  req->site_for_cookies = site_for_cookies;
  req->trusted_params.emplace();
  req->trusted_params->isolation_info = net::IsolationInfo::Create(
      net::IsolationInfo::RequestType::kMainFrame, origin, origin,
      site_for_cookies);
  req->headers.SetHeader("Purpose", "prefetch");

  // Cancel any previous in-flight hover prefetch.
  active_loader_ =
      network::SimpleURLLoader::Create(std::move(req), kHoverPrefetchAnnotation);
  active_loader_->SetOnRedirectCallback(base::BindRepeating(
      &TurboHoverPrefetch::OnRedirect, base::Unretained(this)));
  active_loader_->SetOnResponseStartedCallback(base::BindOnce(
      &TurboHoverPrefetch::OnResponseStarted, base::Unretained(this)));
  active_loader_->DownloadToString(
      loader_factory.get(),
      base::BindOnce(&TurboHoverPrefetch::OnPrefetchComplete,
                     base::Unretained(this)),
      kMaxPrefetchBytes);
}

void TurboHoverPrefetch::OnRedirect(
    const GURL& /*url_before_redirect*/,
    const net::RedirectInfo& redirect_info,
    const network::mojom::URLResponseHead& /*response_head*/,
    std::vector<std::string>* /*to_be_removed_headers*/) {
  if (!ShouldPrefetchUrl(redirect_info.new_url) ||
      redirect_info.new_url.has_query()) {
    active_loader_.reset();
  }
}

void TurboHoverPrefetch::OnResponseStarted(
    const GURL& /*final_url*/,
    const network::mojom::URLResponseHead& response_head) {
  if (!response_head.headers) {
    return;
  }
  std::string mime_type;
  if (response_head.headers->GetMimeType(&mime_type) &&
      !base::EqualsCaseInsensitiveASCII(mime_type, "text/html")) {
    active_loader_.reset();
  }
}

void TurboHoverPrefetch::OnPrefetchComplete(std::optional<std::string> body) {
  (void)body;
  active_loader_.reset();
}

}  // namespace fast_adblock
