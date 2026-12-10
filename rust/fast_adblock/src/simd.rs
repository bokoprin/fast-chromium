/// x86_64 AVX2 32-byte parallel ASCII lowercasing and ultra-fast pointer-based token scanning.
/// Uses compile-time `target_feature = "avx2"` fast path when built with `-C target-cpu=native`
/// (zero runtime CPUID check overhead), and avoids store-to-load forwarding stalls.
use crate::url::{fxhash_finalize, ALNUM_LOWER_LUT, FX_K};

/// Lowercases `src` into `dst` (caller guarantees `dst.len() >= src.len()`).
#[inline(always)]
pub unsafe fn lowercase_into(src: &[u8], dst: *mut u8) {
    #[cfg(all(target_arch = "x86_64", target_feature = "avx2"))]
    {
        if src.len() >= 32 {
            lowercase_into_avx2(src, dst);
            return;
        }
    }
    #[cfg(all(target_arch = "x86_64", not(target_feature = "avx2")))]
    {
        if src.len() >= 32 && is_x86_feature_detected!("avx2") {
            lowercase_into_avx2(src, dst);
            return;
        }
    }
    for i in 0..src.len() {
        *dst.add(i) = (*src.get_unchecked(i)).to_ascii_lowercase();
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn lowercase_into_avx2(src: &[u8], dst: *mut u8) {
    use std::arch::x86_64::*;

    let len = src.len();
    let ptr = src.as_ptr();
    let mut i = 0usize;

    let upper_a_minus_1 = _mm256_set1_epi8((b'A' - 1) as i8);
    let upper_z_plus_1 = _mm256_set1_epi8((b'Z' + 1) as i8);
    let bit_20 = _mm256_set1_epi8(0x20);

    while i + 32 <= len {
        let v = _mm256_loadu_si256(ptr.add(i) as *const __m256i);
        let ge_a = _mm256_cmpgt_epi8(v, upper_a_minus_1);
        let le_z = _mm256_cmpgt_epi8(upper_z_plus_1, v);
        let is_upper = _mm256_and_si256(ge_a, le_z);
        let lowered = _mm256_or_si256(v, _mm256_and_si256(is_upper, bit_20));
        _mm256_storeu_si256(dst.add(i) as *mut __m256i, lowered);
        i += 32;
    }

    while i < len {
        *dst.add(i) = (*ptr.add(i)).to_ascii_lowercase();
        i += 1;
    }
}

/// Scans `bytes` for alphanumeric tokens of length >= 3, invoking `on_token(fxhash)` for each.
/// Uses tight pointer-walking 256B `ALNUM_LOWER_LUT` with `tok_start` pointer tracking
/// (zero per-byte length counter, zero AVX2 delimiter-loop branch mispredictions).
#[inline(always)]
pub fn for_each_token_hash<F: FnMut(u64) -> bool>(bytes: &[u8], mut on_token: F) -> bool {
    let lut = ALNUM_LOWER_LUT.as_ptr();
    let mut p = bytes.as_ptr();
    let end = unsafe { p.add(bytes.len()) };

    unsafe {
        while p < end {
            // Skip delimiters
            let mut c = *lut.add(*p as usize);
            while c == 0 {
                p = p.add(1);
                if p == end {
                    return false;
                }
                c = *lut.add(*p as usize);
            }

            // Found start of an alphanumeric token
            let tok_start = p;
            let mut h: u64 = (c as u64).wrapping_mul(FX_K);
            p = p.add(1);

            while p < end {
                let c2 = *lut.add(*p as usize);
                if c2 == 0 {
                    break;
                }
                h = (h.rotate_left(5) ^ (c2 as u64)).wrapping_mul(FX_K);
                p = p.add(1);
            }

            if (p as usize - tok_start as usize) >= 3 && on_token(fxhash_finalize(h)) {
                return true;
            }
            if p < end {
                p = p.add(1);
            }
        }
    }
    false
}
