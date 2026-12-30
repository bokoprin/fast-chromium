#include "components/fast_adblock/adblock_url_loader_throttle.h"

#include "components/fast_adblock/adblock_engine.h"
#include "base/memory/scoped_refptr.h"
#include "net/base/net_errors.h"
#include "net/http/http_response_headers.h"
#include "net/url_request/redirect_info.h"
#include "services/network/public/cpp/content_security_policy/content_security_policy.h"
#include "services/network/public/cpp/resource_request.h"
#include "services/network/public/mojom/content_security_policy.mojom.h"
#include "services/network/public/mojom/parsed_headers.mojom.h"
#include "services/network/public/mojom/url_response_head.mojom.h"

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

void AdblockURLLoaderThrottle::WillProcessResponse(
    const GURL& response_url,
    network::mojom::URLResponseHead* response_head,
    bool* defer) {
  if (!response_head || !response_url.SchemeIsHTTPOrHTTPS()) {
    return;
  }
  using Dest = network::mojom::RequestDestination;
  if (last_destination_ != Dest::kDocument &&
      last_destination_ != Dest::kIframe &&
      last_destination_ != Dest::kFrame) {
    return;
  }
  if (!AdblockEngine::GetInstance()->ShouldBlockDocumentJs(
          response_url.host())) {
    return;
  }
  // For iframes/frames, honor parent page allowlisting to avoid breaking
  // embeds inside allowlisted sites (e.g. github.com).
  if ((last_destination_ == Dest::kIframe ||
       last_destination_ == Dest::kFrame) &&
      initiator_url_.is_valid() && initiator_url_.SchemeIsHTTPOrHTTPS() &&
      !AdblockEngine::GetInstance()->ShouldBlockDocumentJs(
          initiator_url_.host())) {
    return;
  }
  if (!response_head->headers) {
    return;
  }
  constexpr char kCspValue[] = "script-src 'none'; object-src 'none'";
  auto cloned_headers = base::MakeRefCounted<net::HttpResponseHeaders>(
      response_head->headers->raw_headers());
  cloned_headers->AddHeader("Content-Security-Policy", kCspValue);
  response_head->headers = std::move(cloned_headers);

  if (response_head->parsed_headers) {
    auto policies = network::ParseContentSecurityPolicies(
        kCspValue, network::mojom::ContentSecurityPolicyType::kEnforce,
        network::mojom::ContentSecurityPolicySource::kHTTP, response_url);
    for (auto& policy : policies) {
      response_head->parsed_headers->content_security_policy.push_back(
          std::move(policy));
    }
  }
}

}  // namespace fast_adblock
