/// x86_64 AVX2 32-byte parallel ASCII lowercasing and delimiter-bitmask token scanning.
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
/// Uses AVX2 32-byte parallel delimiter classification for long URLs (>= 64 bytes) and
/// branch-minimal 256B LUT scalar scanning for short URLs.
#[inline(always)]
pub fn for_each_token_hash<F: FnMut(u64) -> bool>(bytes: &[u8], mut on_token: F) -> bool {
    #[cfg(all(target_arch = "x86_64", target_feature = "avx2"))]
    {
        if bytes.len() >= 64 {
            return unsafe { for_each_token_hash_avx2(bytes, on_token) };
        }
    }
    #[cfg(all(target_arch = "x86_64", not(target_feature = "avx2")))]
    {
        if bytes.len() >= 64 && is_x86_feature_detected!("avx2") {
            return unsafe { for_each_token_hash_avx2(bytes, on_token) };
        }
    }
    for_each_token_hash_scalar(bytes, &mut on_token)
}

#[inline(always)]
fn for_each_token_hash_scalar<F: FnMut(u64) -> bool>(bytes: &[u8], on_token: &mut F) -> bool {
    let mut h: u64 = 0;
    let mut tok_len: usize = 0;
    for &b in bytes {
        let c = unsafe { *ALNUM_LOWER_LUT.get_unchecked(b as usize) };
        if c != 0 {
            h = (h.rotate_left(5) ^ (c as u64)).wrapping_mul(FX_K);
            tok_len += 1;
        } else if tok_len != 0 {
            if tok_len >= 3 && on_token(fxhash_finalize(h)) {
                return true;
            }
            h = 0;
            tok_len = 0;
        }
    }
    if tok_len >= 3 && on_token(fxhash_finalize(h)) {
        return true;
    }
    false
}

/// AVX2 32-byte parallel delimiter mask (tzcnt jump, zero store-to-load forwarding stall).
#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn for_each_token_hash_avx2<F: FnMut(u64) -> bool>(bytes: &[u8], mut on_token: F) -> bool {
    use std::arch::x86_64::*;

    let len = bytes.len();
    let ptr = bytes.as_ptr();
    let mut offset = 0usize;

    let d0 = _mm256_set1_epi8((b'0' - 1) as i8);
    let d9 = _mm256_set1_epi8((b'9' + 1) as i8);
    let la = _mm256_set1_epi8((b'a' - 1) as i8);
    let lz = _mm256_set1_epi8((b'z' + 1) as i8);
    let ua = _mm256_set1_epi8((b'A' - 1) as i8);
    let uz = _mm256_set1_epi8((b'Z' + 1) as i8);

    let mut cur_h: u64 = 0;
    let mut cur_len: usize = 0;

    while offset + 32 <= len {
        let v = _mm256_loadu_si256(ptr.add(offset) as *const __m256i);

        let is_digit = _mm256_and_si256(_mm256_cmpgt_epi8(v, d0), _mm256_cmpgt_epi8(d9, v));
        let is_lower = _mm256_and_si256(_mm256_cmpgt_epi8(v, la), _mm256_cmpgt_epi8(lz, v));
        let is_upper = _mm256_and_si256(_mm256_cmpgt_epi8(v, ua), _mm256_cmpgt_epi8(uz, v));

        let is_alnum = _mm256_or_si256(is_digit, _mm256_or_si256(is_lower, is_upper));
        let mut delim_mask = !(_mm256_movemask_epi8(is_alnum) as u32);

        let mut pos = 0usize;
        while delim_mask != 0 {
            let delim_pos = delim_mask.trailing_zeros() as usize;
            for j in pos..delim_pos {
                let c = (*ptr.add(offset + j)).to_ascii_lowercase() as u64;
                cur_h = (cur_h.rotate_left(5) ^ c).wrapping_mul(FX_K);
                cur_len += 1;
            }
            if cur_len >= 3 && on_token(fxhash_finalize(cur_h)) {
                return true;
            }
            cur_h = 0;
            cur_len = 0;
            pos = delim_pos + 1;
            delim_mask &= delim_mask - 1;
        }

        for j in pos..32 {
            let c = (*ptr.add(offset + j)).to_ascii_lowercase() as u64;
            cur_h = (cur_h.rotate_left(5) ^ c).wrapping_mul(FX_K);
            cur_len += 1;
        }

        offset += 32;
    }

    for &b in &bytes[offset..] {
        let c = *ALNUM_LOWER_LUT.get_unchecked(b as usize);
        if c != 0 {
            cur_h = (cur_h.rotate_left(5) ^ (c as u64)).wrapping_mul(FX_K);
            cur_len += 1;
        } else if cur_len != 0 {
            if cur_len >= 3 && on_token(fxhash_finalize(cur_h)) {
                return true;
            }
            cur_h = 0;
            cur_len = 0;
        }
    }

    if cur_len >= 3 && on_token(fxhash_finalize(cur_h)) {
        return true;
    }
    false
}
