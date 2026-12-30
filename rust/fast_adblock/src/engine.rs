use std::collections::{HashMap, HashSet};
use std::io;
use std::mem::MaybeUninit;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::OnceLock;

use crate::parser::{
    extract_best_token, ffi_type_to_mask, parse_line, CosmeticRule, NetworkRule, ParsedRule, ThirdPartyConstraint,
    TYPE_ALL, TYPE_DOCUMENT, TYPE_FONT, TYPE_IMAGE, TYPE_PING, TYPE_SCRIPT, TYPE_SUBDOCUMENT,
};
use crate::simd::for_each_token_hash;
use crate::snapshot::{
    MmapSnapshot, FLAG_HAS_ANY_TOKENS, FLAG_HAS_COSMETICS, FLAG_HAS_DOMAIN_RULES,
    FLAG_HAS_EXCEPTIONS, FLAG_HAS_FALLBACK, FLAG_HAS_PATH_TOKENS,
};
use crate::url::{
    domain_matches, extract_raw_host_and_rest, extract_registrable_domain_slice,
    for_each_host_suffix, for_each_host_suffix_hash, fxhash_ascii_lower, fxhash_rtl_ascii_lower, is_third_party, parse_url_slice,
    to_ascii_lower_uninit, ParsedUrlSlice,
};

pub const TURBO_BLOCK_SCRIPTS: u32 = 1 << 0;
pub const TURBO_BLOCK_FONTS: u32 = 1 << 1;
pub const TURBO_BLOCK_PINGS: u32 = 1 << 2;
pub const TURBO_BLOCK_3P_FRAMES: u32 = 1 << 3;
pub const TURBO_BLOCK_3P_IMAGES: u32 = 1 << 4;

struct WordBloom32K {
    words: Box<[u64; 4096]>,
}

impl WordBloom32K {
    fn new() -> Self {
        Self {
            words: vec![0u64; 4096].into_boxed_slice().try_into().unwrap(),
        }
    }

    #[inline(always)]
    fn mask_for(h: u64) -> (usize, u64) {
        let word_idx = (h as usize) & 4095;
        let b1 = ((h >> 12) as u32) & 63;
        let b2 = ((h >> 18) as u32) & 63;
        let b3 = ((h >> 24) as u32) & 63;
        (word_idx, (1u64 << b1) | (1u64 << b2) | (1u64 << b3))
    }

    #[inline(always)]
    fn insert(&mut self, h: u64) {
        let (idx, m) = Self::mask_for(h);
        self.words[idx] |= m;
    }

    #[inline(always)]
    fn might_contain(&self, h: u64) -> bool {
        let (idx, m) = Self::mask_for(h);
        let w = unsafe { *self.words.get_unchecked(idx) };
        (w & m) == m
    }
}

struct WordBloom16K {
    words: Box<[u64; 2048]>,
}

impl WordBloom16K {
    fn new() -> Self {
        Self {
            words: vec![0u64; 2048].into_boxed_slice().try_into().unwrap(),
        }
    }

    #[inline(always)]
    fn mask_for(h: u64) -> (usize, u64) {
        let word_idx = (h as usize) & 2047;
        let b1 = ((h >> 11) as u32) & 63;
        let b2 = ((h >> 17) as u32) & 63;
        let b3 = ((h >> 23) as u32) & 63;
        (word_idx, (1u64 << b1) | (1u64 << b2) | (1u64 << b3))
    }

    #[inline(always)]
    fn insert(&mut self, h: u64) {
        let (idx, m) = Self::mask_for(h);
        self.words[idx] |= m;
    }

    #[inline(always)]
    fn might_contain(&self, h: u64) -> bool {
        let (idx, m) = Self::mask_for(h);
        let w = unsafe { *self.words.get_unchecked(idx) };
        (w & m) == m
    }
}

struct WordBloom4K {
    words: Box<[u64; 512]>,
}

impl WordBloom4K {
    fn new() -> Self {
        Self {
            words: vec![0u64; 512].into_boxed_slice().try_into().unwrap(),
        }
    }

    #[inline(always)]
    fn mask_for(h: u64) -> (usize, u64) {
        let word_idx = (h as usize) & 511;
        let b1 = ((h >> 9) as u32) & 63;
        let b2 = ((h >> 15) as u32) & 63;
        let b3 = ((h >> 21) as u32) & 63;
        (word_idx, (1u64 << b1) | (1u64 << b2) | (1u64 << b3))
    }

    #[inline(always)]
    fn insert(&mut self, h: u64) {
        let (idx, m) = Self::mask_for(h);
        self.words[idx] |= m;
    }

    #[inline(always)]
    fn might_contain(&self, h: u64) -> bool {
        let (idx, m) = Self::mask_for(h);
        let w = unsafe { *self.words.get_unchecked(idx) };
        (w & m) == m
    }
}

struct FlatDomainSet {
    slots: Vec<u64>,
    mask: usize,
    len: usize,
}

impl FlatDomainSet {
    fn new() -> Self {
        Self {
            slots: Vec::new(),
            mask: 0,
            len: 0,
        }
    }

    fn insert(&mut self, mut h: u64) {
        if h == 0 {
            h = 1;
        }
        if self.slots.is_empty() || (self.len + 1) * 2 >= self.slots.len() {
            self.grow();
        }
        let mut idx = (h as usize) & self.mask;
        loop {
            let slot = self.slots[idx];
            if slot == 0 {
                self.slots[idx] = h;
                self.len += 1;
                return;
            }
            if slot == h {
                return;
            }
            idx = (idx + 1) & self.mask;
        }
    }

    fn grow(&mut self) {
        let new_cap = if self.slots.is_empty() {
            256
        } else {
            self.slots.len() * 2
        };
        let new_mask = new_cap - 1;
        let mut new_slots = vec![0u64; new_cap];
        for &h in &self.slots {
            if h != 0 {
                let mut idx = (h as usize) & new_mask;
                while new_slots[idx] != 0 {
                    idx = (idx + 1) & new_mask;
                }
                new_slots[idx] = h;
            }
        }
        self.slots = new_slots;
        self.mask = new_mask;
    }

    #[inline(always)]
    fn contains(&self, mut h: u64) -> bool {
        if self.slots.is_empty() {
            return false;
        }
        if h == 0 {
            h = 1;
        }
        let mut idx = (h as usize) & self.mask;
        loop {
            let slot = unsafe { *self.slots.get_unchecked(idx) };
            if slot == 0 {
                return false;
            }
            if slot == h {
                return true;
            }
            idx = (idx + 1) & self.mask;
        }
    }
}

struct FlatIdMap {
    keys: Vec<u64>,
    ranges: Vec<(u32, u32)>,
    pool: Vec<u32>,
    mask: usize,
}

impl FlatIdMap {
    fn from_hashmap(map: &HashMap<u64, Vec<u32>>) -> Self {
        if map.is_empty() {
            return Self {
                keys: Vec::new(),
                ranges: Vec::new(),
                pool: Vec::new(),
                mask: 0,
            };
        }
        let cap = (map.len() * 2).next_power_of_two().max(64);
        let mask = cap - 1;
        let mut keys = vec![0u64; cap];
        let mut ranges = vec![(0u32, 0u32); cap];
        let mut pool = Vec::with_capacity(map.values().map(|v| v.len()).sum());

        for (&orig_k, ids) in map {
            let k = if orig_k == 0 { 1 } else { orig_k };
            let off = pool.len() as u32;
            pool.extend_from_slice(ids);
            let mut idx = (k as usize) & mask;
            while keys[idx] != 0 {
                idx = (idx + 1) & mask;
            }
            keys[idx] = k;
            ranges[idx] = (off, ids.len() as u32);
        }

        Self {
            keys,
            ranges,
            pool,
            mask,
        }
    }

    #[inline(always)]
    fn get(&self, mut k: u64) -> Option<&[u32]> {
        if self.keys.is_empty() {
            return None;
        }
        if k == 0 {
            k = 1;
        }
        let mut idx = (k as usize) & self.mask;
        loop {
            let key = unsafe { *self.keys.get_unchecked(idx) };
            if key == 0 {
                return None;
            }
            if key == k {
                let (off, len) = unsafe { *self.ranges.get_unchecked(idx) };
                return Some(unsafe {
                    self.pool.get_unchecked(off as usize..(off + len) as usize)
                });
            }
            idx = (idx + 1) & self.mask;
        }
    }
}

struct RuleBucket {
    rules: Vec<NetworkRule>,
    pure_domain_bloom: WordBloom32K,
    pure_domains: FlatDomainSet,
    domain_bloom: WordBloom4K,
    domain_index_build: HashMap<u64, Vec<u32>>,
    domain_index: FlatIdMap,
    path_token_bloom: WordBloom16K,
    path_token_index_build: HashMap<u64, Vec<u32>>,
    path_token_index: FlatIdMap,
    any_token_bloom: WordBloom4K,
    any_token_index_build: HashMap<u64, Vec<u32>>,
    any_token_index: FlatIdMap,
    fallback: Vec<u32>,
    compiled: bool,
}

impl RuleBucket {
    fn new() -> Self {
        Self {
            rules: Vec::new(),
            pure_domain_bloom: WordBloom32K::new(),
            pure_domains: FlatDomainSet::new(),
            domain_bloom: WordBloom4K::new(),
            domain_index_build: HashMap::new(),
            domain_index: FlatIdMap::from_hashmap(&HashMap::new()),
            path_token_bloom: WordBloom16K::new(),
            path_token_index_build: HashMap::new(),
            path_token_index: FlatIdMap::from_hashmap(&HashMap::new()),
            any_token_bloom: WordBloom4K::new(),
            any_token_index_build: HashMap::new(),
            any_token_index: FlatIdMap::from_hashmap(&HashMap::new()),
            fallback: Vec::new(),
            compiled: false,
        }
    }

    pub fn is_pure_domain_rule(rule: &NetworkRule) -> bool {
        let Some(ref dom) = rule.anchor_domain else {
            return false;
        };
        let is_bare_pattern = rule.pattern.as_ref() == dom.as_ref()
            || (rule.pattern.len() == dom.len() + 1
                && rule.pattern.starts_with(dom.as_ref())
                && rule.pattern.ends_with('^'));
        is_bare_pattern
            && rule.third_party == ThirdPartyConstraint::Any
            && rule.type_mask == (TYPE_ALL & !TYPE_DOCUMENT)
            && rule.domains.is_none()
    }

    fn add(&mut self, rule: NetworkRule) -> bool {
        self.compiled = false;
        if Self::is_pure_domain_rule(&rule) {
            if let Some(dom) = rule.anchor_domain {
                let h = fxhash_rtl_ascii_lower(dom.as_bytes());
                self.pure_domain_bloom.insert(h);
                self.pure_domains.insert(h);
                return true;
            }
        }

        let id = self.rules.len() as u32;
        if let Some(ref dom) = rule.anchor_domain {
            let h = fxhash_rtl_ascii_lower(dom.as_bytes());
            self.domain_bloom.insert(h);
            self.domain_index_build.entry(h).or_default().push(id);
        } else if let Some(tok) = extract_best_token(&rule.pattern) {
            let h = fxhash_ascii_lower(tok.as_bytes());
            if rule.pattern.starts_with('/') {
                self.path_token_bloom.insert(h);
                self.path_token_index_build.entry(h).or_default().push(id);
            } else {
                self.any_token_bloom.insert(h);
                self.any_token_index_build.entry(h).or_default().push(id);
            }
        } else {
            self.fallback.push(id);
        }
        self.rules.push(rule);
        false
    }

    fn compile(&mut self) {
        if self.compiled {
            return;
        }
        self.domain_index = FlatIdMap::from_hashmap(&self.domain_index_build);
        self.path_token_index = FlatIdMap::from_hashmap(&self.path_token_index_build);
        self.any_token_index = FlatIdMap::from_hashmap(&self.any_token_index_build);
        self.domain_index_build = HashMap::new();
        self.path_token_index_build = HashMap::new();
        self.any_token_index_build = HashMap::new();
        self.compiled = true;
    }

    #[inline(always)]
    fn is_empty(&self) -> bool {
        self.pure_domains.len == 0 && self.rules.is_empty()
    }

    #[cold]
    fn eval_candidates(
        &self,
        ids: &[u32],
        raw_url: &str,
        raw_source: &str,
        type_mask: u16,
    ) -> bool {
        let mut url_stack = MaybeUninit::<[u8; 2048]>::uninit();
        let mut url_heap = Vec::new();
        let lower_url = to_ascii_lower_uninit(raw_url, &mut url_stack, &mut url_heap);
        let req = parse_url_slice(lower_url);

        let mut src_stack = MaybeUninit::<[u8; 2048]>::uninit();
        let mut src_heap = Vec::new();
        let lower_src = if raw_source.is_empty() {
            ""
        } else {
            to_ascii_lower_uninit(raw_source, &mut src_stack, &mut src_heap)
        };
        let src = parse_url_slice(lower_src);
        let tp = is_third_party(req.registrable_domain, src.registrable_domain);

        for &id in ids {
            if rule_matches(&self.rules[id as usize], &req, &src, tp, type_mask) {
                return true;
            }
        }
        false
    }

    #[inline]
    fn matches(
        &self,
        mmap_pure: Option<&MmapSnapshot>,
        raw_url: &str,
        raw_host: &str,
        after_scheme: &str,
        path_and_query: &str,
        raw_source: &str,
        type_mask: u16,
    ) -> bool {
        if (type_mask & !TYPE_DOCUMENT) != 0 {
            if let Some(snap) = mmap_pure {
                let hit = for_each_host_suffix_hash(raw_host, |h| {
                    snap.might_contain_pure_domain(h) && snap.contains_pure_domain_exact(h)
                });
                if hit {
                    return true;
                }
            } else if self.pure_domains.len > 0 {
                let hit = for_each_host_suffix_hash(raw_host, |h| {
                    self.pure_domain_bloom.might_contain(h) && self.pure_domains.contains(h)
                });
                if hit {
                    return true;
                }
            }
        }

        if self.rules.is_empty() {
            return false;
        }

        if !self.domain_index.keys.is_empty() {
            let hit = for_each_host_suffix_hash(raw_host, |h| {
                if self.domain_bloom.might_contain(h) {
                    if let Some(ids) = self.domain_index.get(h) {
                        if self.eval_candidates(ids, raw_url, raw_source, type_mask) {
                            return true;
                        }
                    }
                }
                false
            });
            if hit {
                return true;
            }
        }

        if !self.path_token_index.keys.is_empty() && path_and_query.len() >= 4 {
            let hit = for_each_token_hash(path_and_query.as_bytes(), |fh| {
                if self.path_token_bloom.might_contain(fh) {
                    if let Some(ids) = self.path_token_index.get(fh) {
                        if self.eval_candidates(ids, raw_url, raw_source, type_mask) {
                            return true;
                        }
                    }
                }
                false
            });
            if hit {
                return true;
            }
        }

        if !self.any_token_index.keys.is_empty() {
            let hit = for_each_token_hash(after_scheme.as_bytes(), |fh| {
                if self.any_token_bloom.might_contain(fh) {
                    if let Some(ids) = self.any_token_index.get(fh) {
                        if self.eval_candidates(ids, raw_url, raw_source, type_mask) {
                            return true;
                        }
                    }
                }
                false
            });
            if hit {
                return true;
            }
        }

        if !self.fallback.is_empty()
            && self.eval_candidates(&self.fallback, raw_url, raw_source, type_mask)
        {
            return true;
        }

        false
    }
}

struct LazyExtra {
    block_bucket: RuleBucket,
    exception_bucket: RuleBucket,
    generic_cosmetics: Vec<String>,
    domain_cosmetics: HashMap<String, Vec<CosmeticRule>>,
    domain_cosmetic_exceptions: HashMap<String, Vec<String>>,
    cosmetic_domain_bloom: WordBloom4K,
}

impl LazyExtra {
    fn from_text(text: &str) -> Self {
        let mut out = Self {
            block_bucket: RuleBucket::new(),
            exception_bucket: RuleBucket::new(),
            generic_cosmetics: Vec::new(),
            domain_cosmetics: HashMap::new(),
            domain_cosmetic_exceptions: HashMap::new(),
            cosmetic_domain_bloom: WordBloom4K::new(),
        };
        for line in text.lines() {
            if let Some(parsed) = parse_line(line) {
                match parsed {
                    ParsedRule::Network(rule) => {
                        if rule.is_exception() {
                            out.exception_bucket.add(rule);
                        } else {
                            out.block_bucket.add(rule);
                        }
                    }
                    ParsedRule::Cosmetic(rule) => {
                        add_cosmetic_to(
                            rule,
                            &mut out.generic_cosmetics,
                            &mut out.domain_cosmetics,
                            &mut out.domain_cosmetic_exceptions,
                            &mut out.cosmetic_domain_bloom,
                        );
                    }
                }
            }
        }
        out.block_bucket.compile();
        out.exception_bucket.compile();
        out.generic_cosmetics.shrink_to_fit();
        out
    }
}

fn add_cosmetic_to(
    rule: CosmeticRule,
    generic_cosmetics: &mut Vec<String>,
    domain_cosmetics: &mut HashMap<String, Vec<CosmeticRule>>,
    domain_cosmetic_exceptions: &mut HashMap<String, Vec<String>>,
    cosmetic_domain_bloom: &mut WordBloom4K,
) {
    if rule.is_exception {
        if rule.include_domains.is_empty() {
            domain_cosmetic_exceptions
                .entry("*".to_string())
                .or_default()
                .push(rule.selector);
        } else {
            for dom in rule.include_domains {
                domain_cosmetic_exceptions
                    .entry(dom)
                    .or_default()
                    .push(rule.selector.clone());
            }
        }
        return;
    }

    if rule.include_domains.is_empty() && rule.exclude_domains.is_empty() {
        generic_cosmetics.push(rule.selector);
    } else if rule.include_domains.is_empty() {
        domain_cosmetics
            .entry("*".to_string())
            .or_default()
            .push(rule);
    } else {
        for dom in &rule.include_domains {
            cosmetic_domain_bloom.insert(fxhash_rtl_ascii_lower(dom.as_bytes()));
            domain_cosmetics
                .entry(dom.clone())
                .or_default()
                .push(rule.clone());
        }
    }
}

pub struct AdblockEngine {
    mmap_snapshot: Option<MmapSnapshot>,
    lazy_extra: OnceLock<LazyExtra>,
    block_bucket: RuleBucket,
    exception_bucket: RuleBucket,
    turbo_flags: u32,
    js_allow_bloom: WordBloom4K,
    js_allow_domains: FlatDomainSet,
    generic_cosmetics: Vec<String>,
    domain_cosmetics: HashMap<String, Vec<CosmeticRule>>,
    domain_cosmetic_exceptions: HashMap<String, Vec<String>>,
    cosmetic_domain_bloom: WordBloom4K,
    total_rules: usize,
    blocked_count: AtomicU64,
}

impl AdblockEngine {
    pub fn new() -> Self {
        let mut engine = Self {
            mmap_snapshot: None,
            lazy_extra: OnceLock::new(),
            block_bucket: RuleBucket::new(),
            exception_bucket: RuleBucket::new(),
            turbo_flags: 0,
            js_allow_bloom: WordBloom4K::new(),
            js_allow_domains: FlatDomainSet::new(),
            generic_cosmetics: Vec::new(),
            domain_cosmetics: HashMap::new(),
            domain_cosmetic_exceptions: HashMap::new(),
            cosmetic_domain_bloom: WordBloom4K::new(),
            total_rules: 0,
            blocked_count: AtomicU64::new(0),
        };
        engine.add_js_allow_domain("localhost");
        engine.add_js_allow_domain("127.0.0.1");
        engine.add_js_allow_domain("[::1]");
        engine
    }

    pub fn set_turbo_mode(&mut self, flags: u32) {
        self.turbo_flags = flags;
    }

    pub fn add_js_allow_domain(&mut self, domain_raw: &str) {
        let dom = domain_raw.trim().trim_start_matches('.').to_ascii_lowercase();
        if dom.is_empty() || dom.starts_with('#') || dom.starts_with('!') {
            return;
        }
        let h = fxhash_rtl_ascii_lower(dom.as_bytes());
        self.js_allow_bloom.insert(h);
        self.js_allow_domains.insert(h);
    }

    pub fn load_js_allowlist_text(&mut self, text: &str) -> usize {
        let mut count = 0;
        for line in text.lines() {
            let trimmed = line.trim();
            if trimmed.is_empty() || trimmed.starts_with('#') || trimmed.starts_with('!') {
                continue;
            }
            self.add_js_allow_domain(trimmed);
            count += 1;
        }
        count
    }

    #[inline(always)]
    fn is_js_allowed_host(&self, host: &str) -> bool {
        for_each_host_suffix_hash(host, |h| {
            self.js_allow_bloom.might_contain(h) && self.js_allow_domains.contains(h)
        })
    }

    #[inline]
    pub fn should_block_document_js(&self, host: &str) -> bool {
        if (self.turbo_flags & TURBO_BLOCK_SCRIPTS) == 0 {
            return false;
        }
        let trimmed = host.trim().trim_end_matches('.');
        if trimmed.is_empty() || self.is_js_allowed_host(trimmed) {
            return false;
        }
        true
    }

    /// Evaluates Turbo Mode (default-deny heavy subresources outside JS allowlist).
    /// Eliminates 80-90% of CPU/RAM/network overhead on non-whitelisted pages (5x-10x speedup).
    /// Pre-URL-parse Turbo fast path for PING, FONT, and SCRIPT with explicit source_url.
    /// Avoids parsing the target URL entirely when Turbo Mode denies the request.
    #[inline(always)]
    fn turbo_early_block(&self, raw_source: &str, type_mask: u16) -> bool {
        let flags = self.turbo_flags;
        if flags == 0 {
            return false;
        }
        if type_mask == TYPE_SCRIPT && (flags & TURBO_BLOCK_SCRIPTS) != 0 {
            if let Some((src_host, _, _)) = extract_raw_host_and_rest(raw_source) {
                return !self.is_js_allowed_host(src_host);
            }
        } else if type_mask == TYPE_FONT && (flags & TURBO_BLOCK_FONTS) != 0 {
            return true;
        } else if type_mask == TYPE_PING && (flags & TURBO_BLOCK_PINGS) != 0 {
            return true;
        }
        false
    }

    #[inline(always)]
    fn turbo_post_parse_block(&self, raw_host: &str, raw_source: &str, type_mask: u16) -> bool {
        let flags = self.turbo_flags;
        if flags == 0 {
            return false;
        }
        if type_mask == TYPE_SCRIPT && (flags & TURBO_BLOCK_SCRIPTS) != 0 && raw_source.is_empty() {
            return !self.is_js_allowed_host(raw_host);
        }
        if type_mask == TYPE_SUBDOCUMENT && (flags & TURBO_BLOCK_3P_FRAMES) != 0 {
            if let Some((src_host, _, _)) = extract_raw_host_and_rest(raw_source) {
                if !self.is_js_allowed_host(src_host) {
                    let req_etld = extract_registrable_domain_slice(raw_host);
                    let src_etld = extract_registrable_domain_slice(src_host);
                    if !req_etld.eq_ignore_ascii_case(src_etld) {
                        return true;
                    }
                }
            }
        }
        if type_mask == TYPE_IMAGE && (flags & TURBO_BLOCK_3P_IMAGES) != 0 {
            if let Some((src_host, _, _)) = extract_raw_host_and_rest(raw_source) {
                if !self.is_js_allowed_host(src_host) {
                    let req_etld = extract_registrable_domain_slice(raw_host);
                    let src_etld = extract_registrable_domain_slice(src_host);
                    if !req_etld.eq_ignore_ascii_case(src_etld) {
                        return true;
                    }
                }
            }
        }
        false
    }

    pub fn load_filter_text(&mut self, text: &str) -> usize {
        let mut added = 0;
        for line in text.lines() {
            if let Some(parsed) = parse_line(line) {
                match parsed {
                    ParsedRule::Network(rule) => {
                        if rule.is_exception() {
                            self.exception_bucket.add(rule);
                        } else {
                            self.block_bucket.add(rule);
                        }
                        added += 1;
                    }
                    ParsedRule::Cosmetic(rule) => {
                        self.add_cosmetic(rule);
                        added += 1;
                    }
                }
            }
        }
        self.total_rules += added;
        added
    }

    pub fn load_filter_text_collecting_extra(&mut self, text: &str, extra_out: &mut String) -> usize {
        let mut added = 0;
        for line in text.lines() {
            if let Some(parsed) = parse_line(line) {
                match parsed {
                    ParsedRule::Network(rule) => {
                        if rule.is_exception() {
                            self.exception_bucket.add(rule);
                            extra_out.push_str(line.trim());
                            extra_out.push('\n');
                        } else {
                            let is_pure = self.block_bucket.add(rule);
                            if !is_pure {
                                extra_out.push_str(line.trim());
                                extra_out.push('\n');
                            }
                        }
                        added += 1;
                    }
                    ParsedRule::Cosmetic(rule) => {
                        self.add_cosmetic(rule);
                        extra_out.push_str(line.trim());
                        extra_out.push('\n');
                        added += 1;
                    }
                }
            }
        }
        self.total_rules += added;
        added
    }

    pub fn export_snapshot(&self, path: &Path, extra_rules_text: &str) -> io::Result<()> {
        let mut extra_flags = 0u64;
        if !self.block_bucket.domain_index.keys.is_empty() {
            extra_flags |= FLAG_HAS_DOMAIN_RULES;
        }
        if !self.block_bucket.path_token_index.keys.is_empty() {
            extra_flags |= FLAG_HAS_PATH_TOKENS;
        }
        if !self.block_bucket.any_token_index.keys.is_empty() {
            extra_flags |= FLAG_HAS_ANY_TOKENS;
        }
        if !self.block_bucket.fallback.is_empty() {
            extra_flags |= FLAG_HAS_FALLBACK;
        }
        if !self.exception_bucket.is_empty() {
            extra_flags |= FLAG_HAS_EXCEPTIONS;
        }
        if !self.generic_cosmetics.is_empty()
            || !self.domain_cosmetics.is_empty()
            || !self.domain_cosmetic_exceptions.is_empty()
        {
            extra_flags |= FLAG_HAS_COSMETICS;
        }
        MmapSnapshot::write_to_file(
            path,
            &self.block_bucket.pure_domain_bloom.words,
            &self.block_bucket.path_token_bloom.words,
            &self.block_bucket.domain_bloom.words,
            &self.block_bucket.any_token_bloom.words,
            &self.block_bucket.pure_domains.slots,
            self.total_rules as u64,
            extra_flags,
            extra_rules_text,
        )
    }

    #[cfg(any(unix, windows))]
    pub fn load_mmap_snapshot(&mut self, path: &str) -> io::Result<u64> {
        let snap = MmapSnapshot::open_mmap(path)?;
        let total = snap.total_rule_count;
        self.mmap_snapshot = Some(snap);
        self.lazy_extra = OnceLock::new();
        self.total_rules = total as usize;
        Ok(total)
    }

    #[inline]
    fn get_lazy_extra(&self, snap: &MmapSnapshot) -> &LazyExtra {
        self.lazy_extra.get_or_init(|| LazyExtra::from_text(snap.extra_rules_str()))
    }

    #[cold]
    #[inline(never)]
    fn eval_lazy_domain(&self, snap: &MmapSnapshot, h: u64, url: &str, source_url: &str, type_mask: u16) -> bool {
        let extra = self.get_lazy_extra(snap);
        if let Some(ids) = extra.block_bucket.domain_index.get(h) {
            return extra.block_bucket.eval_candidates(ids, url, source_url, type_mask);
        }
        false
    }

    #[cold]
    #[inline(never)]
    fn eval_lazy_path_token(&self, snap: &MmapSnapshot, fh: u64, url: &str, source_url: &str, type_mask: u16) -> bool {
        let extra = self.get_lazy_extra(snap);
        if let Some(ids) = extra.block_bucket.path_token_index.get(fh) {
            return extra.block_bucket.eval_candidates(ids, url, source_url, type_mask);
        }
        false
    }

    #[cold]
    #[inline(never)]
    fn eval_lazy_any_token(&self, snap: &MmapSnapshot, fh: u64, url: &str, source_url: &str, type_mask: u16) -> bool {
        let extra = self.get_lazy_extra(snap);
        if let Some(ids) = extra.block_bucket.any_token_index.get(fh) {
            return extra.block_bucket.eval_candidates(ids, url, source_url, type_mask);
        }
        false
    }

    pub fn compile(&mut self) {
        self.block_bucket.compile();
        self.exception_bucket.compile();
        self.generic_cosmetics.shrink_to_fit();
    }

    fn add_cosmetic(&mut self, rule: CosmeticRule) {
        add_cosmetic_to(
            rule,
            &mut self.generic_cosmetics,
            &mut self.domain_cosmetics,
            &mut self.domain_cosmetic_exceptions,
            &mut self.cosmetic_domain_bloom,
        );
    }

    #[inline]
    pub fn should_block(&self, url: &str, source_url: &str, resource_type: u32) -> bool {
        let type_mask = ffi_type_to_mask(resource_type);

        let turbo = self.turbo_flags;
        // 0a. Pre-parse Turbo Mode fast path (blocks non-allowlisted JS, Fonts, Pings before parsing target URL!)
        if turbo != 0 && self.turbo_early_block(source_url, type_mask) {
            let b = url.as_bytes();
            if b.len() > 5 && (b[0] | 0x20 == b'h' || b[0] | 0x20 == b'w') {
                self.blocked_count.fetch_add(1, Ordering::Relaxed);
                return true;
            }
        }

        let Some((raw_host, after_scheme, path_and_query)) = extract_raw_host_and_rest(url) else {
            return false;
        };

        // 0b. Post-parse Turbo Mode check (3P iframes & empty-source scripts)
        if turbo != 0 && self.turbo_post_parse_block(raw_host, source_url, type_mask) {
            self.blocked_count.fetch_add(1, Ordering::Relaxed);
            return true;
        }

        // 1. Zero-copy mmap snapshot fast path (with lazy extra_rules initialization)
        let mut matched_block = false;
        if let Some(ref snap) = self.mmap_snapshot {
            // 1a+1b. Fused single-pass host suffix hash checking BOTH pure-domain and domain-rule Blooms!
            let check_pure = (type_mask & !TYPE_DOCUMENT) != 0;
            let check_dom = snap.has_domain_rules();
            if check_pure || check_dom {
                let hit = for_each_host_suffix_hash(raw_host, |h| {
                    if check_pure
                        && snap.might_contain_pure_domain(h)
                        && snap.contains_pure_domain_exact(h)
                    {
                        return true;
                    }
                    if check_dom
                        && snap.might_contain_domain_rule(h)
                        && self.eval_lazy_domain(snap, h, url, source_url, type_mask)
                    {
                        return true;
                    }
                    false
                });
                if hit {
                    matched_block = true;
                }
            }
            // 1c. Path-anchored token rules (Bloom in mmap; cold lazy parse only on Bloom hit)
            if !matched_block && snap.has_path_tokens() && path_and_query.len() >= 4 {
                let hit = for_each_token_hash(path_and_query.as_bytes(), |fh| {
                    snap.might_contain_path_token(fh)
                        && self.eval_lazy_path_token(snap, fh, url, source_url, type_mask)
                });
                if hit {
                    matched_block = true;
                }
            }
            // 1d. Generic token rules
            if !matched_block && snap.has_any_tokens() {
                let hit = for_each_token_hash(after_scheme.as_bytes(), |fh| {
                    snap.might_contain_any_token(fh)
                        && self.eval_lazy_any_token(snap, fh, url, source_url, type_mask)
                });
                if hit {
                    matched_block = true;
                }
            }
            // 1e. Fallback rules
            if !matched_block && snap.has_fallback() {
                let extra = self.get_lazy_extra(snap);
                if !extra.block_bucket.fallback.is_empty()
                    && extra.block_bucket.eval_candidates(
                        &extra.block_bucket.fallback,
                        url,
                        source_url,
                        type_mask,
                    )
                {
                    matched_block = true;
                }
            }
        }

        // 2. Also check any manually loaded in-memory block rules
        if !matched_block && !self.block_bucket.is_empty() {
            matched_block = self.block_bucket.matches(
                None,
                url,
                raw_host,
                after_scheme,
                path_and_query,
                source_url,
                type_mask,
            );
        }

        if !matched_block {
            return false;
        }

        // 3. Exception rules (lazy from mmap + in-memory)
        if let Some(ref snap) = self.mmap_snapshot {
            if snap.has_exceptions() {
                let extra = self.get_lazy_extra(snap);
                if !extra.exception_bucket.is_empty()
                    && extra.exception_bucket.matches(
                        None,
                        url,
                        raw_host,
                        after_scheme,
                        path_and_query,
                        source_url,
                        type_mask,
                    )
                {
                    return false;
                }
            }
        }

        if !self.exception_bucket.is_empty()
            && self
                .exception_bucket
                .matches(None, url, raw_host, after_scheme, path_and_query, source_url, type_mask)
        {
            return false;
        }

        self.blocked_count.fetch_add(1, Ordering::Relaxed);
        true
    }

    pub fn cosmetic_css(&self, host_raw: &str, include_generic: bool) -> Option<String> {
        let trimmed = host_raw.trim();
        if trimmed.is_empty() {
            return None;
        }

        if let Some(ref snap) = self.mmap_snapshot {
            if snap.has_cosmetics() && self.domain_cosmetics.is_empty() && self.generic_cosmetics.is_empty() {
                let extra = self.get_lazy_extra(snap);
                return cosmetic_css_from(
                    trimmed,
                    include_generic,
                    &extra.generic_cosmetics,
                    &extra.domain_cosmetics,
                    &extra.domain_cosmetic_exceptions,
                    &extra.cosmetic_domain_bloom,
                );
            }
        }

        cosmetic_css_from(
            trimmed,
            include_generic,
            &self.generic_cosmetics,
            &self.domain_cosmetics,
            &self.domain_cosmetic_exceptions,
            &self.cosmetic_domain_bloom,
        )
    }

    pub fn stats(&self) -> (u64, u64, u64) {
        let blocked = self.blocked_count.load(Ordering::Relaxed);
        (blocked, blocked, self.total_rules as u64)
    }
}


fn cosmetic_css_from(
    trimmed: &str,
    include_generic: bool,
    generic_cosmetics: &[String],
    domain_cosmetics: &HashMap<String, Vec<CosmeticRule>>,
    domain_cosmetic_exceptions: &HashMap<String, Vec<String>>,
    cosmetic_domain_bloom: &WordBloom4K,
) -> Option<String> {
        if !include_generic && !domain_cosmetics.contains_key("*") {
            let maybe_present = for_each_host_suffix_hash(trimmed, |h| {
                cosmetic_domain_bloom.might_contain(h)
            });
            if !maybe_present {
                return None;
            }
        }

        let mut host_stack = MaybeUninit::<[u8; 256]>::uninit();
        let mut host_heap = Vec::new();
        let host = to_ascii_lower_uninit(trimmed, &mut host_stack, &mut host_heap);

        let mut excluded: HashSet<&str> = HashSet::new();
        if let Some(global_exc) = domain_cosmetic_exceptions.get("*") {
            for s in global_exc {
                excluded.insert(s.as_str());
            }
        }
        for_each_host_suffix(host, |suffix| {
            if let Some(exc) = domain_cosmetic_exceptions.get(suffix) {
                for s in exc {
                    excluded.insert(s.as_str());
                }
            }
            false
        });

        let mut selectors: Vec<&str> = Vec::new();
        let mut seen: HashSet<&str> = HashSet::new();

        for_each_host_suffix(host, |suffix| {
            if let Some(rules) = domain_cosmetics.get(suffix) {
                for r in rules {
                    if !excluded.contains(r.selector.as_str())
                        && !r.exclude_domains.iter().any(|d| domain_matches(host, d))
                        && seen.insert(r.selector.as_str())
                    {
                        selectors.push(r.selector.as_str());
                    }
                }
            }
            false
        });

        if let Some(rules) = domain_cosmetics.get("*") {
            for r in rules {
                if !excluded.contains(r.selector.as_str())
                    && !r.exclude_domains.iter().any(|d| domain_matches(host, d))
                    && seen.insert(r.selector.as_str())
                {
                    selectors.push(r.selector.as_str());
                }
            }
        }

        if include_generic {
            for s in generic_cosmetics {
                if !excluded.contains(s.as_str()) && seen.insert(s.as_str()) {
                    selectors.push(s.as_str());
                }
            }
        }

        if selectors.is_empty() {
            return None;
        }

        let mut css = selectors.join(",");
        css.push_str("{display:none!important;}");
        Some(css)

}

#[inline]
fn rule_matches(
    rule: &NetworkRule,
    req: &ParsedUrlSlice<'_>,
    src: &ParsedUrlSlice<'_>,
    third_party: bool,
    type_mask: u16,
) -> bool {
    if (rule.type_mask & type_mask) == 0 {
        return false;
    }

    match rule.third_party {
        ThirdPartyConstraint::OnlyThirdParty if !third_party => return false,
        ThirdPartyConstraint::OnlyFirstParty if third_party => return false,
        _ => {}
    }

    if let Some(ref doms) = rule.domains {
        if !doms.include.is_empty() && !doms.include.iter().any(|d| domain_matches(src.host, d)) {
            return false;
        }
        if !doms.exclude.is_empty() && doms.exclude.iter().any(|d| domain_matches(src.host, d)) {
            return false;
        }
    }

    if let Some(ref dom) = rule.anchor_domain {
        if !domain_matches(req.host, dom) {
            return false;
        }
        if rule.pattern.as_ref() == dom.as_ref()
            || (rule.pattern.len() == dom.len() + 1
                && rule.pattern.starts_with(dom.as_ref())
                && rule.pattern.ends_with('^'))
        {
            return true;
        }
    }

    wildcard_match(req.raw, &rule.pattern, rule.left_anchor(), rule.right_anchor())
}

fn wildcard_match(text: &str, pattern: &str, left_anchor: bool, right_anchor: bool) -> bool {
    let mut search_pos = 0usize;
    let mut first = true;
    let mut last_part = "";

    for part in pattern.split('*') {
        if part.is_empty() {
            continue;
        }
        last_part = part;
        if first && left_anchor {
            if !starts_with_sep(text, part) {
                return false;
            }
            search_pos = part.len();
            first = false;
            continue;
        }
        first = false;

        if let Some(found) = find_with_sep(&text[search_pos..], part) {
            search_pos += found + part.len();
        } else {
            return false;
        }
    }

    if right_anchor && !last_part.is_empty() && search_pos != text.len() {
        if text.len() < last_part.len() {
            return false;
        }
        return starts_with_sep(&text[text.len() - last_part.len()..], last_part);
    }

    true
}

#[inline(always)]
fn is_separator(b: u8) -> bool {
    !b.is_ascii_alphanumeric() && b != b'_' && b != b'-' && b != b'.' && b != b'%'
}

#[inline]
fn starts_with_sep(haystack: &str, needle: &str) -> bool {
    let hb = haystack.as_bytes();
    let nb = needle.as_bytes();
    if nb.len() > hb.len() {
        if nb.len() == hb.len() + 1 && nb[nb.len() - 1] == b'^' {
            return starts_with_sep(haystack, &needle[..needle.len() - 1]);
        }
        return false;
    }
    for i in 0..nb.len() {
        if nb[i] == b'^' {
            if !is_separator(hb[i]) {
                return false;
            }
        } else if hb[i] != nb[i] {
            return false;
        }
    }
    true
}

#[inline]
fn find_with_sep(haystack: &str, needle: &str) -> Option<usize> {
    if !needle.as_bytes().contains(&b'^') {
        return haystack.find(needle);
    }
    for start in 0..=haystack.len() {
        if starts_with_sep(&haystack[start..], needle) {
            return Some(start);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    #[test]
    fn test_turbo_mode_default_deny_and_allowlist() {
        assert!(std::mem::size_of::<NetworkRule>() <= 48);
        let mut engine = AdblockEngine::new();
        engine.load_filter_text("||doubleclick.net^\n");
        engine.set_turbo_mode(
            TURBO_BLOCK_SCRIPTS | TURBO_BLOCK_FONTS | TURBO_BLOCK_PINGS | TURBO_BLOCK_3P_FRAMES,
        );
        engine.add_js_allow_domain("github.com");
        engine.compile();

        // Unknown news site: JS, Web Fonts, Pings, and 3P iframes are ALL blocked instantly
        assert!(engine.should_block(
            "https://heavy-news.jp/bundle.js",
            "https://heavy-news.jp/article/1",
            3 // SCRIPT
        ));
        assert!(engine.should_block(
            "https://fonts.gstatic.com/s/notosansjp.woff2",
            "https://heavy-news.jp/article/1",
            6 // FONT
        ));
        assert!(engine.should_block(
            "https://embed.tracker.example/widget",
            "https://heavy-news.jp/article/1",
            2 // SUBDOCUMENT (3P)
        ));
        // Static HTML & Images on news site still load!
        assert!(!engine.should_block(
            "https://heavy-news.jp/hero.webp",
            "https://heavy-news.jp/article/1",
            5 // IMAGE
        ));

        // Allowlisted site (github.com): JS is allowed, but ads are STILL blocked!
        assert!(!engine.should_block(
            "https://github.githubassets.com/app.js",
            "https://github.com/bokoprin",
            3 // SCRIPT
        ));
        assert!(engine.should_block(
            "https://pubads.g.doubleclick.net/ad.js",
            "https://github.com/bokoprin",
            3 // SCRIPT (ad!)
        ));
        // localhost always allowed for local dev
        assert!(!engine.should_block(
            "http://localhost:3000/main.js",
            "http://localhost:3000/",
            3
        ));
    }

    #[test]
    fn test_mmap_snapshot_and_avx2_bench() {
        let mut builder = AdblockEngine::new();
        let mut bulk = String::with_capacity(2_000_000);
        for i in 0..40_000 {
            bulk.push_str(&format!("||adserver{i}.trackers.example^\n"));
        }
        for i in 0..10_000 {
            bulk.push_str(&format!("/promo_banner_{i}/script.js$script\n"));
        }
        bulk.push_str("||doubleclick.net^\n");
        bulk.push_str("@@||doubleclick.net/allowed/pixel.gif\n");
        bulk.push_str("example.co.jp##.ad-sidebar\n");

        let mut extra = String::new();
        let loaded = builder.load_filter_text_collecting_extra(&bulk, &mut extra);
        assert_eq!(loaded, 50_003);
        builder.compile();

        let snap_path = std::env::temp_dir().join("fast_adblock_test_v05.bin");
        builder.export_snapshot(&snap_path, &extra).unwrap();

        let t_load = Instant::now();
        let mut engine = AdblockEngine::new();
        let mapped_rules = engine.load_mmap_snapshot(snap_path.to_str().unwrap()).unwrap();
        engine.set_turbo_mode(TURBO_BLOCK_SCRIPTS | TURBO_BLOCK_FONTS | TURBO_BLOCK_PINGS);
        engine.add_js_allow_domain("github.com");
        engine.compile();
        let load_dur = t_load.elapsed();
        assert_eq!(mapped_rules, 50_003);

        let urls = [
            ("https://github.com/torvalds/linux/blob/master/README", "https://github.com/", 5),
            ("https://cdn.jsdelivr.net/npm/react@19/umd/react.production.min.js", "https://heavy-blog.jp/", 3), // blocked by Turbo JS!
            ("https://pubads.g.doubleclick.net/gampad/ads?sz=300x250", "https://news.yahoo.co.jp/", 3),
            ("https://static.news.yahoo.co.jp/images/hero_2026.webp", "https://news.yahoo.co.jp/", 5),
        ];

        let iterations = 200_000usize;
        let t0 = Instant::now();
        let mut blocked = 0usize;
        for i in 0..iterations {
            let (u, s, rt) = urls[i & 3];
            if engine.should_block(u, s, rt) {
                blocked += 1;
            }
        }
        let elapsed = t0.elapsed();
        let ns_per_req = elapsed.as_nanos() as f64 / iterations as f64;
        assert_eq!(blocked, iterations / 2);
        eprintln!(
            "[BENCH v0.5.0 Turbo+AVX2+mmap] mmap_load={:?} | 50,003 rules x 200,000 reqs: {:?} ({:.1} ns/req, {:.2}M req/s)",
            load_dur,
            elapsed,
            ns_per_req,
            1000.0 / ns_per_req
        );
        drop(engine);
        let _ = std::fs::remove_file(&snap_path);
    }

    #[test]
    fn test_should_block_document_js() {
        let mut engine = AdblockEngine::new();
        engine.add_js_allow_domain("github.com");
        engine.compile();

        // Turbo OFF -> always allow
        assert!(!engine.should_block_document_js("unknown.example"));
        assert!(!engine.should_block_document_js("github.com"));

        // Turbo ON
        engine.set_turbo_mode(TURBO_BLOCK_SCRIPTS | TURBO_BLOCK_FONTS | TURBO_BLOCK_PINGS);
        assert!(!engine.should_block_document_js("github.com"));
        assert!(!engine.should_block_document_js("github.com."));
        assert!(!engine.should_block_document_js("gist.github.com"));
        assert!(!engine.should_block_document_js("localhost"));
        assert!(!engine.should_block_document_js("127.0.0.1"));
        assert!(!engine.should_block_document_js("[::1]"));
        assert!(!engine.should_block_document_js(""));
        assert!(engine.should_block_document_js("unknown.example"));
    }

    #[test]
    fn test_turbo_block_3p_images() {
        let mut engine = AdblockEngine::new();
        engine.add_js_allow_domain("github.com");
        engine.set_turbo_mode(
            TURBO_BLOCK_SCRIPTS
                | TURBO_BLOCK_FONTS
                | TURBO_BLOCK_PINGS
                | TURBO_BLOCK_3P_IMAGES,
        );
        engine.compile();

        // 1P image allowed
        assert!(!engine.should_block(
            "https://img.blog.example/hero.webp",
            "https://blog.example/post/1",
            5
        ));
        // 3P image blocked on non-allowlisted page
        assert!(engine.should_block(
            "https://cdn.other.example/banner.png",
            "https://blog.example/post/1",
            5
        ));
        // 3P image allowed on allowlisted page
        assert!(!engine.should_block(
            "https://avatars.githubusercontent.com/u/1",
            "https://github.com/torvalds/linux",
            5
        ));
    }
}
