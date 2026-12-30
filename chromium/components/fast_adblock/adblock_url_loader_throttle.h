#ifndef COMPONENTS_FAST_ADBLOCK_ADBLOCK_URL_LOADER_THROTTLE_H_
#define COMPONENTS_FAST_ADBLOCK_ADBLOCK_URL_LOADER_THROTTLE_H_

#include "services/network/public/mojom/fetch_api.mojom-shared.h"
#include "third_party/blink/public/common/loader/url_loader_throttle.h"
#include "url/gurl.h"

namespace fast_adblock {

// Intercepts network requests before socket I/O and cancels ad/tracker URLs.
class AdblockURLLoaderThrottle : public blink::URLLoaderThrottle {
 public:
  explicit AdblockURLLoaderThrottle(const GURL& initiator_url);
  ~AdblockURLLoaderThrottle() override;

  // blink::URLLoaderThrottle:
  void WillStartRequest(network::ResourceRequest* request,
                        bool* defer) override;
  void WillRedirectRequest(
      net::RedirectInfo* redirect_info,
      const network::mojom::URLResponseHead& response_head,
      bool* defer,
      network::HttpRequestHeadersUpdateParams* headers_update_params) override;
  void WillProcessResponse(const GURL& response_url,
                           network::mojom::URLResponseHead* response_head,
                           bool* defer) override;

 private:
  GURL initiator_url_;
  network::mojom::RequestDestination last_destination_ =
      network::mojom::RequestDestination::kEmpty;
};

}  // namespace fast_adblock

#endif  // COMPONENTS_FAST_ADBLOCK_ADBLOCK_URL_LOADER_THROTTLE_H_
