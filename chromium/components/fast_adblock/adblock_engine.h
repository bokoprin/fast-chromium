#ifndef COMPONENTS_FAST_ADBLOCK_ADBLOCK_ENGINE_H_
#define COMPONENTS_FAST_ADBLOCK_ADBLOCK_ENGINE_H_

#include <cstdint>
#include <memory>
#include <optional>
#include <string>
#include <string_view>

#include "base/no_destructor.h"
#include "services/network/public/mojom/fetch_api.mojom-shared.h"
#include "url/gurl.h"

struct FastAdblockHandle;

namespace fast_adblock {

struct EngineStats {
  uint64_t checked = 0;
  uint64_t blocked = 0;
  uint64_t rule_count = 0;
};

// Process-wide thread-safe singleton wrapping the Rust fast_adblock engine.
class AdblockEngine {
 public:
  static AdblockEngine* GetInstance();

  AdblockEngine(const AdblockEngine&) = delete;
  AdblockEngine& operator=(const AdblockEngine&) = delete;

  // Returns true if |url| should be blocked for |source_url|.
  // Safe to call concurrently from IO / UI / Network threads.
  bool ShouldBlock(const GURL& url,
                   const GURL& source_url,
                   network::mojom::RequestDestination destination) const;

  // Returns true if inline/document JS should be blocked for |host| in Turbo Mode.
  bool ShouldBlockDocumentJs(std::string_view host) const;

  // Returns a domain-specific cosmetic hiding stylesheet, or std::nullopt.
  std::optional<std::string> GetCosmeticCss(std::string_view host,
                                            bool include_generic = false) const;

  EngineStats GetStats() const;

 private:
  friend class base::NoDestructor<AdblockEngine>;

  AdblockEngine();
  ~AdblockEngine();

  void LoadFiltersFromConfigDir();

  std::unique_ptr<FastAdblockHandle, void (*)(FastAdblockHandle*)> handle_;
};

}  // namespace fast_adblock

#endif  // COMPONENTS_FAST_ADBLOCK_ADBLOCK_ENGINE_H_
