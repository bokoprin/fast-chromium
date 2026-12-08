/// Ultra-fast zero-allocation URL parsing, AVX2 lowercasing, and FxHash utilities.
use std::mem::MaybeUninit;

use crate::simd::lowercase_into;

pub const FX_K: u64 = 0x517cc1b727220a95;

pub static ALNUM_LOWER_LUT: [u8; 256] = {
    let mut lut = [0u8; 256];
    let mut i = 0usize;
    while i < 256 {
        let b = i as u8;
        if b >= b'0' && b <= b'9' {
            lut[i] = b;
        } else if b >= b'a' && b <= b'z' {
            lut[i] = b;
        } else if b >= b'A' && b <= b'Z' {
            lut[i] = b + 32;
        }
        i += 1;
    }
    lut
};

#[inline(always)]
pub fn fxhash_finalize(mut hash: u64) -> u64 {
    hash ^= hash >> 33;
    hash = hash.wrapping_mul(0xff51afd7ed558ccd);
    hash ^= hash >> 33;
    hash
}

#[inline(always)]
pub fn fxhash_ascii_lower(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0;
    for &b in bytes {
        let lb = b.to_ascii_lowercase() as u64;
        hash = (hash.rotate_left(5) ^ lb).wrapping_mul(FX_K);
    }
    fxhash_finalize(hash)
}

#[inline(always)]
pub fn fnv32_ascii_lower(bytes: &[u8]) -> u32 {
    let mut h: u32 = 0x811c9dc5;
    for &b in bytes {
        h ^= b.to_ascii_lowercase() as u32;
        h = h.wrapping_mul(0x01000193);
    }
    h
}

/// Uninitialized stack lowercasing backed by AVX2 32-byte parallel lowercaser.
#[inline(always)]
pub fn to_ascii_lower_uninit<'a, const N: usize>(
    input: &str,
    stack: &'a mut MaybeUninit<[u8; N]>,
    heap: &'a mut Vec<u8>,
) -> &'a str {
    let src = input.as_bytes();
    if src.len() <= N {
        let dst = stack.as_mut_ptr() as *mut u8;
        unsafe {
            lowercase_into(src, dst);
            std::str::from_utf8_unchecked(std::slice::from_raw_parts(dst, src.len()))
        }
    } else {
        heap.clear();
        heap.resize(src.len(), 0);
        unsafe {
            lowercase_into(src, heap.as_mut_ptr());
            std::str::from_utf8_unchecked(heap.as_slice())
        }
    }
}

#[inline(always)]
pub fn extract_raw_host_and_rest(raw: &str) -> Option<(&str, &str)> {
    let b = raw.as_bytes();
    let after_scheme = if b.len() > 8 && b[0..8].eq_ignore_ascii_case(b"https://") {
        &raw[8..]
    } else if b.len() > 7 && b[0..7].eq_ignore_ascii_case(b"http://") {
        &raw[7..]
    } else if b.len() > 6 && b[0..6].eq_ignore_ascii_case(b"wss://") {
        &raw[6..]
    } else if b.len() > 5 && b[0..5].eq_ignore_ascii_case(b"ws://") {
        &raw[5..]
    } else {
        return None;
    };

    let ab = after_scheme.as_bytes();
    let mut authority_end = ab.len();
    for (i, &c) in ab.iter().enumerate() {
        if c == b'/' || c == b'?' || c == b'#' {
            authority_end = i;
            break;
        }
    }
    let authority = &after_scheme[..authority_end];
    let host_port = match authority.rfind('@') {
        Some(idx) => &authority[idx + 1..],
        None => authority,
    };

    let host_raw = if host_port.starts_with('[') {
        host_port
            .find(']')
            .map(|i| &host_port[..=i])
            .unwrap_or(host_port)
    } else {
        match host_port.find(':') {
            Some(idx) => &host_port[..idx],
            None => host_port,
        }
    };

    Some((host_raw.trim_end_matches('.'), after_scheme))
}

#[derive(Debug, Clone, Copy)]
pub struct ParsedUrlSlice<'a> {
    pub raw: &'a str,
    pub host: &'a str,
    pub registrable_domain: &'a str,
    pub is_http: bool,
}

const MULTI_PART_TLDS: &[&str] = &[
    "co.jp", "ne.jp", "or.jp", "ac.jp", "go.jp", "ed.jp", "gr.jp", "lg.jp",
    "co.uk", "org.uk", "ac.uk", "gov.uk",
    "com.au", "net.au", "org.au",
    "com.cn", "net.cn", "org.cn",
    "com.tw", "com.hk", "com.sg", "com.br", "com.mx",
    "co.kr", "co.nz", "co.in", "co.za",
];

#[inline]
pub fn parse_url_slice(lower_raw: &str) -> ParsedUrlSlice<'_> {
    if let Some((host, _)) = extract_raw_host_and_rest(lower_raw) {
        let registrable_domain = extract_registrable_domain_slice(host);
        ParsedUrlSlice {
            raw: lower_raw,
            host,
            registrable_domain,
            is_http: true,
        }
    } else {
        ParsedUrlSlice {
            raw: lower_raw,
            host: "",
            registrable_domain: "",
            is_http: false,
        }
    }
}

#[inline]
pub fn extract_registrable_domain_slice(host: &str) -> &str {
    let bytes = host.as_bytes();
    if bytes.is_empty() || bytes[0] == b'[' {
        return host;
    }
    if bytes.iter().all(|&b| b.is_ascii_digit() || b == b'.') {
        return host;
    }

    let mut dot1 = None;
    let mut dot2 = None;
    let mut dot3 = None;
    for (i, &b) in bytes.iter().enumerate().rev() {
        if b == b'.' {
            if dot1.is_none() {
                dot1 = Some(i);
            } else if dot2.is_none() {
                dot2 = Some(i);
            } else {
                dot3 = Some(i);
                break;
            }
        }
    }

    let Some(d2) = dot2 else {
        return host;
    };

    let last_two = &host[d2 + 1..];
    if MULTI_PART_TLDS.contains(&last_two) {
        return match dot3 {
            Some(d3) => &host[d3 + 1..],
            None => host,
        };
    }

    last_two
}

#[inline(always)]
pub fn domain_matches(host: &str, domain: &str) -> bool {
    if host == domain {
        return true;
    }
    if host.len() > domain.len() && host.ends_with(domain) {
        return host.as_bytes()[host.len() - domain.len() - 1] == b'.';
    }
    false
}

#[inline(always)]
pub fn is_third_party(req_etld: &str, src_etld: &str) -> bool {
    if src_etld.is_empty() || req_etld.is_empty() {
        return false;
    }
    req_etld != src_etld
}

#[inline(always)]
pub fn for_each_host_suffix<'a, F: FnMut(&'a str) -> bool>(host: &'a str, mut f: F) -> bool {
    if host.is_empty() {
        return false;
    }
    if f(host) {
        return true;
    }
    let bytes = host.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'.' {
            let next = i + 1;
            if next < bytes.len() {
                let rem = &host[next..];
                if rem.as_bytes().contains(&b'.') && f(rem) {
                    return true;
                }
            }
        }
        i += 1;
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_zero_copy_url_parse() {
        let req = parse_url_slice("https://ads.doubleclick.net/pagead/js/adsbygoogle.js?v=1");
        let src = parse_url_slice("https://news.yahoo.co.jp/articles/12345");
        assert_eq!(req.host, "ads.doubleclick.net");
        assert_eq!(req.registrable_domain, "doubleclick.net");
        assert_eq!(src.registrable_domain, "yahoo.co.jp");
        assert!(is_third_party(req.registrable_domain, src.registrable_domain));

        let sub = parse_url_slice("https://cdn.news.yahoo.co.jp/app.js");
        assert!(!is_third_party(sub.registrable_domain, src.registrable_domain));
    }
}
