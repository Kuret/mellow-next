use super::{Error, Result};
use crate::transport::{IO, authenticated};
use futures_util::{SinkExt, StreamExt};
use mellow_wire::link::{Action, LinkCode, MAX_FRAME, Reply, Request, VERSION};
use tokio::time::timeout;
use tokio_tungstenite::tungstenite::Message;

pub(super) async fn send(code: &LinkCode, token: &str, action: Action) -> Result<Reply> {
    send_at(&code.endpoint, code, token, action).await
}

pub(super) async fn send_at(
    endpoint: &str,
    code: &LinkCode,
    token: &str,
    action: Action,
) -> Result<Reply> {
    let request = Request {
        version: VERSION,
        ticket: code.ticket(),
        action,
    };
    match exchange(endpoint, "/v1/link", token, &request, MAX_FRAME).await? {
        Reply::Denied => Err(Error::Closed),
        Reply::Busy => Err(Error::Busy),
        reply => Ok(reply),
    }
}

pub(crate) async fn exchange<T: serde::de::DeserializeOwned>(
    endpoint: &str,
    path: &'static str,
    token: &str,
    input: &impl serde::Serialize,
    limit: usize,
) -> Result<T> {
    let frame = serde_json::to_string(input).map_err(|_| Error::Invalid)?;
    if frame.len() > limit {
        return Err(Error::Invalid);
    }
    // No HTTP redirects. Do not propagate socket errors that could contain
    // request headers or server-supplied strings to a log or an interface.
    let mut socket = authenticated(endpoint, path, token)
        .await
        .map_err(|_| Error::Offline)?
        .ok_or(Error::Closed)?;
    let exchange = async {
        socket
            .send(Message::Text(frame.into()))
            .await
            .map_err(|_| Error::Offline)?;
        let Some(Ok(Message::Text(text))) = socket.next().await else {
            return Err(Error::Offline);
        };
        if text.len() > limit {
            return Err(Error::Invalid);
        }
        serde_json::from_slice(text.as_bytes()).map_err(|_| Error::Invalid)
    };
    timeout(IO, exchange).await.map_err(|_| Error::Offline)?
}
