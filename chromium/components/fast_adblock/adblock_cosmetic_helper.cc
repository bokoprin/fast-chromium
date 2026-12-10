#include "components/fast_adblock/adblock_cosmetic_helper.h"

#include <string>

#include "base/functional/callback_helpers.h"
#include "base/json/string_escape.h"
#include "base/strings/utf_string_conversions.h"
#include "components/fast_adblock/adblock_engine.h"
#include "content/public/browser/render_frame_host.h"
#include "content/public/browser/web_contents.h"
#include "content/public/common/isolated_world_ids.h"
#include "url/gurl.h"

namespace fast_adblock {

namespace {
constexpr int32_t kFastAdblockIsolatedWorldId =
    content::ISOLATED_WORLD_ID_CONTENT_END;
}  // namespace

AdblockCosmeticHelper::AdblockCosmeticHelper(content::WebContents* web_contents)
    : content::WebContentsObserver(web_contents),
      content::WebContentsUserData<AdblockCosmeticHelper>(*web_contents) {}

AdblockCosmeticHelper::~AdblockCosmeticHelper() = default;

void AdblockCosmeticHelper::DOMContentLoaded(
    content::RenderFrameHost* render_frame_host) {
  if (!render_frame_host || !render_frame_host->IsRenderFrameLive()) {
    return;
  }
  const GURL& url = render_frame_host->GetLastCommittedURL();
  if (!url.is_valid() || !url.SchemeIsHTTPOrHTTPS()) {
    return;
  }

  auto css = AdblockEngine::GetInstance()->GetCosmeticCss(url.host(),
                                                          /*include_generic=*/false);
  if (!css || css->empty()) {
    return;
  }

  // Inject a single minimal <style> tag inside an isolated world.
  std::string escaped_css;
  base::EscapeJSONString(*css, /*put_in_quotes=*/true, &escaped_css);
  std::string script =
      "(() => {"
      "  if (document.getElementById('__fast_adblock_css')) return;"
      "  const s = document.createElement('style');"
      "  s.id = '__fast_adblock_css';"
      "  s.textContent = " + escaped_css + ";"
      "  (document.head || document.documentElement).appendChild(s);"
      "})();";

  render_frame_host->ExecuteJavaScriptInIsolatedWorld(
      base::UTF8ToUTF16(script), base::NullCallback(),
      kFastAdblockIsolatedWorldId);
}

WEB_CONTENTS_USER_DATA_KEY_IMPL(AdblockCosmeticHelper);

}  // namespace fast_adblock
