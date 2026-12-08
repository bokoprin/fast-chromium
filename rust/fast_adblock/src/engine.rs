use std::collections::{HashMap, HashSet};
use std::io;
use std::mem::MaybeUninit;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};

use crate::parser::{
    ffi_type_to_mask, parse_line, CosmeticRule, NetworkRule, ParsedRule, ThirdPartyConstraint,
    TYPE_ALL, TYPE_DOCUMENT,
};
use crate::simd::for_each_token_hash;
use crate::snapshot::MmapSnapshot;
use crate::url::{
    domain_matches, extract_raw_host_and_rest, fnv32_ascii_lower, for_each_host_suffix,
    fxhash_ascii_lower, is_third_party, parse_url_slice, to_ascii_lower_uninit, ParsedUrlSlice,
};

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

struct FlatDomainSet {
    slots: Vec<(u64, u32)>,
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

    fn insert(&mut self, mut h: u64, fp: u32) {
        if h == 0 {
            h = 1;
        }
        if self.slots.is_empty() || (self.len + 1) * 2 >= self.slots.len() {
            self.grow();
        }
        let mut idx = (h as usize) & self.mask;
        loop {
            let slot = self.slots[idx];
            if slot.0 == 0 {
                self.slots[idx] = (h, fp);
                self.len += 1;
                return;
            }
            if slot.0 == h && slot.1 == fp {
                return;
            }
            idx = (idx + 1) & self.mask;
        }
    }

    fn grow(&mut self) {
        let new_cap = if self.slots.is_empty() {
            1024
        } else {
            self.slots.len() * 2
        };
        let new_mask = new_cap - 1;
        let mut new_slots = vec![(0u64, 0u32); new_cap];
        for &(h, fp) in &self.slots {
            if h != 0 {
                let mut idx = (h as usize) & new_mask;
                while new_slots[idx].0 != 0 {
                    idx = (idx + 1) & new_mask;
                }
                new_slots[idx] = (h, fp);
            }
        }
        self.slots = new_slots;
        self.mask = new_mask;
    }

    #[inline(always)]
    fn contains(&self, mut h: u64, fp: u32) -> bool {
        if self.slots.is_empty() {
            return false;
        }
        if h == 0 {
            h = 1;
        }
        let mut idx = (h as usize) & self.mask;
        loop {
            let slot = unsafe { *self.slots.get_unchecked(idx) };
            if slot.0 == 0 {
                return false;
            }
            if slot.0 == h && slot.1 == fp {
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
    pure_domain_bloom: WordBloom16K,
    pure_domains: FlatDomainSet,
    domain_bloom: WordBloom16K,
    domain_index_build: HashMap<u64, Vec<u32>>,
    domain_index: FlatIdMap,
    token_bloom: WordBloom16K,
    token_index_build: HashMap<u64, Vec<u32>>,
    token_index: FlatIdMap,
    fallback: Vec<u32>,
    compiled: bool,
}

impl RuleBucket {
    fn new() -> Self {
        Self {
            rules: Vec::new(),
            pure_domain_bloom: WordBloom16K::new(),
            pure_domains: FlatDomainSet::new(),
            domain_bloom: WordBloom16K::new(),
            domain_index_build: HashMap::new(),
            domain_index: FlatIdMap::from_hashmap(&HashMap::new()),
            token_bloom: WordBloom16K::new(),
            token_index_build: HashMap::new(),
            token_index: FlatIdMap::from_hashmap(&HashMap::new()),
            fallback: Vec::new(),
            compiled: false,
        }
    }

    pub fn is_pure_domain_rule(rule: &NetworkRule) -> bool {
        let Some(ref dom) = rule.anchor_domain else {
            return false;
        };
        let is_bare_pattern = rule.pattern == *dom
            || (rule.pattern.len() == dom.len() + 1
                && rule.pattern.starts_with(dom.as_str())
                && rule.pattern.ends_with('^'));
        is_bare_pattern
            && rule.third_party == ThirdPartyConstraint::Any
            && rule.type_mask == (TYPE_ALL & !TYPE_DOCUMENT)
            && rule.include_domains.is_empty()
            && rule.exclude_domains.is_empty()
    }

    fn add(&mut self, rule: NetworkRule) -> bool {
        self.compiled = false;
        if Self::is_pure_domain_rule(&rule) {
            if let Some(dom) = rule.anchor_domain {
                let h = fxhash_ascii_lower(dom.as_bytes());
                let fp = fnv32_ascii_lower(dom.as_bytes());
                self.pure_domain_bloom.insert(h);
                self.pure_domains.insert(h, fp);
                return true; // stored in pure-domain table
            }
        }

        let id = self.rules.len() as u32;
        if let Some(ref dom) = rule.anchor_domain {
            let h = fxhash_ascii_lower(dom.as_bytes());
            self.domain_bloom.insert(h);
            self.domain_index_build.entry(h).or_default().push(id);
        } else if let Some(ref tok) = rule.index_token {
            let h = fxhash_ascii_lower(tok.as_bytes());
            self.token_bloom.insert(h);
            self.token_index_build.entry(h).or_default().push(id);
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
        self.token_index = FlatIdMap::from_hashmap(&self.token_index_build);
        self.domain_index_build = HashMap::new();
        self.token_index_build = HashMap::new();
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
        type_mask: u32,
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
        raw_source: &str,
        type_mask: u32,
    ) -> bool {
        // 0. Pure `||domain^` fast path (mmap zero-copy shared pages OR in-memory flat table)
        if (type_mask & !TYPE_DOCUMENT) != 0 {
            if let Some(snap) = mmap_pure {
                let hit = for_each_host_suffix(raw_host, |suffix| {
                    let h = fxhash_ascii_lower(suffix.as_bytes());
                    if snap.might_contain_pure_domain(h) {
                        let fp = fnv32_ascii_lower(suffix.as_bytes());
                        if snap.contains_pure_domain_exact(h, fp) {
                            return true;
                        }
                    }
                    false
                });
                if hit {
                    return true;
                }
            } else if self.pure_domains.len > 0 {
                let hit = for_each_host_suffix(raw_host, |suffix| {
                    let h = fxhash_ascii_lower(suffix.as_bytes());
                    if self.pure_domain_bloom.might_contain(h) {
                        let fp = fnv32_ascii_lower(suffix.as_bytes());
                        if self.pure_domains.contains(h, fp) {
                            return true;
                        }
                    }
                    false
                });
                if hit {
                    return true;
                }
            }
        }

        if self.rules.is_empty() {
            return false;
        }

        // 1. Complex domain-anchored rules
        if !self.domain_index.keys.is_empty() {
            let hit = for_each_host_suffix(raw_host, |suffix| {
                let h = fxhash_ascii_lower(suffix.as_bytes());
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

        // 2. AVX2 32-byte parallel token scanner + L1 single-word Bloom filter
        if !self.token_index.keys.is_empty() {
            let hit = for_each_token_hash(after_scheme.as_bytes(), |fh| {
                if self.token_bloom.might_contain(fh) {
                    if let Some(ids) = self.token_index.get(fh) {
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

        // 3. Fallback rules
        if !self.fallback.is_empty()
            && self.eval_candidates(&self.fallback, raw_url, raw_source, type_mask)
        {
            return true;
        }

        false
    }
}

pub struct AdblockEngine {
    mmap_snapshot: Option<MmapSnapshot>,
    block_bucket: RuleBucket,
    exception_bucket: RuleBucket,
    generic_cosmetics: Vec<String>,
    domain_cosmetics: HashMap<String, Vec<CosmeticRule>>,
    domain_cosmetic_exceptions: HashMap<String, Vec<String>>,
    cosmetic_domain_bloom: WordBloom16K,
    total_rules: usize,
    blocked_count: AtomicU64,
}

impl AdblockEngine {
    pub fn new() -> Self {
        Self {
            mmap_snapshot: None,
            block_bucket: RuleBucket::new(),
            exception_bucket: RuleBucket::new(),
            generic_cosmetics: Vec::new(),
            domain_cosmetics: HashMap::new(),
            domain_cosmetic_exceptions: HashMap::new(),
            cosmetic_domain_bloom: WordBloom16K::new(),
            total_rules: 0,
            blocked_count: AtomicU64::new(0),
        }
    }

    pub fn load_filter_text(&mut self, text: &str) -> usize {
        let mut added = 0;
        for line in text.lines() {
            if let Some(parsed) = parse_line(line) {
                match parsed {
                    ParsedRule::Network(rule) => {
                        if rule.is_exception {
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

    /// Used by `fast_adblock_compiler` to separate pure-domain rules (written directly to mmap binary)
    /// from complex/exception/cosmetic rules (packed into the trailing section).
    pub fn load_filter_text_collecting_extra(&mut self, text: &str, extra_out: &mut String) -> usize {
        let mut added = 0;
        for line in text.lines() {
            if let Some(parsed) = parse_line(line) {
                match parsed {
                    ParsedRule::Network(rule) => {
                        if rule.is_exception {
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
        MmapSnapshot::write_to_file(
            path,
            &self.block_bucket.pure_domain_bloom.words,
            &self.block_bucket.pure_domains.slots,
            self.total_rules as u64,
            extra_rules_text,
        )
    }

    /// Maps a pre-compiled `filters.bin` via `mmap(MAP_SHARED, PROT_READ)` for <0.1ms startup
    /// and cross-process physical RAM sharing across all Chromium Renderer processes.
    #[cfg(unix)]
    pub fn load_mmap_snapshot(&mut self, path: &str) -> io::Result<u64> {
        let snap = MmapSnapshot::open_mmap(path)?;
        let total = snap.total_rule_count;
        let extra = snap.extra_rules_str().to_string();
        self.mmap_snapshot = Some(snap);
        if !extra.is_empty() {
            self.load_filter_text(&extra);
        }
        self.total_rules = total as usize;
        Ok(total)
    }

    pub fn compile(&mut self) {
        self.block_bucket.compile();
        self.exception_bucket.compile();
        self.generic_cosmetics.shrink_to_fit();
    }

    fn add_cosmetic(&mut self, rule: CosmeticRule) {
        if rule.is_exception {
            if rule.include_domains.is_empty() {
                self.domain_cosmetic_exceptions
                    .entry("*".to_string())
                    .or_default()
                    .push(rule.selector);
            } else {
                for dom in rule.include_domains {
                    self.domain_cosmetic_exceptions
                        .entry(dom)
                        .or_default()
                        .push(rule.selector.clone());
                }
            }
            return;
        }

        if rule.include_domains.is_empty() && rule.exclude_domains.is_empty() {
            self.generic_cosmetics.push(rule.selector);
        } else if rule.include_domains.is_empty() {
            self.domain_cosmetics
                .entry("*".to_string())
                .or_default()
                .push(rule);
        } else {
            for dom in &rule.include_domains {
                self.cosmetic_domain_bloom
                    .insert(fxhash_ascii_lower(dom.as_bytes()));
                self.domain_cosmetics
                    .entry(dom.clone())
                    .or_default()
                    .push(rule.clone());
            }
        }
    }

    #[inline]
    pub fn should_block(&self, url: &str, source_url: &str, resource_type: u32) -> bool {
        let Some((raw_host, after_scheme)) = extract_raw_host_and_rest(url) else {
            return false;
        };

        let type_mask = ffi_type_to_mask(resource_type);

        if !self.block_bucket.matches(
            self.mmap_snapshot.as_ref(),
            url,
            raw_host,
            after_scheme,
            source_url,
            type_mask,
        ) {
            return false;
        }

        if !self.exception_bucket.is_empty()
            && self
                .exception_bucket
                .matches(None, url, raw_host, after_scheme, source_url, type_mask)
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

        if !include_generic && !self.domain_cosmetics.contains_key("*") {
            let maybe_present = for_each_host_suffix(trimmed, |s| {
                self.cosmetic_domain_bloom
                    .might_contain(fxhash_ascii_lower(s.as_bytes()))
            });
            if !maybe_present {
                return None;
            }
        }

        let mut host_stack = MaybeUninit::<[u8; 256]>::uninit();
        let mut host_heap = Vec::new();
        let host = to_ascii_lower_uninit(trimmed, &mut host_stack, &mut host_heap);

        let mut excluded: HashSet<&str> = HashSet::new();
        if let Some(global_exc) = self.domain_cosmetic_exceptions.get("*") {
            for s in global_exc {
                excluded.insert(s.as_str());
            }
        }
        for_each_host_suffix(host, |suffix| {
            if let Some(exc) = self.domain_cosmetic_exceptions.get(suffix) {
                for s in exc {
                    excluded.insert(s.as_str());
                }
            }
            false
        });

        let mut selectors: Vec<&str> = Vec::new();
        let mut seen: HashSet<&str> = HashSet::new();

        for_each_host_suffix(host, |suffix| {
            if let Some(rules) = self.domain_cosmetics.get(suffix) {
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

        if let Some(rules) = self.domain_cosmetics.get("*") {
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
            for s in &self.generic_cosmetics {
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

    pub fn stats(&self) -> (u64, u64, u64) {
        let blocked = self.blocked_count.load(Ordering::Relaxed);
        (blocked, blocked, self.total_rules as u64)
    }
}

#[inline]
fn rule_matches(
    rule: &NetworkRule,
    req: &ParsedUrlSlice<'_>,
    src: &ParsedUrlSlice<'_>,
    third_party: bool,
    type_mask: u32,
) -> bool {
    if (rule.type_mask & type_mask) == 0 {
        return false;
    }

    match rule.third_party {
        ThirdPartyConstraint::OnlyThirdParty if !third_party => return false,
        ThirdPartyConstraint::OnlyFirstParty if third_party => return false,
        _ => {}
    }

    if !rule.include_domains.is_empty()
        && !rule
            .include_domains
            .iter()
            .any(|d| domain_matches(src.host, d))
    {
        return false;
    }

    if !rule.exclude_domains.is_empty()
        && rule
            .exclude_domains
            .iter()
            .any(|d| domain_matches(src.host, d))
    {
        return false;
    }

    if let Some(ref dom) = rule.anchor_domain {
        if !domain_matches(req.host, dom) {
            return false;
        }
        if rule.pattern == *dom
            || (rule.pattern.len() == dom.len() + 1
                && rule.pattern.starts_with(dom.as_str())
                && rule.pattern.ends_with('^'))
        {
            return true;
        }
    }

    wildcard_match(req.raw, &rule.pattern, rule.left_anchor, rule.right_anchor)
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

        let snap_path = std::env::temp_dir().join("fast_adblock_test_v04.bin");
        builder.export_snapshot(&snap_path, &extra).unwrap();

        // Measure mmap load time
        let t_load = Instant::now();
        let mut engine = AdblockEngine::new();
        let mapped_rules = engine.load_mmap_snapshot(snap_path.to_str().unwrap()).unwrap();
        engine.compile();
        let load_dur = t_load.elapsed();
        assert_eq!(mapped_rules, 50_003);
        let _ = std::fs::remove_file(&snap_path);

        // Verify correctness on mmap'd engine
        assert!(engine.should_block(
            "https://pubads.g.doubleclick.net/gampad/ads?sz=300x250",
            "https://news.yahoo.co.jp/",
            3
        ));
        assert!(!engine.should_block(
            "https://doubleclick.net/allowed/pixel.gif",
            "https://news.yahoo.co.jp/",
            5
        ));
        assert_eq!(
            engine.cosmetic_css("news.example.co.jp", false).unwrap(),
            ".ad-sidebar{display:none!important;}"
        );

        let urls = [
            ("https://github.com/torvalds/linux/blob/master/README", "https://github.com/", 3),
            ("https://cdn.jsdelivr.net/npm/react@19/umd/react.production.min.js", "https://example.co.jp/", 3),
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
        assert_eq!(blocked, iterations / 4);
        eprintln!(
            "[BENCH v0.4.0 AVX2+mmap] mmap_load={:?} | 50,003 rules x 200,000 reqs: {:?} ({:.1} ns/req, {:.2}M req/s)",
            load_dur,
            elapsed,
            ns_per_req,
            1000.0 / ns_per_req
        );
    }
}
