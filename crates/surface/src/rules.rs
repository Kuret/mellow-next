use mellow_address::filtering::valid_host;
pub use mellow_address::filtering::{Kind, Overlay, SiteRule};
use serde::{Deserialize, Serialize};

/// The helper exits with this code if it cannot use its rules. No page was
/// opened. The codes 224 and 225 are in profile.rs.
pub const RULES_UNUSABLE: i32 = 226;
/// Absolute folder with the compiled rules. The helper joins it only with
/// `<64 hex digits>.rules`.
pub const RULES_DIR: &str = "MELLOW_BLOCKING_DIR";
/// Absolute path of library.json. Its checksum is part of the helper.
pub const LIBRARY: &str = "MELLOW_BLOCKING_LIBRARY";
/// Maximum serialized update. The command frame has room for its envelope.
pub const MAX_RULES_UPDATE: usize = 256 * 1024;

/// An immutable base digest and a private in-memory overlay for new documents.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RulesUpdate {
    pub generation: u64,
    /// SHA-256 of the base file as 64 lowercase hex digits.
    pub base: String,
    /// WebKit only, in attach order. Each lowercase SHA-256 names a
    /// <digest>.json in the rules directory. Verify it before attaching.
    /// Other engines ignore this field.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub lists: Vec<String>,
    pub overlay: Overlay,
}

/// One document-local count. No paths, queries or request bodies cross the pipe.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Hit {
    pub host: String,
    pub kind: Kind,
    /// Total for this host and kind in the current main document. Replace the row.
    pub count: u32,
}

impl RulesUpdate {
    /// Checks the hash format, the host names and the encoded size.
    pub fn valid(&self) -> bool {
        fn digest(value: &str) -> bool {
            value.len() == 64
                && value
                    .bytes()
                    .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
        }
        digest(&self.base)
            && self.lists.len() <= 32
            && self
                .lists
                .iter()
                .enumerate()
                .all(|(i, id)| digest(id) && !self.lists[..i].contains(id))
            && self.overlay.sites.len() <= 2000
            && self
                .overlay
                .sites
                .iter()
                .all(|s| valid_host(&s.host, s.exact))
            && self.overlay.rules.len() <= 48 * 1024
            && self.overlay.rules.lines().all(|line| line.len() <= 4096)
            && !self.overlay.rules.contains('\0')
            && serde_json::to_vec(self).is_ok_and(|bytes| bytes.len() <= MAX_RULES_UPDATE)
    }
}

/// The scope an adapter can enforce when the owner disables a site.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum SiteScope {
    /// Cover the registrable domain and all its subdomains, with exact overrides.
    Domain,
    /// Only the exact host can be switched, even for a domain-wide preference.
    ExactHost,
}

/// Static per adapter and build. A flag promises support for that feature,
/// subject to the adapter's documented limits. This is not a helper message.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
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
