use super::*;
use adblock::{
    filters::{cosmetic::CosmeticFilterMask, network::NetworkFilterMask},
    lists::{FilterParseError, ParseOptions, ParsedLine, parse_filter},
    resources::PermissionMask,
};
use std::borrow::Cow;

pub(super) const MAX_RULES: usize = 500_000;
pub(super) const TOTAL: usize = 64 * 1024 * 1024;

pub(super) fn options(trust: Trust) -> ParseOptions {
    ParseOptions {
        permissions: PermissionMask::from_bits(u8::from(trust == Trust::Trusted)),
        ..Default::default()
    }
}

pub(super) enum Rule {
    Network {
        webkit: bool,
        redirect: bool,
        generic_hide: bool,
    },
    Scriptlet,
    Cosmetic {
        plain: bool,
    },
    KeepParameters,
}

fn host_line(line: &str) -> Option<String> {
    // Detect each line separately. CERT.PL and hosts-file domains may be
    // mixed with ordinary network, URL-pattern and cosmetic rules.
    if line.len() <= 253
        && line.contains('.')
        && line
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-'))
    {
        let domain = line.strip_suffix('.').unwrap_or(line).to_ascii_lowercase();
        if domain.contains('.') && mellow_address::filtering::valid_host(&domain, true) {
            return Some(format!("||{domain}^"));
        }
    }
    let (ip, rest) = line.split_once(char::is_whitespace)?;
    if !matches!(ip, "0.0.0.0" | "127.0.0.1" | "::1" | "::") {
        return None;
    }
    let host = rest.split('#').next()?.trim().to_ascii_lowercase();
    if host == "localhost" || !mellow_address::filtering::valid_host(&host, true) {
        return Some(String::new());
    }
    Some(format!("||{host}^"))
}

fn bounded(line: &str) -> bool {
    if line.len() > 16384 || line.contains(['\0', '\r']) {
        return false;
    }
    // Bound recursive selector parsing on the smaller wasm stack too.
    let mut depth = 0u32;
    for byte in line.bytes() {
        match byte {
            b'(' | b'[' | b'{' => {
                depth += 1;
                if depth > 32 {
                    return false;
                }
            }
            b')' | b']' | b'}' => depth = depth.saturating_sub(1),
            _ => {}
        }
    }
    true
}

pub(super) fn safe_css(css: &str) -> bool {
    if css.contains(['@', '\\', '{', '}']) || css.contains("/*") || css.contains("*/") {
        return false;
    }
    let lower = css.to_ascii_lowercase();
    !["url(", "src(", "image(", "image-set("]
        .iter()
        .any(|needle| lower.contains(needle))
        && !lower
            .split(';')
            .any(|s| s.contains("--") && s.contains(['\'', '"']) && s.contains(':'))
}

// adblock rejects exceptions to removeparam. Match the rest as a positive
// filter in a separate engine, never as a general network exception.
fn keep_parameters(line: &str) -> Option<String> {
    let (pattern, options) = line.strip_prefix("@@")?.rsplit_once('$')?;
    let mut parts: Vec<_> = options.split(',').collect();
    let index = parts
        .iter()
        .position(|v| *v == "removeparam" || v.starts_with("removeparam="))?;
    parts.remove(index);
    let mut result = if pattern.is_empty() {
        "*".to_string()
    } else {
        pattern.to_owned()
    };
    if !parts.iter().any(|p| {
        matches!(
            *p,
            "doc"
                | "document"
                | "subdocument"
                | "frame"
                | "xhr"
                | "xmlhttprequest"
                | "script"
                | "image"
                | "all"
        )
    }) {
        parts.push("all");
    }
    result.push('$');
    result.push_str(&parts.join(","));
    Some(result)
}

enum Rejection {
    Skip,
    NeedsTrust,
    Unsupported,
}

fn classify(line: &str, trust: Trust) -> Result<(Cow<'_, str>, Rule), Rejection> {
    use Rejection::*;
    if line.is_empty()
        || line.starts_with('!')
        || line.starts_with("# ")
        || line.starts_with("[Adblock")
        || line == "#"
    {
        return Err(Skip);
    }
    if !bounded(line) || line.starts_with('<') {
        return Err(Unsupported);
    }
    let normal = host_line(line)
        .map(Cow::Owned)
        .unwrap_or(Cow::Borrowed(line));
    if normal.is_empty() {
        return Err(Skip);
    }
    let opts = options(trust);
    if let Some(allow) = keep_parameters(&normal) {
        if matches!(
            parse_filter(&allow, false, opts),
            Ok(ParsedLine::Network(_))
        ) {
            return Ok((Cow::Owned(allow), Rule::KeepParameters));
        }
        return Err(Unsupported);
    }
    let parsed = parse_filter(&normal, false, opts).map_err(|e| match e {
        FilterParseError::Comment | FilterParseError::Empty => Skip,
        _ => Unsupported,
    })?;
    let kind = match parsed {
        ParsedLine::Cosmetic(rule) if rule.mask.contains(CosmeticFilterMask::SCRIPT_INJECT) => {
            let args = rule.plain_css_selector().ok_or(Unsupported)?;
            let (name, args) = args.split_once(',').unwrap_or((args, ""));
            let name = name.trim();
            if name.is_empty() && !rule.mask.contains(CosmeticFilterMask::UNHIDE)
                || !name
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b"-_.".contains(&c))
                || (args.trim().starts_with('{') && args.trim().ends_with('}'))
            {
                return Err(Unsupported);
            }
            const PRIVILEGED: &[&str] = include!(concat!(env!("OUT_DIR"), "/privileged.rs"));
            let privileged = PRIVILEGED
                .binary_search(&name.strip_suffix(".js").unwrap_or(name))
                .is_ok();
            if privileged && trust != Trust::Trusted {
                return Err(NeedsTrust);
            }
            Rule::Scriptlet
        }
        ParsedLine::Cosmetic(rule) => {
            let suffix = normal.splitn(3, '#').nth(2).ok_or(Unsupported)?;
            if suffix.trim_start().starts_with('^') || !safe_css(suffix) {
                return Err(Unsupported);
            }
            Rule::Cosmetic {
                plain: rule.action.is_none() && rule.plain_css_selector().is_some(),
            }
        }
        ParsedLine::Network(rule) => {
            if rule.is_csp() {
                let value = rule
                    .modifier_option
                    .unwrap_or_default()
                    .to_ascii_lowercase();
                if value.contains("report-uri")
                    || value.contains("report-to")
                    || value.chars().any(char::is_control)
                {
                    return Err(Unsupported);
                }
            }
            if rule.is_redirect() {
                let name = rule.modifier_option.unwrap_or_default();
                if name.starts_with("trusted-") && trust != Trust::Trusted {
                    return Err(NeedsTrust);
                }
                if name.contains(['\\', '%', '<', '>', '\'', '"'])
                    || name.starts_with("data:")
                    || name.contains("://")
                {
                    return Err(Unsupported);
                }
            }
            let doc_only = rule.mask.contains(NetworkFilterMask::FROM_DOCUMENT)
                && !rule.mask.intersects(NetworkFilterMask::FROM_NETWORK_TYPES);
            let method = rule.mask.intersects(NetworkFilterMask::FROM_ANY_METHODS);
            Rule::Network {
                webkit: !doc_only
                    && !method
                    && !rule.is_csp()
                    && !rule.is_removeparam()
                    && !rule.is_generic_hide(),
                redirect: rule.is_redirect(),
                generic_hide: rule.is_generic_hide(),
            }
        }
    };
    Ok((normal, kind))
}

pub(super) fn scan(text: &str, trust: Trust, mut accept: impl FnMut(&str, Rule)) -> Summary {
    let mut summary = Summary::default();
    for (number, raw) in text.trim_start_matches('\u{feff}').lines().enumerate() {
        let reason = match classify(raw.trim(), trust) {
            Ok((line, rule)) => {
                match rule {
                    Rule::Cosmetic { .. } => summary.cosmetic += 1,
                    Rule::Scriptlet => summary.scriptlets += 1,
                    _ => summary.network += 1,
                }
                accept(&line, rule);
                continue;
            }
            Err(Rejection::Skip) => continue,
            Err(Rejection::NeedsTrust) => {
                summary.needs_trust += 1;
                "This rule needs trust."
            }
            Err(Rejection::Unsupported) => {
                summary.unsupported += 1;
                "This rule is invalid or unsupported."
            }
        };
        if summary.errors.len() < 200 {
            summary.errors.push(LineError {
                line: number as u32 + 1,
                reason: reason.into(),
            });
        }
    }
    summary
}

/// Count rules without evaluating list code. Treat a whole dotted DNS name
/// or hosts-file entry as a host rule on that line, even in a mixed list.
/// ABP patterns with operators, paths or options retain their own syntax.
/// Errors identify the source line without including its text.
pub fn inspect(text: &str, trust: Trust) -> Summary {
    if text.len() <= LIST_LIMIT
        && let Ok(result) = std::panic::catch_unwind(|| scan(text, trust, |_, _| {}))
    {
        return result;
    }
    Summary {
        unsupported: 1,
        errors: vec![LineError {
            line: 1,
            reason: "The filter list could not be read.".into(),
        }],
        ..Default::default()
    }
}
