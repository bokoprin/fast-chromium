#ifndef COMPONENTS_FAST_ADBLOCK_TURBO_HOVER_PREFETCH_H_
#define COMPONENTS_FAST_ADBLOCK_TURBO_HOVER_PREFETCH_H_

#include <list>
#include <memory>
#include <optional>
#include <string>
#include <utility>

#include "base/time/time.h"
#include "base/timer/timer.h"
#include "content/public/browser/web_contents_observer.h"
#include "content/public/browser/web_contents_user_data.h"
#include "net/url_request/redirect_info.h"
#include "services/network/public/mojom/url_response_head.mojom-forward.h"
#include "url/gurl.h"

namespace network {
class SimpleURLLoader;
}  // namespace network

namespace fast_adblock {

// Lightweight hover-triggered Preconnect + HTML-only prefetch (max 512 KiB).
// Keeps Renderer completely free of JS listeners so Zero-V8 mode stays intact.
class TurboHoverPrefetch
    : public content::WebContentsObserver,
      public content::WebContentsUserData<TurboHoverPrefetch> {
 public:
  ~TurboHoverPrefetch() override;

  TurboHoverPrefetch(const TurboHoverPrefetch&) = delete;
  TurboHoverPrefetch& operator=(const TurboHoverPrefetch&) = delete;

  void OnHoverUrlChanged(const GURL& url);

  // content::WebContentsObserver:
  void WebContentsDestroyed() override;

 private:
  friend class content::WebContentsUserData<TurboHoverPrefetch>;

  explicit TurboHoverPrefetch(content::WebContents* web_contents);

  bool ShouldPrefetchUrl(const GURL& url) const;
  bool WasRecentlyPrefetched(const std::string& key);
  void RecordPrefetched(const std::string& key);
  void TriggerPrefetch();
  void OnRedirect(const GURL& url_before_redirect,
                  const net::RedirectInfo& redirect_info,
                  const network::mojom::URLResponseHead& response_head,
                  std::vector<std::string>* to_be_removed_headers);
  void OnResponseStarted(const GURL& final_url,
                         const network::mojom::URLResponseHead& response_head);
  void OnPrefetchComplete(std::optional<std::string> body);

  base::OneShotTimer debounce_timer_;
  GURL pending_url_;
  std::unique_ptr<network::SimpleURLLoader> active_loader_;
  std::list<std::pair<std::string, base::TimeTicks>> recent_urls_;
  bool html_prefetch_enabled_ = false;

  WEB_CONTENTS_USER_DATA_KEY_DECL();
};

}  // namespace fast_adblock

#endif  // COMPONENTS_FAST_ADBLOCK_TURBO_HOVER_PREFETCH_H_
