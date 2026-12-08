#define _GNU_SOURCE
#include <elf.h>
#include <link.h>
#include <stddef.h>
#include <stdint.h>
#include <sys/mman.h>

// 2 MiB x86_64 Transparent Huge Page boundary
#define HUGE_PAGE_SIZE (2UL * 1024UL * 1024UL)

static int advise_text_hugepage_cb(struct dl_phdr_info* info,
                                   size_t size,
                                   void* data) {
  (void)size;
  (void)data;

  // Empty dlpi_name identifies the main executable (chrome)
  if (!info || !info->dlpi_name || info->dlpi_name[0] != '\0') {
    return 0;
  }

  for (ElfW(Half) i = 0; i < info->dlpi_phnum; ++i) {
    const ElfW(Phdr)* phdr = &info->dlpi_phdr[i];
    if (phdr->p_type != PT_LOAD || !(phdr->p_flags & PF_X)) {
      continue;
    }

    uintptr_t seg_start = (uintptr_t)info->dlpi_addr + (uintptr_t)phdr->p_vaddr;
    uintptr_t seg_end = seg_start + (uintptr_t)phdr->p_memsz;

    // Align inward to 2 MiB boundaries so madvise(MADV_HUGEPAGE) never spills
    // past the executable .text segment.
    uintptr_t aligned_start =
        (seg_start + HUGE_PAGE_SIZE - 1UL) & ~(HUGE_PAGE_SIZE - 1UL);
    uintptr_t aligned_end = seg_end & ~(HUGE_PAGE_SIZE - 1UL);

    if (aligned_end > aligned_start) {
      size_t len = (size_t)(aligned_end - aligned_start);
      (void)madvise((void*)aligned_start, len, MADV_HUGEPAGE);
    }
  }
  return 1;
}

__attribute__((constructor)) static void fast_chromium_init_text_hugepages(
    void) {
  dl_iterate_phdr(advise_text_hugepage_cb, NULL);
}
