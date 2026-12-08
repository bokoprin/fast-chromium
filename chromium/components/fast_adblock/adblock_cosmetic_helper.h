#ifndef COMPONENTS_FAST_ADBLOCK_ADBLOCK_COSMETIC_HELPER_H_
#define COMPONENTS_FAST_ADBLOCK_ADBLOCK_COSMETIC_HELPER_H_

#include "content/public/browser/web_contents_observer.h"
#include "content/public/browser/web_contents_user_data.h"

namespace fast_adblock {

// Lightweight WebContentsObserver that injects domain-specific hiding CSS
// when a frame finishes committing a document.
class AdblockCosmeticHelper
    : public content::WebContentsObserver,
      public content::WebContentsUserData<AdblockCosmeticHelper> {
 public:
  ~AdblockCosmeticHelper() override;

  // content::WebContentsObserver:
  void DOMContentLoaded(content::RenderFrameHost* render_frame_host) override;

 private:
  friend class content::WebContentsUserData<AdblockCosmeticHelper>;
  explicit AdblockCosmeticHelper(content::WebContents* web_contents);

  WEB_CONTENTS_USER_DATA_KEY_DECL();
};

}  // namespace fast_adblock

#endif  // COMPONENTS_FAST_ADBLOCK_ADBLOCK_COSMETIC_HELPER_H_
