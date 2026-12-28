//! The direct transport pin is part of the local endpoint, stripped before
//! the WebSocket request. Its signing seeds are tagged so that removing or
//! corrupting a pin can never turn such a seed into a bearer credential.
use super::{Credential, credential_digest};
use crate::direct::Identity;
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD as B64};
use rand::{RngCore, rngs::OsRng};
use url::Url;
use zeroize::Zeroizing;

pub(super) const SIGNING: &str = "ml65:";
const DIRECT: &str = "/v1/direct/";

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Transport {
    Proxy,
    Direct(Credential),
}

pub enum Authentication<'a> {
    Bearer(&'a str),
    Key { identity: Identity, pin: Credential },
}

impl Transport {
    pub fn parse(endpoint: &str) -> Option<Self> {
        let url = Url::parse(endpoint).ok()?;
        if url.as_str() != endpoint
            || url.host().is_none()
            || url.port() == Some(0)
            || !url.username().is_empty()
            || url.password().is_some()
            || url.query().is_some()
            || url.fragment().is_some()
        {
            return None;
        }
        let local = matches!(url.host(),Some(url::Host::Ipv4(ip)) if ip.is_loopback())
            || matches!(url.host(),Some(url::Host::Ipv6(ip)) if ip.is_loopback());
        if url.path() == "/v1/live" && (url.scheme() == "wss" || local && url.scheme() == "ws") {
            return Some(Self::Proxy);
        }
        if url.scheme() != "wss" {
            return None;
        }
        let raw = url.path().strip_prefix(DIRECT)?.strip_suffix("/live")?;
        let pin: Credential = B64.decode(raw).ok()?.try_into().ok()?;
        (pin != [0; 32]).then_some(Self::Direct(pin))
    }

    pub fn direct_endpoint(authority: &str, pin: Credential) -> Option<String> {
        if authority.is_empty()
            || authority.ends_with(':')
            || !authority.is_ascii()
            || authority.bytes().any(|b| {
                b.is_ascii_control() || matches!(b, b' ' | b'/' | b'\\' | b'@' | b'#' | b'?' | b'%')
            })
        {
            return None;
        }
        let url = Url::parse(&format!(
            "wss://{authority}{DIRECT}{}/live",
            B64.encode(pin)
        ))
        .ok()?;
        (Self::parse(url.as_str()) == Some(Self::Direct(pin)) && url.as_str().len() <= 384)
            .then(|| url.into())
    }

    /// Display only. The short identifier helps compare the scanned code
    /// with the issuing host. TLS always verifies the entire 32-byte pin.
    pub fn direct_label(endpoint: &str) -> Option<String> {
        let Self::Direct(pin) = Self::parse(endpoint)? else {
            return None;
        };
        let (origin, _) = endpoint.strip_prefix("wss://")?.split_once(DIRECT)?;
        Some(format!("{origin}\nServer ID {}", Self::server_id(pin)))
    }

    /// Short comparison string for the operator and the device. Callers
    /// deciding which server to trust must still use the full fingerprint.
    pub fn server_id(pin: Credential) -> String {
        pin[..12]
            .as_chunks::<3>()
            .0
            .iter()
            .map(|b| format!("{:02X}{:02X}{:02X}", b[0], b[1], b[2]))
            .collect::<Vec<_>>()
            .join("-")
    }

    /// The caller must put this secret only in the local protected profile or
    /// in an out-of-band setup code. Only its verifier is stored by the relay.
    pub fn issue(self) -> Zeroizing<String> {
        let mut bytes = Zeroizing::new([0u8; 32]);
        OsRng.fill_bytes(bytes.as_mut());
        let mut secret = Zeroizing::new(String::with_capacity(SIGNING.len() + 43));
        if matches!(self, Self::Direct(_)) {
            secret.push_str(SIGNING);
        }
        B64.encode_string(bytes.as_ref(), &mut secret);
        secret
    }

    pub fn authenticate(self, secret: &str) -> Option<Authentication<'_>> {
        match self {
            Self::Proxy => valid_bearer(secret).then_some(Authentication::Bearer(secret)),
            Self::Direct(pin) => {
                let key = secret.strip_prefix(SIGNING)?;
                let seed = decode(key)?;
                let identity = Identity::from_seed(&seed).ok()?;
                Some(Authentication::Key { identity, pin })
            }
        }
    }

    pub fn credential(self, secret: &str) -> Option<Credential> {
        Some(match self.authenticate(secret)? {
            Authentication::Key { identity, .. } => identity.fingerprint(),
            Authentication::Bearer(token) => credential_digest(token),
        })
    }
}

pub(super) fn decode(key: &str) -> Option<Zeroizing<[u8; 32]>> {
    if key.len() != 43 {
        return None;
    }
    let mut seed = Zeroizing::new([0u8; 32]);
    if B64.decode_slice(key, seed.as_mut()).ok()? != 32 || *seed == [0; 32] {
        return None;
    }
    Some(seed)
}

pub fn valid_bearer(secret: &str) -> bool {
    secret.len() == 43
        && secret
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn address_review_preserves_host_and_port_without_an_internal_route() {
        let a = Transport::direct_endpoint("[::1]:9443", [0x73; 32]).unwrap();
        assert_eq!(
            Transport::direct_label(&a).unwrap(),
            "[::1]:9443\nServer ID 737373-737373-737373-737373"
        );
        let b = Transport::direct_endpoint("Sync.test:443", [0x5C; 32]).unwrap();
        assert_eq!(
            Transport::direct_label(&b).unwrap(),
            "sync.test\nServer ID 5C5C5C-5C5C5C-5C5C5C-5C5C5C"
        );
        assert!(Transport::direct_label("wss://sync.test/v1/live").is_none());
    }

    #[test]
    fn refuses_ambiguous_origins_and_missing_pins() {
        let pin = [1; 32];
        for bad in [
            "",
            "a:",
            "host:0",
            "me@host",
            "site/../evil",
            "a?",
            "host#x",
            "a\\b",
            "[::1]:-1",
            "host\n",
            "host:8443/path",
            "wss://relay.test",
        ] {
            assert!(Transport::direct_endpoint(bad, pin).is_none());
        }
        for good in [
            "[::1]:9393",
            "relay.test:443",
            "127.0.0.1:3800",
            "Sync.Example",
        ] {
            let url = Transport::direct_endpoint(good, pin).unwrap();
            assert_eq!(Transport::parse(&url), Some(Transport::Direct(pin)));
            for altered in [
                url.replace("wss:", "ws:"),
                url.replace(&B64.encode(pin), ""),
                url.replace(&B64.encode(pin), &B64.encode([0; 32])),
                url.replace("/v1/", "/../v1/"),
                format!("{url}?"),
            ] {
                assert!(Transport::parse(&altered).is_none());
            }
        }
    }

    #[test]
    fn transport_secrets_cannot_cross_modes() {
        let mode = Transport::Direct([2; 32]);
        let key = mode.issue();
        let bearer = Transport::Proxy.issue();
        assert!(Transport::Proxy.authenticate(&key).is_none());
        assert!(mode.authenticate(&bearer).is_none());
        assert_ne!(mode.credential(&key).unwrap(), credential_digest(&key));
        assert_eq!(
            Transport::Proxy.credential(&bearer).unwrap(),
            credential_digest(&bearer)
        );
    }
}
