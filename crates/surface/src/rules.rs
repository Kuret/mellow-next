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
/// Leaves room for the envelope within MAX_PACKET.
pub const MAX_RULES_UPDATE: usize = 90 * 1024;

/// An immutable base digest and a private in-memory overlay for new documents.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RulesUpdate {
    pub generation: u64,
    /// SHA-256 of the base file as 64 lowercase hex digits.
    pub base: String,
    pub overlay: Overlay,
}

/// One document-local count. No paths, queries or request bodies cross the pipe.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Hit {
    pub host: String,
    pub kind: Kind,
    pub count: u32,
}

impl RulesUpdate {
    /// Checks the hash format, the host names and the encoded size.
    pub fn valid(&self) -> bool {
        self.base.len() == 64
            && self
                .base
                .bytes()
                .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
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
