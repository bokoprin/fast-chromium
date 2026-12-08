#include "components/fast_adblock/adblock_url_loader_throttle.h"

#include "components/fast_adblock/adblock_engine.h"
#include "net/base/net_errors.h"
#include "services/network/public/cpp/resource_request.h"

namespace fast_adblock {

AdblockURLLoaderThrottle::AdblockURLLoaderThrottle(const GURL& initiator_url)
    : initiator_url_(initiator_url) {}

AdblockURLLoaderThrottle::~AdblockURLLoaderThrottle() = default;

void AdblockURLLoaderThrottle::WillStartRequest(
    network::ResourceRequest* request,
    bool* defer) {
  if (!request || !request->url.SchemeIsHTTPOrHTTPS()) {
    return;
  }
  // Inline fast-skip for internal UI and extensions before touching AdblockEngine.
  if (initiator_url_.is_valid() &&
      (initiator_url_.SchemeIs("chrome") ||
       initiator_url_.SchemeIs("chrome-extension") ||
       initiator_url_.SchemeIs("devtools"))) {
    return;
  }

  last_destination_ = request->destination;

  const GURL* source_ptr = &initiator_url_;
  GURL fallback_source;
  if (!source_ptr->is_valid()) {
    if (request->request_initiator.has_value()) {
      fallback_source = request->request_initiator->GetURL();
      source_ptr = &fallback_source;
    } else {
      fallback_source = request->site_for_cookies.RepresentativeUrl();
      source_ptr = &fallback_source;
    }
  }

  if (AdblockEngine::GetInstance()->ShouldBlock(request->url, *source_ptr,
                                                request->destination)) {
    delegate_->CancelWithError(net::ERR_BLOCKED_BY_CLIENT, "FastAdblock");
  }
}

void AdblockURLLoaderThrottle::WillRedirectRequest(
    net::RedirectInfo* redirect_info,
    const network::mojom::URLResponseHead& response_head,
    bool* defer,
    std::vector<std::string>* to_be_removed_request_headers,
    net::HttpRequestHeaders* modified_request_headers,
    net::HttpRequestHeaders* modified_cors_exempt_request_headers) {
  if (!redirect_info || !redirect_info->new_url.SchemeIsHTTPOrHTTPS()) {
    return;
  }
  if (AdblockEngine::GetInstance()->ShouldBlock(
          redirect_info->new_url, initiator_url_, last_destination_)) {
    delegate_->CancelWithError(net::ERR_BLOCKED_BY_CLIENT, "FastAdblock");
  }
}

}  // namespace fast_adblock
