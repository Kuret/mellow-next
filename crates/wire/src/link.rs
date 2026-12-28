//! Conventions shared by registration and live synchronization.
use sha2::{Digest, Sha256};
mod transport;
pub use transport::{Authentication, Transport, valid_bearer};
use url::Url;

pub type Credential = [u8; 32];

pub fn credential_digest(token: &str) -> Credential {
    Sha256::digest(token.as_bytes()).into()
}

pub fn valid_endpoint(endpoint: &str) -> bool {
    let Ok(url) = Url::parse(endpoint) else {
        return false;
    };
    let local = matches!(url.host(),Some(url::Host::Ipv4(ip)) if ip.is_loopback())
        || matches!(url.host(),Some(url::Host::Ipv6(ip)) if ip.is_loopback());
    url.username().is_empty()
        && url.password().is_none()
        && url.query().is_none()
        && url.fragment().is_none()
        && url.path() == "/v1/live"
        && (url.scheme() == "wss" || (local && url.scheme() == "ws"))
}
mod code;
pub use code::{LinkCode, MAX_CODE};

use crate::{Id, Stream};
use serde::{Deserialize, Serialize};

pub const VERSION: u16 = 1;
pub const MAX_FRAME: usize = 64 * 1024;
pub const MAX_GRANT: usize = 48 * 1024;
pub const MAX_SEALED: usize = 2048;

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Ticket {
    pub stream: Stream,
    pub permit: Credential,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Candidate {
    pub device: Id,
    pub credential: Credential,
    /// Empty only for first setup. The check digits are encrypted on the
    /// requesting device and entered locally on the approving device.
    pub proof: String,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Request {
    pub version: u16,
    pub ticket: Ticket,
    pub action: Action,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub enum Action {
    // Existing paired device
    Invite,
    Inspect,
    Approve {
        candidate: Candidate,
        grant: String,
        #[serde(default)]
        revision: crate::devices::Revision,
    },
    Cancel,
    // Out-of-band, one-time invitation
    Apply(Candidate),
    // Candidate's private device credential
    Collect(Id),
    Activate(Id),
    Withdraw(Id),
}

#[derive(PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub enum Reply {
    Pending,
    Review(Candidate),
    Approved,
    Grant(String),
    Active(Id),
    Cancelled,
    Denied,
    Busy,
}
