//! Address interpretation is a local user action. A URL from a renderer or a
//! synchronized tab is always parsed strictly, never retried as a search.
mod dialog;
mod download;
pub mod filtering;
mod shield;
mod upload;
pub use dialog::{dialog_message, dialog_origin, dialog_value};
pub use download::{DOWNLOAD_LIMIT, download_name};
pub use shield::{blocked, blocked_host, filter_domains};
pub use upload::{MAX_UPLOAD_FILES, UPLOAD_LIMIT, upload_name};
use url::{Host, Position, Url};

pub const MAX_ADDRESS: usize = 8192;
pub const SEARCH_ENGINES: [&str; 4] = ["DuckDuckGo", "Google", "Kagi", "Brave"];

#[derive(Debug, PartialEq, Eq)]
pub struct Destination {
    pub url: String,
    pub host: String,
    pub search: bool,
}

pub fn unsafe_text(c: char) -> bool {
    c.is_control()
        || matches!(c, '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
}

// A copied pairing code may land in Finder, even after a search prefix.
// Keep these local-only strings out of shared URLs and search requests.
pub fn contains_device_code(raw: &str) -> bool {
    if !raw.contains("1:") && !raw.contains("1%3") {
        return false;
    }
    let input = raw.to_ascii_lowercase();
    [
        "mellow-setup-v1",
        "mellow-link-v1",
        "mellow-recovery-v1",
        "mellow-server-v1",
    ]
    .iter()
    .any(|tag| {
        input.match_indices(tag).any(|(index, _)| {
            let suffix = &input[index + tag.len()..];
            suffix.starts_with(':') || suffix.starts_with("%3a")
        })
    })
}

pub fn parse_web(raw: &str) -> Option<Url> {
    if raw.len() > MAX_ADDRESS
        || contains_device_code(raw)
        || raw.trim() != raw
        || raw.contains('\\')
        || raw.chars().any(unsafe_text)
    {
        return None;
    }
    let (_, after) = raw.split_once("://")?;
    let authority = after.split(['/', '?', '#']).next()?;
    if authority.is_empty() || authority.contains('@') {
        return None;
    }
    let u = Url::parse(raw).ok()?;
    (u.as_str().len() <= MAX_ADDRESS
        && matches!(u.scheme(), "http" | "https")
        && u.has_host()
        && u.username().is_empty()
        && u.password().is_none())
    .then_some(u)
}

fn destination(u: Url, search: bool) -> Destination {
    Destination {
        host: u[Position::BeforeHost..Position::AfterPort].to_owned(),
        url: u.into(),
        search,
    }
}

pub fn page(raw: &str) -> Option<Destination> {
    Some(destination(parse_web(raw)?, false))
}

fn search(query: &str, engine: &str) -> Option<Destination> {
    let base = match engine {
        "Google" => "https://www.google.com/search",
        "Kagi" => "https://kagi.com/search",
        "Brave" => "https://search.brave.com/search",
        _ => "https://duckduckgo.com/",
    };
    let mut url = Url::parse(base).ok()?;
    url.query_pairs_mut().append_pair("q", query);
    (url.as_str().len() <= MAX_ADDRESS).then(|| destination(url, true))
}

/// Only an explicit submission calls this. Suggestions never send keystrokes to a service.
pub fn resolve(input: &str, engine: &str) -> Option<Destination> {
    let raw = input.trim();
    if raw.is_empty()
        || raw.len() > MAX_ADDRESS
        || contains_device_code(raw)
        || raw.chars().any(unsafe_text)
    {
        return None;
    }
    if let Some(q) = raw.strip_prefix('?') {
        let q = q.trim();
        return (!q.is_empty()).then(|| search(q, engine))?;
    }
    let head = raw.split(['/', '?', '#']).next()?;
    if head.contains(char::is_whitespace) {
        let first = head.split_whitespace().next()?;
        if first.contains(':') || first.starts_with(['/', '\\', '~']) {
            return None;
        }
        return search(raw, engine);
    }
    if raw.starts_with("//") {
        return page(&format!("https:{raw}"));
    }
    if raw.starts_with(['/', '\\', '~']) || head.contains('@') {
        return None;
    }
    if raw.contains("://") && head.ends_with(':') {
        return page(raw);
    }
    let explicit_port = head.rsplit_once(':').is_some_and(|(host, port)| {
        !host.is_empty()
            && !port.is_empty()
            && port.bytes().all(|c| c.is_ascii_digit())
            && (host.contains('.') || host.ends_with(']') || host.eq_ignore_ascii_case("localhost"))
    });
    let looks_addressed = head.contains('.')
        || head.starts_with('[')
        || head.eq_ignore_ascii_case("localhost")
        || explicit_port;
    if !looks_addressed {
        // A scheme that the browser doesn't recognize must never become a query.
        if head.contains(':') || raw.contains('\\') {
            return None;
        }
        return search(raw, engine);
    }
    let mut url = parse_web(&format!("https://{raw}"))?;
    if matches!(url.host(), Some(Host::Ipv4(a)) if a.is_loopback())
        || matches!(url.host(), Some(Host::Ipv6(a)) if a.is_loopback())
        || url
            .domain()
            .is_some_and(|h| h == "localhost" || h.ends_with(".localhost"))
    {
        url = parse_web(&format!("http://{raw}"))?;
    }
    Some(destination(url, false))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn addresses_keep_paths_nondefault_ports_queries_and_fragments() {
        for (input, url, host) in [
            (
                "  Example.org/a b?x=5#intro  ",
                "https://example.org/a%20b?x=5#intro",
                "example.org",
            ),
            (
                "http://example.test:8080/",
                "http://example.test:8080/",
                "example.test:8080",
            ),
            (
                "example.test:8443/path",
                "https://example.test:8443/path",
                "example.test:8443",
            ),
            (
                "//docs.example.org",
                "https://docs.example.org/",
                "docs.example.org",
            ),
            ("localhost:8080", "http://localhost:8080/", "localhost:8080"),
            ("localhost:443", "http://localhost:443/", "localhost:443"),
            (
                "127.0.0.1:8123/a",
                "http://127.0.0.1:8123/a",
                "127.0.0.1:8123",
            ),
            ("[::1]:8080/", "http://[::1]:8080/", "[::1]:8080"),
            (
                "bücher.example",
                "https://xn--bcher-kva.example/",
                "xn--bcher-kva.example",
            ),
            (
                "https://localhost/dev",
                "https://localhost/dev",
                "localhost",
            ),
        ] {
            let item = resolve(input, "").unwrap();
            assert_eq!(item.url, url);
            assert_eq!(item.host, host);
            assert!(!item.search);
            assert_eq!(page(&item.url), Some(item));
        }
    }

    #[test]
    fn a_search_encodes_the_whole_query_once() {
        for text in [
            "rust & café + / #",
            "clippy",
            "how do I use mail.example?",
            "3.14 is pi",
        ] {
            for engine in SEARCH_ENGINES {
                let item = resolve(text, engine).unwrap();
                assert!(item.search);
                let u = Url::parse(&item.url).unwrap();
                assert_eq!(
                    u.query_pairs().collect::<Vec<_>>(),
                    [("q".into(), text.into())]
                );
            }
        }
        assert_eq!(
            resolve("?example.org", "Kagi").unwrap().url,
            "https://kagi.com/search?q=example.org"
        );
        assert!(page("a search").is_none());
    }

    #[test]
    fn malformed_addresses_and_privileged_schemes_are_never_sent_to_search() {
        for s in [
            "",
            " ",
            "?",
            "file:///etc/hosts",
            "/home/user",
            "C:\\data",
            "javascript:alert(1)",
            "javascript: alert(1)",
            "mellow-link-v1:abcd.efgh.ijkl",
            "? mellow-setup-v1:abcd.efgh.ijkl",
            "? mellow-recovery-v1:abcd.efgh.ijkl",
            "? new mellow-server-v1:abcd.efgh.ijkl",
            "https://example.test/?q=MELLOW-SERVER-v1%3aabcd",
            "how to restore Mellow-recovery-v1:secret",
            "https://example.test/?q=mellow-recovery-v1%3Asecret",
            "how to use mellow-link-v1:abcd.efgh.ijkl",
            "https://example.test/?q=mellow-link-v1:abcd.efgh.ijkl",
            "data: some private text",
            "mailto:me@example.com",
            "data:text/html,test",
            "tel:1234",
            "about:blank",
            "chrome://flags",
            "https://me:password@example.org/",
            "me:password@example.org",
            "https://@example.org/",
            "https:///empty",
            "https://example.org\\@test.net",
            "https://localhost:999999",
            "http://",
            "https://exa\nmple.org",
            "foo:\u{202e}bar",
        ] {
            assert_eq!(resolve(s, ""), None, "{s}");
            assert_eq!(page(s), None, "{s}");
        }
        assert!(resolve(&"漢".repeat(3000), "").is_none());
    }
}
