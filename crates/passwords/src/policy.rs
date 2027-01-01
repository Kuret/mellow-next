//! Website matching is advisory. The helper also checks the live item and the
//! adapter must independently verify the focused document before delivery.
use crate::connector::{Behavior, Destination, Secret, Site};
use rand::{RngCore, rngs::OsRng};
use url::{Host, Url};
use zeroize::Zeroizing;

/// Accept only unambiguous HTTPS authorities. Nothing from the page path,
/// query or fragment belongs in a match, prompt, or new login.
pub fn destination(raw: &str) -> Option<Destination> {
    let (scheme, rest) = raw.split_once("://")?;
    let authority = rest.split(['/', '?', '#']).next()?;
    if !scheme.eq_ignore_ascii_case("https")
        || authority.is_empty()
        || authority.contains(['@', '\\', '%'])
        || raw.chars().any(|c| c.is_control() || c.is_whitespace())
    {
        return None;
    }
    let url = Url::parse(raw).ok()?;
    if url.port() == Some(0) || !url.username().is_empty() || url.password().is_some() {
        return None;
    }
    let domain = match url.host()? {
        Host::Domain(host) => {
            if host.len() > 253 || host.split('.').any(|s| s.is_empty() || s.len() > 63) {
                return None;
            }
            if host == "localhost" || host.ends_with(".localhost") || !host.contains('.') {
                None
            } else {
                psl::domain_str(host).map(str::to_owned)
            }
        }
        _ => None,
    };
    Some(Destination {
        origin: url.origin().ascii_serialization(),
        domain,
    })
}

pub fn matches(site: &Site, dest: &Destination) -> bool {
    if site.behavior == Behavior::Never {
        return false;
    }
    let Some(source) = destination(&site.origin) else {
        return false;
    };
    source.origin == dest.origin
        || (site.behavior == Behavior::Anywhere
            && source.domain.is_some()
            && source.domain == dest.domain)
}

/// A return value permits showing a separate confirmation, never a fill.
pub fn manual_origin(sites: &[Site], dest: &Destination) -> Option<String> {
    if sites
        .iter()
        .any(|s| s.behavior == Behavior::Never || matches(s, dest))
    {
        return None;
    }
    sites
        .iter()
        .filter(|s| s.behavior == Behavior::Anywhere)
        .find_map(|s| Some(destination(&s.origin)?.origin))
}

/// Rejection sampling keeps all eligible strings of the chosen length equally
/// likely. Unsupported form patterns must be rejected before calling this.
pub fn generate(min: Option<u32>, max: Option<u32>) -> Option<Secret> {
    const ALPHABET: &[u8; 64] = b"abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789-_";
    let lower = min.unwrap_or(0).max(16);
    let upper = max.unwrap_or(128).min(128);
    if lower > upper {
        return None;
    }
    let mut bytes = Zeroizing::new(vec![0u8; 20u32.clamp(lower, upper) as usize]);
    for _ in 0..128 {
        OsRng.try_fill_bytes(&mut bytes).ok()?;
        for byte in bytes.iter_mut() {
            *byte = ALPHABET[usize::from(*byte & 63)];
        }
        if bytes.iter().any(u8::is_ascii_lowercase)
            && bytes.iter().any(u8::is_ascii_uppercase)
            && bytes.iter().any(u8::is_ascii_digit)
            && bytes.iter().any(u8::is_ascii_punctuation)
        {
            return Secret::new(std::mem::take(&mut *bytes)).ok();
        }
    }
    None
}
