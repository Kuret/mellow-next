//! Conventions shared by registration and live synchronization.
use sha2::{Digest, Sha256};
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
