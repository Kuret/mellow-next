//! macOS comparison policy. Test it on every host, without loading AppKit.
use mellow_address::parse_web;

pub(super) enum Site {
    Origin(String),
    #[cfg(any(test, feature = "mac-webkit-tabs"))]
    Https,
}

impl Site {
    // Limit unencrypted developer pages to canonical numeric loopback. Keep
    // this selection local and out of shared engine preferences.
    pub(super) fn from_url(input: &str) -> Option<Self> {
        let url = parse_web(input)?;
        (input == url.as_str()
            && (url.scheme() == "https" || matches!(url.host_str(), Some("127.0.0.1" | "[::1]"))))
        .then(|| Self::Origin(url.origin().ascii_serialization()))
    }

    #[cfg(any(test, feature = "mac-webkit-tabs"))]
    pub(super) fn tab(first: &str) -> Option<Self> {
        let origin = Self::from_url(first)?;
        // A loopback test stays on its initial port. A public tab can
        // change HTTPS origins but must never downgrade to developer HTTP.
        Some(if first.starts_with("https://") {
            Self::Https
        } else {
            origin
        })
    }

    pub(super) fn contains(&self, candidate: &str) -> bool {
        match self {
            Self::Origin(expected) => {
                matches!(Self::from_url(candidate), Some(Self::Origin(found)) if found == *expected)
            }
            #[cfg(any(test, feature = "mac-webkit-tabs"))]
            Self::Https => candidate.starts_with("https://") && Self::from_url(candidate).is_some(),
        }
    }

    pub(super) fn request(
        &self,
        address: &str,
        method: Option<&str>,
        body: bool,
        form_or_file: bool,
    ) -> bool {
        matches!(method, Some("GET")) && !body && !form_or_file && self.contains(address)
    }

    pub(super) fn response(&self, address: &str, mime: &str, disposition: Option<&str>) -> bool {
        matches!(mime, "text/html" | "application/xhtml+xml" | "text/plain")
            && disposition.is_none_or(|value| {
                value
                    .split(';')
                    .next()
                    .is_some_and(|kind| kind.trim().eq_ignore_ascii_case("inline"))
            })
            && self.contains(address)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_canonical_web_addresses_can_start_the_native_comparison() {
        for url in [
            "https://example.test/",
            "https://example.test:8443/product#photos",
            "http://127.0.0.1:8000/dev",
            "http://[::1]:8000/",
        ] {
            assert!(Site::from_url(url).is_some(), "{url}");
        }
        for url in [
            "http://example.test/",
            "http://localhost/",
            "http://127.1:8000/",
            "https://login@example.test/",
            "https://EXAMPLE.test:443/",
            "https://example.test/../admin",
            "https://example.test/\\missing",
            "file:///tmp/chosen",
            "javascript:void(0)",
            "about:blank",
            "https://example.test/?mellow-link-v1:secret",
        ] {
            assert!(Site::from_url(url).is_none(), "{url}");
        }
    }

    #[test]
    fn ordinary_tabs_can_follow_https_links_without_relaxing_the_comparison_policy() {
        let tab = Site::tab("https://store.example/start").unwrap();
        let other = "https://docs.example/manual?q=123";
        assert!(tab.request(other, Some("GET"), false, false));
        assert!(tab.response(other, "text/html", None));
        assert!(
            !Site::from_url("https://store.example/start")
                .unwrap()
                .contains(other)
        );
        assert!(!tab.request(other, Some("POST"), false, false));
        assert!(!tab.request(other, Some("GET"), false, true));
        assert!(!tab.request(other, Some("GET"), true, false));
        assert!(!tab.response(other, "text/html", Some("attachment")));
        for target in [
            "http://127.0.0.1:8080/",
            "http://other.example/",
            "https://me@docs.example/",
            "https://docs.example/?mellow-link-v1:secret",
            "file:///etc/hosts",
            "data:text/html,test",
        ] {
            assert!(!tab.contains(target), "{target}");
        }
        let local = Site::tab("http://127.0.0.1:8080/").unwrap();
        assert!(local.contains("http://127.0.0.1:8080/entry"));
        assert!(!local.contains("http://127.0.0.1:9000/"));
        assert!(!local.contains(other));
    }

    #[test]
    fn redirects_and_active_documents_stay_at_the_original_origin() {
        let site = Site::from_url("https://example.test/shop").unwrap();
        for url in [
            "https://example.test/cart",
            "https://example.test/shop#item",
        ] {
            assert!(site.request(url, Some("GET"), false, false));
            assert!(site.response(url, "text/html", Some("INLINE; filename=demo.html")));
        }
        for url in [
            "https://example.test:8443/",
            "https://example.test.other/",
            "https://other.example.test/",
            "https://example.test@other.test/",
            "https://example.test./",
            "http://127.0.0.1:8080/",
            "file:///tmp/index.html",
        ] {
            assert!(!site.request(url, Some("GET"), false, false));
            assert!(!site.response(url, "text/html", None));
        }
    }

    #[test]
    fn post_bodies_forms_and_attachments_do_not_enter_a_linked_pane() {
        let url = "https://example.test/work";
        let site = Site::from_url(url).unwrap();
        for method in [None, Some("HEAD"), Some("POST"), Some("get")] {
            assert!(!site.request(url, method, false, false));
        }
        assert!(!site.request(url, Some("GET"), true, false));
        assert!(!site.request(url, Some("GET"), false, true));
        assert!(!site.response(url, "text/html", Some("attachment; filename=index.html")));
        assert!(!site.response(url, "text/html", Some("")));
        assert!(!site.response(url, "application/pdf", None));
        assert!(site.response(url, "text/plain", None));
    }
}
