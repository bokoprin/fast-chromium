/// Bitmask of network resource types.
pub const TYPE_OTHER: u32 = 1 << 0;
pub const TYPE_DOCUMENT: u32 = 1 << 1;
pub const TYPE_SUBDOCUMENT: u32 = 1 << 2;
pub const TYPE_SCRIPT: u32 = 1 << 3;
pub const TYPE_STYLESHEET: u32 = 1 << 4;
pub const TYPE_IMAGE: u32 = 1 << 5;
pub const TYPE_FONT: u32 = 1 << 6;
pub const TYPE_XHR: u32 = 1 << 7;
pub const TYPE_MEDIA: u32 = 1 << 8;
pub const TYPE_WEBSOCKET: u32 = 1 << 9;
pub const TYPE_PING: u32 = 1 << 10;
pub const TYPE_ALL: u32 = (1 << 11) - 1;

pub fn ffi_type_to_mask(resource_type: u32) -> u32 {
    match resource_type {
        1 => TYPE_DOCUMENT,
        2 => TYPE_SUBDOCUMENT,
        3 => TYPE_SCRIPT,
        4 => TYPE_STYLESHEET,
        5 => TYPE_IMAGE,
        6 => TYPE_FONT,
        7 => TYPE_XHR,
        8 => TYPE_MEDIA,
        9 => TYPE_WEBSOCKET,
        10 => TYPE_PING,
        _ => TYPE_OTHER,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ThirdPartyConstraint {
    Any,
    OnlyThirdParty,
    OnlyFirstParty,
}

#[derive(Debug, Clone)]
pub struct NetworkRule {
    pub is_exception: bool,
    pub pattern: String,
    pub anchor_domain: Option<String>,
    pub left_anchor: bool,
    pub right_anchor: bool,
    pub third_party: ThirdPartyConstraint,
    pub type_mask: u32,
    pub include_domains: Vec<String>,
    pub exclude_domains: Vec<String>,
    pub index_token: Option<String>,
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
    let mut positive_types: u32 = 0;
    let mut negative_types: u32 = 0;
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
                // Skip unsupported modifiers cleanly (e.g. csp=, redirect=, badfilter)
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
        // By default in EasyList, network rules do not block top-level document navigations
        // unless `document` is explicitly requested (prevents accidentally blanking whole sites).
        (TYPE_ALL & !TYPE_DOCUMENT) & !negative_types
    };

    let mut pat = pattern_raw.to_ascii_lowercase();
    let mut anchor_domain = None;
    let mut left_anchor = false;
    let mut right_anchor = false;

    if pat.ends_with('|') {
        right_anchor = true;
        pat.pop();
    }

    if let Some(rest) = pat.strip_prefix("||") {
        let rest_str = rest.to_string();
        // Extract domain prefix up to first separator (^, /, *, ?)
        let end = rest_str
            .find(|c: char| c == '^' || c == '/' || c == '*' || c == '?' || c == ':')
            .unwrap_or(rest_str.len());
        let dom = &rest_str[..end];
        if !dom.is_empty() && dom.contains('.') {
            anchor_domain = Some(dom.to_string());
        }
        pat = rest_str;
    } else if let Some(rest) = pat.strip_prefix('|') {
        left_anchor = true;
        pat = rest.to_string();
    }

    if pat.is_empty() {
        return None;
    }

    let index_token = if anchor_domain.is_none() {
        extract_best_token(&pat)
    } else {
        None
    };

    Some(NetworkRule {
        is_exception,
        pattern: pat,
        anchor_domain,
        left_anchor,
        right_anchor,
        third_party,
        type_mask,
        include_domains,
        exclude_domains,
        index_token,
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

/// Extracts the longest alphanumeric token (>= 3 chars) to index non-domain rules.
pub fn extract_best_token(pattern: &str) -> Option<String> {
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
    best.map(|s| s.to_string())
}
