//! The direct listener supplies Peer after mutual TLS. A proxy relay accepts
//! only a single bearer header. A missing transport or proof always fails closed.
use crate::Relay;
use axum::{
    extract::FromRequestParts,
    http::{StatusCode, header, request::Parts},
};
use mellow_wire::link::{Credential, Transport, credential_digest, valid_bearer};
use std::sync::Arc;
use tokio::sync::OwnedSemaphorePermit;

#[derive(Clone)]
pub(super) struct Peer {
    pub digest: Credential,
    // Move the listener's permit into the WebSocket task after a successful
    // upgrade. All other paths release it when the HTTP connection ends.
    pub lease: Option<Arc<OwnedSemaphorePermit>>,
}

impl FromRequestParts<Relay> for Peer {
    type Rejection = StatusCode;
    async fn from_request_parts(parts: &mut Parts, relay: &Relay) -> Result<Self, StatusCode> {
        if parts.headers.contains_key(header::ORIGIN) || parts.uri.query().is_some() {
            return Err(StatusCode::FORBIDDEN);
        }
        let peer = parts.extensions.remove::<Peer>();
        let mut headers = parts.headers.get_all(header::AUTHORIZATION).iter();
        match (relay.transport, peer, headers.next(), headers.next()) {
            (Some(Transport::Direct(_)), Some(peer), None, None) => Ok(peer),
            (Some(Transport::Proxy), None, Some(header), None) => {
                let token = header
                    .to_str()
                    .ok()
                    .and_then(|v| v.strip_prefix("Bearer "))
                    .filter(|s| valid_bearer(s))
                    .ok_or(StatusCode::UNAUTHORIZED)?;
                Ok(Peer {
                    digest: credential_digest(token),
                    lease: None,
                })
            }
            _ => Err(StatusCode::UNAUTHORIZED),
        }
    }
}
