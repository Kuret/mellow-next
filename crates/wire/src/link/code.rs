//! Local transfer only. A link code must never be serialized into a relay
//! request, logged, or dispatched as a URL.
use super::{Credential, Ticket, Transport, transport};
use crate::{Id, Stream};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD as B64};
use zeroize::Zeroizing;

const SETUP: &str = "mellow-setup-v1:";
const RECOVERY: &str = "mellow-recovery-v1:";
const INVITE: &str = "mellow-link-v1:";
pub const MAX_CODE: usize = 768;

pub struct LinkCode {
    pub endpoint: String,
    pub stream: Stream,
    mode: Transport,
    permit: Zeroizing<String>,
    verifier: Credential,
    transfer: Option<Zeroizing<String>>,
}

impl LinkCode {
    pub fn supports(endpoint: &str) -> bool {
        endpoint.len() <= 384 && Transport::parse(endpoint).is_some()
    }

    pub fn new(
        endpoint: &str,
        stream: Stream,
        permit: &str,
        transfer: Option<&str>,
    ) -> Option<Self> {
        let raw = permit.strip_prefix(transport::SIGNING).unwrap_or(permit);
        if endpoint.len() > 384
            || transport::decode(raw).is_none()
            || transfer.is_some_and(|s| s == raw || transport::decode(s).is_none())
            || [stream.server, stream.scope, stream.epoch]
                .iter()
                .any(Id::is_nil)
        {
            return None;
        }
        let mode = Transport::parse(endpoint)?;
        Some(Self {
            mode,
            verifier: mode.credential(permit)?,
            endpoint: endpoint.into(),
            stream,
            permit: Zeroizing::new(permit.into()),
            transfer: transfer.map(|s| Zeroizing::new(s.to_owned())),
        })
    }

    pub fn transport(&self) -> Transport {
        self.mode
    }

    pub fn ticket(&self) -> Ticket {
        Ticket {
            stream: self.stream,
            permit: self.verifier,
        }
    }

    pub fn permit(&self) -> &str {
        &self.permit
    }
    pub fn transfer_key(&self) -> Option<&str> {
        self.transfer.as_ref().map(|k| k.as_str())
    }

    pub fn encode(&self) -> Zeroizing<String> {
        let prefix = if self.transfer.is_some() {
            INVITE
        } else {
            SETUP
        };
        self.format(prefix)
    }

    pub fn encode_recovery(&self) -> Option<Zeroizing<String>> {
        self.transfer.as_ref()?;
        Some(self.format(RECOVERY))
    }

    fn format(&self, prefix: &str) -> Zeroizing<String> {
        let mut text = Zeroizing::new(String::with_capacity(MAX_CODE));
        text.push_str(prefix);
        B64.encode_string(self.endpoint.as_bytes(), &mut text);
        text.push('.');
        let s = self.stream;
        for id in [s.server, s.scope, s.epoch] {
            B64.encode_string(id.as_bytes(), &mut text);
        }
        text.push('.');
        text.push_str(self.permit());
        if let Some(key) = self.transfer_key() {
            text.push('.');
            text.push_str(key);
        }
        text
    }

    pub fn parse(raw: &str) -> Option<Self> {
        if raw.len() > MAX_CODE || !raw.is_ascii() {
            return None;
        }
        let raw = raw.trim();
        let data = raw
            .strip_prefix(SETUP)
            .or_else(|| raw.strip_prefix(INVITE))?;
        Self::parts(data, raw.starts_with(INVITE))
    }

    pub fn parse_recovery(raw: &str) -> Option<Self> {
        if raw.len() > MAX_CODE || !raw.is_ascii() {
            return None;
        }
        Self::parts(raw.trim().strip_prefix(RECOVERY)?, true)
    }

    fn parts(data: &str, has_key: bool) -> Option<Self> {
        let mut parts = data.split('.');
        let endpoint = String::from_utf8(B64.decode(parts.next()?).ok()?).ok()?;
        let ids = parts.next()?;
        if ids.len() != 66 {
            return None;
        }
        let id = |text: &str| Id::from_slice(&B64.decode(text).ok()?).ok();
        let stream = Stream {
            server: id(&ids[..22])?,
            scope: id(&ids[22..44])?,
            epoch: id(&ids[44..])?,
        };
        let permit = parts.next()?;
        let transfer = if has_key { Some(parts.next()?) } else { None };
        if parts.next().is_some() {
            return None;
        }
        Self::new(&endpoint, stream, permit, transfer)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn direct_codes_keep_seeds_local() {
        let endpoint = Transport::direct_endpoint("localhost:8443", [5; 32]).unwrap();
        let mode = Transport::parse(&endpoint).unwrap();
        let permit = mode.issue();
        let transfer = B64.encode([8; 32]);
        let key = mode.credential(&permit).unwrap();
        for other in [Some(transfer.as_str()), None] {
            let code = LinkCode::new(&endpoint, stream(), &permit, other).unwrap();
            let saved = code.encode();
            assert!(saved.len() < MAX_CODE);
            assert_eq!(LinkCode::parse(&saved).unwrap().ticket().permit, key);
            if other.is_some() {
                let recovery = code.encode_recovery().unwrap();
                assert_eq!(
                    LinkCode::parse_recovery(&recovery).unwrap().ticket().permit,
                    key
                );
            }
            assert!(
                LinkCode::parse(&saved.replace(
                    &B64.encode(&endpoint),
                    &B64.encode("wss://localhost/v1/live")
                ))
                .is_none()
            );
        }
        let seed = permit.strip_prefix(transport::SIGNING).unwrap();
        assert!(LinkCode::new(&endpoint, stream(), seed, None).is_none());
        assert!(LinkCode::new(&endpoint, stream(), &permit, Some(seed)).is_none());
    }

    #[test]
    fn setup_link_and_recovery_codes_are_distinct() {
        let permit = B64.encode([7; 32]);
        let key = B64.encode([9; 32]);
        let url = "wss://host.example/v1/live";
        let setup = LinkCode::new(url, stream(), &permit, None).unwrap();
        assert!(setup.encode_recovery().is_none());
        let link = LinkCode::new(url, stream(), &permit, Some(&key)).unwrap();
        let recovery = link.encode_recovery().unwrap();
        assert!(LinkCode::parse(&recovery).is_none());
        assert!(LinkCode::parse_recovery(&link.encode()).is_none());
        assert!(LinkCode::parse_recovery(&setup.encode()).is_none());
        let reopened = LinkCode::parse_recovery(&recovery).unwrap();
        assert!(
            link.ticket() == reopened.ticket() && reopened.transfer_key() == Some(key.as_str())
        );
        assert!(LinkCode::parse_recovery(&format!("{}.extra", recovery.as_str())).is_none());
    }

    fn stream() -> Stream {
        Stream {
            server: Id::new_v4(),
            scope: Id::new_v4(),
            epoch: Id::new_v4(),
        }
    }
    #[test]
    fn codes_preserve_separate_capabilities_and_canonical_addresses() {
        let stream = stream();
        let permit = B64.encode([2; 32]);
        let key = B64.encode([3; 32]);
        for address in ["wss://my.example/v1/live", "ws://[::1]:9770/v1/live"] {
            for transfer in [Some(key.as_str()), None] {
                let code = LinkCode::new(address, stream, &permit, transfer).unwrap();
                let text = code.encode();
                let parsed = LinkCode::parse(&format!(" {}\n", text.as_str())).unwrap();
                assert_eq!(parsed.endpoint, address);
                assert_eq!(parsed.stream, stream);
                assert_eq!(parsed.permit(), permit);
                assert_eq!(parsed.transfer_key(), transfer);
                assert!(parsed.ticket() == code.ticket());
                assert!(LinkCode::parse(&format!("{}.{}", text.as_str(), key)).is_none());
                assert!(LinkCode::parse(&text[..text.len() - 1]).is_none());
                assert!(
                    LinkCode::parse(&text.replace(
                        if transfer.is_some() { INVITE } else { SETUP },
                        if transfer.is_some() { SETUP } else { INVITE }
                    ))
                    .is_none()
                );
            }
        }
        for address in [
            "ws://test.example/v1/live",
            "wss://u:p@site.test/v1/live",
            "wss://site.test/v1/live#",
            "wss://site.test/../v1/live",
            "wss://s\nite.test/v1/live",
            "wss://site.test/v1/live?",
        ] {
            assert!(LinkCode::new(address, stream, &permit, None).is_none());
        }
        let site = "wss://example.test/v1/live";
        assert!(LinkCode::new(site, stream, &permit, Some(&permit)).is_none());
        assert!(LinkCode::new(site, stream, &B64.encode([0; 32]), None).is_none());
        assert!(
            LinkCode::new(
                site,
                Stream {
                    server: Id::nil(),
                    ..stream
                },
                &permit,
                None
            )
            .is_none()
        );
        assert!(LinkCode::parse(&"ł".repeat(220)).is_none());
    }
}
