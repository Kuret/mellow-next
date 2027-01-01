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
