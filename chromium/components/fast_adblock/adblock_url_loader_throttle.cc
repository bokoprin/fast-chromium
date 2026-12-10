#include "components/fast_adblock/adblock_url_loader_throttle.h"

#include "components/fast_adblock/adblock_engine.h"
#include "net/base/net_errors.h"
#include "net/url_request/redirect_info.h"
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

  if (!initiator_url_.is_valid()) {
    if (request->request_initiator.has_value()) {
      initiator_url_ = request->request_initiator->GetURL();
    } else {
      initiator_url_ = request->site_for_cookies.RepresentativeUrl();
    }
  }

  if (AdblockEngine::GetInstance()->ShouldBlock(request->url, initiator_url_,
                                                request->destination)) {
    delegate_->CancelWithError(net::ERR_BLOCKED_BY_CLIENT, "FastAdblock");
  }
}

void AdblockURLLoaderThrottle::WillRedirectRequest(
    net::RedirectInfo* redirect_info,
    const network::mojom::URLResponseHead& response_head,
    bool* defer,
    network::HttpRequestHeadersUpdateParams* headers_update_params) {
  if (!redirect_info || !redirect_info->new_url.SchemeIsHTTPOrHTTPS()) {
    return;
  }
  if (AdblockEngine::GetInstance()->ShouldBlock(
          redirect_info->new_url, initiator_url_, last_destination_)) {
    delegate_->CancelWithError(net::ERR_BLOCKED_BY_CLIENT, "FastAdblock");
  }
}

}  // namespace fast_adblock
