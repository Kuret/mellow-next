use super::*;
use adblock::request::Request;
use base64::{Engine as _, prelude::BASE64_STANDARD};
use mellow_address::filtering::valid_host;

impl Query<'_> {
    fn request(&self) -> Option<Request> {
        let kind = match self.kind {
            Kind::Document => "document",
            Kind::Frame => "sub_frame",
            Kind::Script => "script",
            Kind::Style => "stylesheet",
            Kind::Image => "image",
            Kind::Font => "font",
            Kind::Media => "media",
            Kind::Fetch => "xhr",
            Kind::Object => "object",
            Kind::Ping => "ping",
            Kind::Popup => "popup",
            Kind::WebSocket => "websocket",
            Kind::Other => "other",
        };
        Request::new(self.url, self.source, kind, self.method)
            .or_else(|_| Request::new(self.url, "", kind, self.method))
            .ok()
    }
}

fn replacement(data: &str) -> Option<Verdict> {
    let (mime, encoded) = data.strip_prefix("data:")?.split_once(";base64,")?;
    Some(Verdict::Replace {
        mime: mime.into(),
        body: BASE64_STANDARD.decode(encoded).ok()?,
    })
}

impl Policy {
    /// Attach a bounded, in-memory overlay to the verified base and library.
    pub fn new(
        base: Arc<Base>,
        library: Arc<Library>,
        overlay: &Overlay,
    ) -> Result<Arc<Self>, OpenError> {
        if overlay.sites.len() > 2000
            || overlay.rules.len() > 48 * 1024
            || overlay.rules.contains('\0')
            || overlay.rules.lines().any(|s| s.len() > 4096)
            || overlay.sites.iter().any(|s| !valid_host(&s.host, s.exact))
        {
            return Err(OpenError::Overlay);
        }
        let source = Source {
            id: "owner",
            text: &overlay.rules,
            trust: if overlay.trusted {
                Trust::Trusted
            } else {
                Trust::Standard
            },
            stop: false,
        };
        let target = base.target;
        let (mut owner, _) =
            std::panic::catch_unwind(|| files::Engines::build(target, &[source], false))
                .map_err(|_| OpenError::Overlay)?
                .map_err(|_| OpenError::Overlay)?;
        // Every Library has the same pinned digest. Multiple generations may
        // attach it concurrently to the same immutable mapping.
        base.library.get_or_init(|| library);
        owner
            .main
            .use_resource_storage(library::Backend(base.library.clone()));
        let mut exact = BTreeMap::new();
        let mut domains = BTreeMap::new();
        for site in &overlay.sites {
            let map = if site.exact { &mut exact } else { &mut domains };
            map.insert(site.host.clone(), site.on);
        }
        Ok(Arc::new(Self {
            base,
            owner,
            enabled: overlay.enabled,
            exact,
            domains,
        }))
    }

    /// Probe the underlying engine even when the owner disabled filtering.
    /// The reserved .invalid sentinels never cause network traffic.
    pub fn self_check(&self) -> bool {
        let engine = &self.base.engines.main;
        let top = "https://check.mellow.invalid/";
        let check = |url| {
            Request::new(url, top, "script", "GET")
                .ok()
                .map(|r| engine.check_network_request(&r).should_block())
        };
        check("https://blocked.mellow.invalid/test.js") == Some(true)
            && check("https://allowed.mellow.invalid/test.js") == Some(false)
            && engine
                .url_cosmetic_resources(top)
                .hide_selectors
                .contains(".mellow-self-check")
    }

    /// Use the most specific top-level site rule, falling back to the overlay switch.
    pub fn active(&self, top: &str) -> bool {
        if self.exact.is_empty() && self.domains.is_empty() {
            return self.enabled;
        }
        let Some(url) = mellow_address::parse_web(top) else {
            return self.enabled;
        };
        let Some(host) = url.host_str() else {
            return self.enabled;
        };
        let mut host = host.trim_end_matches('.');
        if let Some(on) = self.exact.get(host) {
            return *on;
        }
        loop {
            if let Some(on) = self.domains.get(host) {
                return *on;
            }
            let Some((_, suffix)) = host.split_once('.') else {
                return self.enabled;
            };
            host = suffix;
        }
    }

    /// Allow disabled sites first. Only the stop engine can refuse a main
    /// document. Owner rules take precedence over a list's block or exception.
    /// Apply parameter removal last, unless either layer preserves parameters.
    pub fn check(&self, q: &Query<'_>) -> Verdict {
        if !self.active(q.top) {
            return Verdict::Allow;
        }
        let Some(req) = q.request() else {
            return Verdict::Allow;
        };
        let base = &self.base.engines;
        let target = self.base.target;
        let document = q.kind == Kind::Document;
        if document && base.stop.check_network_request(&req).should_block() {
            return Verdict::Stop;
        }
        let original = base.main.check_network_request(&req);
        // Force exception lookup even when the owner has no blocking rule.
        // Query owner blocks independently so they can override replacements.
        let owner = self
            .owner
            .main
            .check_network_request_subset(&req, false, true);
        if !document
            && (owner.should_block() || (owner.exception.is_none() && original.should_block()))
        {
            let redirect = owner.redirect.as_deref().or_else(|| {
                if owner.should_block() {
                    None
                } else {
                    original.redirect.as_deref()
                }
            });
            if target.flavor != Flavor::WebKit
                && let Some(result) = redirect.and_then(replacement)
            {
                return result;
            }
            return Verdict::Block;
        }
        if target.flavor == Flavor::WebKit
            || (target.flavor == Flavor::Chromium && target.mobile)
            || (owner.rewritten_url.is_none() && original.rewritten_url.is_none())
            || base.keep.check_network_request(&req).should_block()
            || self.owner.keep.check_network_request(&req).should_block()
        {
            return Verdict::Allow;
        }
        match (original.rewritten_url, owner.rewritten_url) {
            (Some(url), Some(_)) => {
                let combined = Query { url: &url, ..*q }
                    .request()
                    .and_then(|r| self.owner.main.check_network_request(&r).rewritten_url);
                Verdict::Rewrite(combined.unwrap_or(url))
            }
            (Some(url), None) | (None, Some(url)) => Verdict::Rewrite(url),
            _ => Verdict::Allow,
        }
    }
}
