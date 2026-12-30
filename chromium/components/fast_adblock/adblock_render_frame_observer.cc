#include "components/fast_adblock/adblock_render_frame_observer.h"

#include <optional>
#include <string>

#include "components/fast_adblock/adblock_engine.h"
#include "content/public/renderer/render_frame.h"
#include "third_party/blink/public/platform/web_string.h"
#include "third_party/blink/public/platform/web_url.h"
#include "third_party/blink/public/web/web_document.h"
#include "third_party/blink/public/web/web_document_loader.h"
#include "third_party/blink/public/web/web_local_frame.h"
#include "third_party/blink/public/web/web_settings.h"
#include "third_party/blink/public/web/web_view.h"
#include "url/gurl.h"

namespace fast_adblock {

AdblockRenderFrameObserver::AdblockRenderFrameObserver(
    content::RenderFrame* render_frame)
    : content::RenderFrameObserver(render_frame) {}

AdblockRenderFrameObserver::~AdblockRenderFrameObserver() = default;

void AdblockRenderFrameObserver::ReadyToCommitNavigation(
    blink::WebDocumentLoader* document_loader) {
  if (!document_loader || !render_frame() || !render_frame()->IsMainFrame()) {
    return;
  }
  blink::WebView* web_view = render_frame()->GetWebView();
  if (!web_view || !web_view->GetSettings()) {
    return;
  }

  GURL url(document_loader->GetUrl());
  bool block_js = false;
  if (url.is_valid() && url.SchemeIsHTTPOrHTTPS()) {
    block_js = AdblockEngine::GetInstance()->ShouldBlockDocumentJs(url.host());
  }

  if (block_js) {
    web_view->GetSettings()->SetJavaScriptEnabled(false);
    disabled_js_ = true;
  } else if (disabled_js_) {
    // Restore JS only if this observer previously disabled it.
    web_view->GetSettings()->SetJavaScriptEnabled(true);
    disabled_js_ = false;
  }
}

void AdblockRenderFrameObserver::DidCreateDocumentElement() {
  if (!render_frame()) {
    return;
  }
  blink::WebLocalFrame* web_frame = render_frame()->GetWebFrame();
  if (!web_frame) {
    return;
  }
  blink::WebDocument doc = web_frame->GetDocument();
  GURL url(doc.Url());
  if (!url.is_valid() || !url.SchemeIsHTTPOrHTTPS()) {
    return;
  }

  std::optional<std::string> css =
      AdblockEngine::GetInstance()->GetCosmeticCss(
          url.host(), /*include_generic=*/false);
  if (!css || css->empty()) {
    return;
  }
  doc.InsertStyleSheet(blink::WebString::FromUTF8(*css));
}

void AdblockRenderFrameObserver::OnDestruct() {
  delete this;
}

}  // namespace fast_adblock
