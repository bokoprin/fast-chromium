#ifndef FAST_ADBLOCK_FFI_H_
#define FAST_ADBLOCK_FFI_H_

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

typedef struct FastAdblockHandle FastAdblockHandle;

typedef enum FastAdblockResourceType {
  FAST_ADBLOCK_RESOURCE_OTHER = 0,
  FAST_ADBLOCK_RESOURCE_DOCUMENT = 1,
  FAST_ADBLOCK_RESOURCE_SUBDOCUMENT = 2,
  FAST_ADBLOCK_RESOURCE_SCRIPT = 3,
  FAST_ADBLOCK_RESOURCE_STYLESHEET = 4,
  FAST_ADBLOCK_RESOURCE_IMAGE = 5,
  FAST_ADBLOCK_RESOURCE_FONT = 6,
  FAST_ADBLOCK_RESOURCE_XHR = 7,
  FAST_ADBLOCK_RESOURCE_MEDIA = 8,
  FAST_ADBLOCK_RESOURCE_WEBSOCKET = 9,
  FAST_ADBLOCK_RESOURCE_PING = 10,
} FastAdblockResourceType;

// Bitmask flags for Turbo Mode (default-deny heavy subresources outside allowlist).
typedef enum FastAdblockTurboFlags {
  FAST_ADBLOCK_TURBO_OFF = 0,
  FAST_ADBLOCK_TURBO_BLOCK_SCRIPTS = 1 << 0,
  FAST_ADBLOCK_TURBO_BLOCK_FONTS = 1 << 1,
  FAST_ADBLOCK_TURBO_BLOCK_PINGS = 1 << 2,
  FAST_ADBLOCK_TURBO_BLOCK_3P_FRAMES = 1 << 3,
  FAST_ADBLOCK_TURBO_BLOCK_3P_IMAGES = 1 << 4,
  FAST_ADBLOCK_TURBO_ALL = (1 << 0) | (1 << 1) | (1 << 2) | (1 << 3),
} FastAdblockTurboFlags;

FastAdblockHandle* fast_adblock_init(void);
void fast_adblock_freeze(FastAdblockHandle* handle);
void fast_adblock_destroy(FastAdblockHandle* handle);

// Maps pre-compiled filters.bin via mmap(MAP_SHARED, PROT_READ).
int64_t fast_adblock_load_mmap(FastAdblockHandle* handle,
                               const char* path_cstr);

size_t fast_adblock_load_filter_text(FastAdblockHandle* handle,
                                     const char* text_ptr,
                                     size_t text_len);
int64_t fast_adblock_load_filter_file(FastAdblockHandle* handle,
                                      const char* path_cstr);

// Enables/configures Turbo Mode bitmask (call before fast_adblock_freeze).
void fast_adblock_set_turbo_mode(FastAdblockHandle* handle,
                                 uint32_t turbo_flags);

// Loads newline-separated JS-allowed domains from a file (e.g. allow_js.txt).
// Returns number of domains loaded, or -1 on error.
int64_t fast_adblock_load_js_allowlist_file(FastAdblockHandle* handle,
                                            const char* path_cstr);

// Adds a single domain (e.g. "github.com") to the JS allowlist.
void fast_adblock_add_js_allow_domain(FastAdblockHandle* handle,
                                      const char* domain_ptr,
                                      size_t domain_len);

bool fast_adblock_should_block(const FastAdblockHandle* handle,
                               const char* url_ptr,
                               size_t url_len,
                               const char* source_url_ptr,
                               size_t source_url_len,
                               uint32_t resource_type);

bool fast_adblock_should_block_document_js(const FastAdblockHandle* handle,
                                           const char* host_ptr,
                                           size_t host_len);

char* fast_adblock_cosmetic_css(const FastAdblockHandle* handle,
                                const char* host_ptr,
                                size_t host_len,
                                bool include_generic,
                                size_t* out_len);
void fast_adblock_free_string(char* ptr);

void fast_adblock_stats(const FastAdblockHandle* handle,
                        uint64_t* out_checked,
                        uint64_t* out_blocked,
                        uint64_t* out_rule_count);

#ifdef __cplusplus
}  // extern "C"
#endif

#endif  // FAST_ADBLOCK_FFI_H_
