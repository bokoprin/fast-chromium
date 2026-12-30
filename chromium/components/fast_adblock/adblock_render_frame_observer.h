#ifndef COMPONENTS_FAST_ADBLOCK_ADBLOCK_RENDER_FRAME_OBSERVER_H_
#define COMPONENTS_FAST_ADBLOCK_ADBLOCK_RENDER_FRAME_OBSERVER_H_

#include "content/public/renderer/render_frame_observer.h"

namespace fast_adblock {

// Enforces Zero-V8 mode (disabling JS per navigation outside allow_js.txt and
// always restoring it on allowed sites) and injects cosmetic CSS directly via
// Blink without spinning up a V8 isolated world.
class AdblockRenderFrameObserver : public content::RenderFrameObserver {
 public:
  explicit AdblockRenderFrameObserver(content::RenderFrame* render_frame);
  ~AdblockRenderFrameObserver() override;

  AdblockRenderFrameObserver(const AdblockRenderFrameObserver&) = delete;
  AdblockRenderFrameObserver& operator=(const AdblockRenderFrameObserver&) =
      delete;

  // content::RenderFrameObserver:
  void ReadyToCommitNavigation(
      blink::WebDocumentLoader* document_loader) override;
  void DidCreateDocumentElement() override;
  void OnDestruct() override;

 private:
  // Tracks whether this observer disabled JS on the WebView so we never
  // override user site settings when Turbo Mode is off.
  bool disabled_js_ = false;
};

}  // namespace fast_adblock

#endif  // COMPONENTS_FAST_ADBLOCK_ADBLOCK_RENDER_FRAME_OBSERVER_H_
