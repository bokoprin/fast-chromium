/// Bitmask of network resource types (11 bits -> fits in u16).
pub const TYPE_OTHER: u16 = 1 << 0;
pub const TYPE_DOCUMENT: u16 = 1 << 1;
pub const TYPE_SUBDOCUMENT: u16 = 1 << 2;
pub const TYPE_SCRIPT: u16 = 1 << 3;
pub const TYPE_STYLESHEET: u16 = 1 << 4;
pub const TYPE_IMAGE: u16 = 1 << 5;
pub const TYPE_FONT: u16 = 1 << 6;
pub const TYPE_XHR: u16 = 1 << 7;
pub const TYPE_MEDIA: u16 = 1 << 8;
pub const TYPE_WEBSOCKET: u16 = 1 << 9;
pub const TYPE_PING: u16 = 1 << 10;
pub const TYPE_ALL: u16 = (1 << 11) - 1;

#[inline(always)]
pub fn ffi_type_to_mask(resource_type: u32) -> u16 {
    if resource_type <= 10 {
        1u16 << resource_type
    } else {
        TYPE_OTHER
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum ThirdPartyConstraint {
    Any = 0,
    OnlyThirdParty = 1,
    OnlyFirstParty = 2,
}

pub const RULE_FLAG_EXCEPTION: u8 = 1 << 0;
pub const RULE_FLAG_LEFT_ANCHOR: u8 = 1 << 1;
pub const RULE_FLAG_RIGHT_ANCHOR: u8 = 1 << 2;

#[derive(Debug, Clone)]
pub struct DomainFilter {
    pub include: Box<[Box<str>]>,
    pub exclude: Box<[Box<str>]>,
}

/// Cache-line compact network rule: 48 bytes (down from 128 bytes, -62.5% RAM).
#[derive(Debug, Clone)]
pub struct NetworkRule {
    pub pattern: Box<str>,
    pub anchor_domain: Option<Box<str>>,
    pub domains: Option<Box<DomainFilter>>,
    pub type_mask: u16,
    pub flags: u8,
    pub third_party: ThirdPartyConstraint,
}

impl NetworkRule {
    #[inline(always)]
    pub fn is_exception(&self) -> bool {
        (self.flags & RULE_FLAG_EXCEPTION) != 0
    }
    #[inline(always)]
    pub fn left_anchor(&self) -> bool {
        (self.flags & RULE_FLAG_LEFT_ANCHOR) != 0
    }
    #[inline(always)]
    pub fn right_anchor(&self) -> bool {
        (self.flags & RULE_FLAG_RIGHT_ANCHOR) != 0
    }
}

#[derive(Debug, Clone)]
pub struct CosmeticRule {
    pub is_exception: bool,
    pub selector: String,
    pub include_domains: Vec<String>,
    pub exclude_domains: Vec<String>,
}

#[derive(Debug, Clone)]
pub enum ParsedRule {
    Network(NetworkRule),
    Cosmetic(CosmeticRule),
}

pub fn parse_line(raw_line: &str) -> Option<ParsedRule> {
    let line = raw_line.trim();
    if line.is_empty()
        || line.starts_with('!')
        || line.starts_with('[')
        || line.starts_with('#') && !line.starts_with("##") && !line.starts_with("#@#")
    {
        return None;
    }

    // Cosmetic exception: domain#@#selector
    if let Some(idx) = line.find("#@#") {
        let domains_part = &line[..idx];
        let selector = line[idx + 3..].trim();
        if selector.is_empty() || selector.contains(":has(") || selector.contains(":xpath(") {
            return None;
        }
        let (inc, exc) = parse_domain_list(domains_part, ',');
        return Some(ParsedRule::Cosmetic(CosmeticRule {
            is_exception: true,
            selector: selector.to_string(),
            include_domains: inc,
            exclude_domains: exc,
        }));
    }

    // Cosmetic hiding: domain##selector (skip extended procedural selectors like ##+js or #?#)
    if line.contains("#?#") || line.contains("##+js(") || line.contains("##^") {
        return None;
    }
    if let Some(idx) = line.find("##") {
        let domains_part = &line[..idx];
        let selector = line[idx + 2..].trim();
        if selector.is_empty() {
            return None;
        }
        let (inc, exc) = parse_domain_list(domains_part, ',');
        return Some(ParsedRule::Cosmetic(CosmeticRule {
            is_exception: false,
            selector: selector.to_string(),
            include_domains: inc,
            exclude_domains: exc,
        }));
    }

    parse_network_rule(line).map(ParsedRule::Network)
}

fn parse_network_rule(line: &str) -> Option<NetworkRule> {
    let (is_exception, body) = if let Some(rest) = line.strip_prefix("@@") {
        (true, rest)
    } else {
        (false, line)
    };

    // Split pattern and $options (ignore regex rules like /foo/ for safety & speed)
    if body.starts_with('/') && body.ends_with('/') && body.len() > 2 {
        return None;
    }

    let (pattern_raw, options_str) = match body.rfind('$') {
        Some(idx) if idx > 0 => (&body[..idx], Some(&body[idx + 1..])),
        _ => (body, None),
    };

    if pattern_raw.is_empty() {
        return None;
    }

    let mut third_party = ThirdPartyConstraint::Any;
    let mut positive_types: u16 = 0;
    let mut negative_types: u16 = 0;
    let mut include_domains = Vec::new();
    let mut exclude_domains = Vec::new();

    if let Some(opts) = options_str {
        for opt in opts.split(',') {
            let opt = opt.trim();
            if opt.is_empty() {
                continue;
            }
            if let Some(doms) = opt.strip_prefix("domain=") {
                let (inc, exc) = parse_domain_list(doms, '|');
                include_domains = inc;
                exclude_domains = exc;
                continue;
            }
            match opt {
                "third-party" | "3p" => third_party = ThirdPartyConstraint::OnlyThirdParty,
                "~third-party" | "first-party" | "1p" => {
                    third_party = ThirdPartyConstraint::OnlyFirstParty
                }
                "script" => positive_types |= TYPE_SCRIPT,
                "~script" => negative_types |= TYPE_SCRIPT,
                "image" => positive_types |= TYPE_IMAGE,
                "~image" => negative_types |= TYPE_IMAGE,
                "stylesheet" | "css" => positive_types |= TYPE_STYLESHEET,
                "~stylesheet" | "~css" => negative_types |= TYPE_STYLESHEET,
                "xmlhttprequest" | "xhr" => positive_types |= TYPE_XHR,
                "~xmlhttprequest" | "~xhr" => negative_types |= TYPE_XHR,
                "subdocument" | "frame" => positive_types |= TYPE_SUBDOCUMENT,
                "~subdocument" | "~frame" => negative_types |= TYPE_SUBDOCUMENT,
                "font" => positive_types |= TYPE_FONT,
                "~font" => negative_types |= TYPE_FONT,
                "media" => positive_types |= TYPE_MEDIA,
                "~media" => negative_types |= TYPE_MEDIA,
                "websocket" => positive_types |= TYPE_WEBSOCKET,
                "~websocket" => negative_types |= TYPE_WEBSOCKET,
                "ping" | "beacon" => positive_types |= TYPE_PING,
                "~ping" | "~beacon" => negative_types |= TYPE_PING,
                "document" | "doc" => positive_types |= TYPE_DOCUMENT,
                "~document" | "~doc" => negative_types |= TYPE_DOCUMENT,
                "other" => positive_types |= TYPE_OTHER,
                "~other" => negative_types |= TYPE_OTHER,
                "badfilter" => return None,
                s if s.starts_with("csp=") || s.starts_with("redirect=") || s.starts_with("removeparam=") => {
                    return None;
                }
                _ => {}
            }
        }
    }

    let type_mask = if positive_types != 0 {
        positive_types & !negative_types
    } else {
        (TYPE_ALL & !TYPE_DOCUMENT) & !negative_types
    };

    let mut pat = pattern_raw.to_ascii_lowercase();
    let mut anchor_domain: Option<Box<str>> = None;
    let mut flags: u8 = if is_exception { RULE_FLAG_EXCEPTION } else { 0 };

    if pat.ends_with('|') {
        flags |= RULE_FLAG_RIGHT_ANCHOR;
        pat.pop();
    }

    if let Some(rest) = pat.strip_prefix("||") {
        let rest_str = rest.to_string();
        let end = rest_str
            .find(|c: char| c == '^' || c == '/' || c == '*' || c == '?' || c == ':')
            .unwrap_or(rest_str.len());
        let dom = &rest_str[..end];
        if !dom.is_empty() && dom.contains('.') {
            anchor_domain = Some(dom.into());
        }
        pat = rest_str;
    } else if let Some(rest) = pat.strip_prefix('|') {
        flags |= RULE_FLAG_LEFT_ANCHOR;
        pat = rest.to_string();
    }

    if pat.is_empty() {
        return None;
    }

    let domains = if include_domains.is_empty() && exclude_domains.is_empty() {
        None
    } else {
        Some(Box::new(DomainFilter {
            include: include_domains.into_iter().map(String::into_boxed_str).collect(),
            exclude: exclude_domains.into_iter().map(String::into_boxed_str).collect(),
        }))
    };

    Some(NetworkRule {
        pattern: pat.into_boxed_str(),
        anchor_domain,
        domains,
        type_mask,
        flags,
        third_party,
    })
}

fn parse_domain_list(raw: &str, sep: char) -> (Vec<String>, Vec<String>) {
    let mut include = Vec::new();
    let mut exclude = Vec::new();
    for item in raw.split(sep) {
        let item = item.trim().to_ascii_lowercase();
        if item.is_empty() {
            continue;
        }
        if let Some(neg) = item.strip_prefix('~') {
            if !neg.is_empty() {
                exclude.push(neg.to_string());
            }
        } else {
            include.push(item);
        }
    }
    (include, exclude)
}

/// Extracts the longest alphanumeric token (>= 3 chars) to index non-domain rules (zero allocation).
#[inline]
pub fn extract_best_token(pattern: &str) -> Option<&str> {
    let mut best: Option<&str> = None;
    for part in pattern.split(|c: char| !c.is_ascii_alphanumeric()) {
        if part.len() >= 3
            && part != "http"
            && part != "https"
            && part != "www"
            && part != "com"
            && best.map_or(true, |b| part.len() > b.len())
        {
            best = Some(part);
        }
    }
    best
}
