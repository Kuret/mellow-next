//! What each phone engine can filter, for the limits that the shield prints.
//! The field names match `mellow_surface::Capabilities`, which the desktop
//! adapters fill in. The phones have no helper and don't link that crate.

/// The scope an adapter can enforce when the owner disables a site.
#[derive(Clone, Copy, Debug, Eq, PartialEq, uniffi::Enum)]
pub enum SiteScope {
    /// Cover the registrable domain and all its subdomains, with exact overrides.
    Domain,
    /// Only the exact host can be switched, even for a domain-wide preference.
    ExactHost,
}

/// Static per engine and build. A flag promises support for that feature,
/// within the documented limits of the engine.
#[derive(Clone, Copy, Debug, Eq, PartialEq, uniffi::Record)]
pub struct Capabilities {
    /// Apply network rules before sending supported requests.
    pub network: bool,
    /// Check WebSocket handshakes against network rules.
    pub websockets: bool,
    /// Serve a named replacement from the pinned library or a built-in resource.
    pub redirects: bool,
    /// Remove matching query parameters before dispatch.
    pub removeparam: bool,
    /// Hide elements using the applicable CSS selectors.
    pub cosmetic: bool,
    /// Run supported procedural selectors and actions.
    pub procedural: bool,
    /// Run permitted scriptlets from the pinned library at document start.
    pub scriptlets: bool,
    /// Apply Content Security Policy rules to document responses.
    pub csp: bool,
    /// Stop malicious main navigations before opening the destination.
    pub stop: bool,
    /// Report per-document blocked counts and recent host and kind totals.
    pub counts: bool,
    /// Granularity of site exceptions enforced by this engine.
    pub site_scope: SiteScope,
}

/// The engine that shows a page on a phone.
#[derive(Clone, Copy, Debug, Eq, PartialEq, uniffi::Enum)]
pub enum PhoneEngine {
    GeckoView,
    AndroidWebView,
    WebKit,
}

/// The constant for the engine showing a page. Android WebView only sees
/// the first address of a redirect chain, which no flag here can say.
#[uniffi::export]
pub fn filter_capabilities(engine: PhoneEngine) -> Capabilities {
    let all = Capabilities {
        network: true,
        websockets: true,
        redirects: true,
        removeparam: true,
        cosmetic: true,
        procedural: true,
        scriptlets: true,
        csp: true,
        stop: true,
        counts: true,
        site_scope: SiteScope::Domain,
    };
    match engine {
        PhoneEngine::GeckoView => all,
        PhoneEngine::AndroidWebView => Capabilities {
            websockets: false,
            removeparam: false,
            scriptlets: false,
            csp: false,
            ..all
        },
        PhoneEngine::WebKit => Capabilities {
            redirects: false,
            removeparam: false,
            csp: false,
            counts: false,
            ..all
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mellow_surface as shared;

    /// Both records are taken apart by name, so a field that only one of
    /// them has does not compile.
    #[test]
    fn the_phone_record_has_the_fields_of_the_desktop_record() {
        for engine in [
            PhoneEngine::GeckoView,
            PhoneEngine::AndroidWebView,
            PhoneEngine::WebKit,
        ] {
            let Capabilities {
                network,
                websockets,
                redirects,
                removeparam,
                cosmetic,
                procedural,
                scriptlets,
                csp,
                stop,
                counts,
                site_scope,
            } = filter_capabilities(engine);
            let desktop = shared::Capabilities {
                network,
                websockets,
                redirects,
                removeparam,
                cosmetic,
                procedural,
                scriptlets,
                csp,
                stop,
                counts,
                site_scope: match site_scope {
                    SiteScope::Domain => shared::SiteScope::Domain,
                    SiteScope::ExactHost => shared::SiteScope::ExactHost,
                },
            };
            assert!(desktop.network && desktop.cosmetic && desktop.stop);
        }
    }
}
