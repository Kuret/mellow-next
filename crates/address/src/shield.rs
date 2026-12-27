//! Host matching only. Main-frame navigation, local exceptions and engine
//! policies are decided by the caller. Never sends a hostname to a service.
use std::{collections::HashSet, sync::LazyLock};
use url::Url;

// AdAway default blocklist, Kicelo, Dominik Schuermann and contributors.
// https://github.com/AdAway/adaway.github.io/blob/40757f166b5d1534e67400b5b93f5c822ae84319/hosts.txt
// CC BY 3.0 https://creativecommons.org/licenses/by/3.0/
// The distribution includes the original file. Ignore address mappings,
// comments and localhost. Also match subdomains at a DNS label boundary.
static HOSTS: LazyLock<HashSet<&'static str>> = LazyLock::new(|| {
    let source = include_str!("../data/adaway.txt");
    let mut hosts: HashSet<_> = source
        .lines()
        .filter_map(|line| {
            let mut words = line.split_ascii_whitespace();
            if words.next()? != "127.0.0.1" {
                return None;
            }
            let domain = words.next()?;
            (domain.contains('.')
                && domain
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'-')))
            .then_some(domain)
        })
        .collect();
    // Common desktop endpoints outside the mobile-oriented list.
    hosts.extend([
        "doubleclick.net",
        "google-analytics.com",
        "googlesyndication.com",
        "googleadservices.com",
        "googletagservices.com",
        "adnxs.com",
        "adsrvr.org",
        "analytics.twitter.com",
        "scorecardresearch.com",
        "adform.net",
        "clarity.ms",
        "pixel.facebook.com",
        "hotjar.com",
        "hotjar.io",
        "criteo.com",
        "criteo.net",
        "pubmatic.com",
        "rubiconproject.com",
        "taboola.com",
        "outbrain.com",
        "ads.linkedin.com",
        "snap.licdn.com",
        "bat.bing.com",
    ]);
    hosts
});

pub fn filter_domains() -> Vec<&'static str> {
    let mut names: Vec<_> = HOSTS.iter().copied().collect();
    names.sort_unstable();
    names
}

pub fn blocked_host(host: &str) -> bool {
    let mut part = host.trim_end_matches('.');
    while part.contains('.') {
        if HOSTS.contains(part) {
            return true;
        }
        let Some((_, suffix)) = part.split_once('.') else {
            break;
        };
        part = suffix;
    }
    false
}

pub fn blocked(raw: &str) -> bool {
    Url::parse(raw).is_ok_and(|u| u.domain().is_some_and(blocked_host))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn matches_tracker_hosts_without_broad_substring_checks() {
        assert!(filter_domains().len() > 6400);
        for u in [
            "https://xyz.DoubleClick.NET./track",
            "https://analytics.163.com/index",
            "https://bat.bing.com",
            "https://a.google-analytics.com/g",
            "wss://adform.net:345/",
        ] {
            assert!(blocked(u), "{u}");
        }
        for u in [
            "http://localhost:9030/",
            "https://example.test/ads/doubleclick.net",
            "https://notdoubleclick.net/",
            "https://doubleclick.net.example.test:8443/",
            "https://www.google.com/",
            "https://apple.com/",
            "https://github.com/",
        ] {
            assert!(!blocked(u), "{u}");
        }
    }
}
