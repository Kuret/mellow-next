//! Planned TLS key changes use a separate code from the trusted relay
//! console. It contains only public identifiers and a destination. It is
//! never an invitation, a credential or proof of the operator's approval.
use super::{Credential, Id, LinkCode, MAX_CODE, Stream, Transport};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD as B64};

const PREFIX: &str = "mellow-server-v1:";

#[derive(Clone, PartialEq, Eq)]
pub struct ServerChange {
    stream: Stream,
    previous: Credential,
    endpoint: String,
}

impl ServerChange {
    pub fn new(stream: Stream, previous: Credential, endpoint: &str) -> Option<Self> {
        let Transport::Direct(pin) = Transport::parse(endpoint)? else {
            return None;
        };
        if !LinkCode::supports(endpoint)
            || previous == [0; 32]
            || previous == pin
            || [stream.server, stream.scope, stream.epoch]
                .iter()
                .any(Id::is_nil)
        {
            return None;
        }
        Some(Self {
            stream,
            previous,
            endpoint: endpoint.to_owned(),
        })
    }

    pub fn encode(&self) -> String {
        let mut bytes = Vec::with_capacity(80 + self.endpoint.len());
        for id in [self.stream.server, self.stream.scope, self.stream.epoch] {
            bytes.extend_from_slice(id.as_bytes());
        }
        bytes.extend_from_slice(&self.previous);
        bytes.extend_from_slice(self.endpoint.as_bytes());
        format!("{PREFIX}{}", B64.encode(bytes))
    }

    pub fn parse(raw: &str) -> Option<Self> {
        if raw.len() > MAX_CODE || !raw.is_ascii() {
            return None;
        }
        let bytes = B64.decode(raw.trim().strip_prefix(PREFIX)?).ok()?;
        let (header, destination) = bytes.split_at_checked(80)?;
        Self::new(
            Stream {
                server: Id::from_slice(&header[..16]).ok()?,
                scope: Id::from_slice(&header[16..32]).ok()?,
                epoch: Id::from_slice(&header[32..48]).ok()?,
            },
            header[48..].try_into().ok()?,
            std::str::from_utf8(destination).ok()?,
        )
    }

    pub fn previous_id(&self) -> String {
        Transport::server_id(self.previous)
    }

    /// The caller still needs explicit confirmation of the new server ID.
    pub fn destination(&self, stream: Stream, current: &str) -> Option<&str> {
        (self.stream == stream && Transport::parse(current)? == Transport::Direct(self.previous))
            .then_some(&self.endpoint)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn stream() -> Stream {
        Stream {
            server: Id::new_v4(),
            scope: Id::new_v4(),
            epoch: Id::new_v4(),
        }
    }

    #[test]
    fn change_codes_cannot_enroll_a_device_or_target_another_account() {
        let owner = stream();
        let other = stream();
        let current = Transport::direct_endpoint("old.test:8443", [1; 32]).unwrap();
        let next = Transport::direct_endpoint("[::1]:9443", [2; 32]).unwrap();
        let code = ServerChange::new(owner, [1; 32], &next).unwrap().encode();
        assert!(code.len() < MAX_CODE);
        assert!(LinkCode::parse(&code).is_none());
        assert!(LinkCode::parse_recovery(&code).is_none());
        let change = ServerChange::parse(&format!(" {code}\n")).unwrap();
        assert_eq!(change.encode(), code);
        assert_eq!(change.previous_id(), Transport::server_id([1; 32]));
        assert_eq!(change.destination(owner, &current), Some(next.as_str()));
        for wrong in [
            Stream {
                server: other.server,
                ..owner
            },
            Stream {
                scope: other.scope,
                ..owner
            },
            Stream {
                epoch: other.epoch,
                ..owner
            },
        ] {
            assert!(change.destination(wrong, &current).is_none());
        }
        for wrong in [&next, "wss://old.test:8443/v1/live", "http://127.0.0.1/"] {
            assert!(change.destination(owner, wrong).is_none());
        }
        for i in 0..code.len() {
            assert!(ServerChange::parse(&code[..i]).is_none());
        }
        for bad in [
            format!("{code}="),
            format!("{code}𝒂"),
            "x".repeat(MAX_CODE + 1),
            code.replace(PREFIX, "mellow-link-v1:"),
            code.replace(PREFIX, "mellow-server-v2:"),
        ] {
            assert!(ServerChange::parse(&bad).is_none());
        }
    }

    #[test]
    fn no_route_to_a_proxy_or_reuse_of_the_same_key() {
        let owner = stream();
        let target = Transport::direct_endpoint("new.test", [3; 32]).unwrap();
        for wrong in [
            "wss://new.test/v1/live",
            "ws://[::1]/v1/live",
            "https://new.test/",
            &target,
        ] {
            assert!(ServerChange::new(owner, [3; 32], wrong).is_none());
        }
        assert!(ServerChange::new(owner, [0; 32], &target).is_none());
        assert!(
            ServerChange::new(
                Stream {
                    scope: Id::nil(),
                    ..owner
                },
                [2; 32],
                &target
            )
            .is_none()
        );
    }
}
