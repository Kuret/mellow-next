//! Data shared by the policy and the helper protocol. No engine dependency.
use serde::{Deserialize, Serialize};

/// Resource type reported by the engine before a request is sent.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
pub enum Kind {
    Document,
    Frame,
    Script,
    Style,
    Image,
    Font,
    Media,
    Fetch,
    Object,
    Ping,
    Popup,
    WebSocket,
    Other,
}

/// `exact` matches this host only. Otherwise its subdomains match too.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct SiteRule {
    pub host: String,
    pub exact: bool,
    pub on: bool,
}

/// Everything except the lists. Contains no script and no path.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Overlay {
    pub enabled: bool,
    pub sites: Vec<SiteRule>,
    pub rules: String,
    pub trusted: bool,
}

impl Default for Overlay {
    fn default() -> Self {
        Self {
            enabled: true,
            sites: Vec::new(),
            rules: String::new(),
            trusted: false,
        }
    }
}

/// Only canonical web hosts may cross the pipe. An IP address or localhost
/// must never authorize a suffix match. Underscores are allowed only on exact
/// URL hosts. Pass exact for a hit without a switch.
pub fn valid_host(host: &str, exact: bool) -> bool {
    if host.is_empty() || host.len() > 253 {
        return false;
    }
    let Ok(parsed) = url::Host::parse(host) else {
        return false;
    };
    if parsed.to_string() != host {
        return false;
    }
    if host == "localhost" || !matches!(parsed, url::Host::Domain(_)) {
        return exact;
    }
    host.split('.').all(|label| {
        (1..=63).contains(&label.len())
            && !label.starts_with('-')
            && !label.ends_with('-')
            && label
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || c == b'-' || (exact && c == b'_'))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_site_keys_accept_underscores_in_canonical_url_hosts() {
        for host in ["my_site.example.nl", "_service.example", "a_.example"] {
            assert!(valid_host(host, true), "{host}");
            assert!(!valid_host(host, false), "{host}");
        }
        for host in [
            "MY_site.example.nl",
            "my_site.example.nl/",
            "my_site..example.nl",
        ] {
            assert!(!valid_host(host, true), "{host}");
        }
    }

    #[test]
    fn local_addresses_never_grant_a_suffix_exception() {
        for host in ["localhost", "127.0.0.1", "[::1]"] {
            assert!(valid_host(host, true));
            assert!(!valid_host(host, false));
        }
        for host in [
            "",
            "127.1",
            "foo..bar",
            "a:b",
            "a/b",
            "*.example",
            "a#b",
            "%61",
        ] {
            assert!(!valid_host(host, true));
        }
        assert!(valid_host("xn--bcher-kva.example", false));
    }
}
