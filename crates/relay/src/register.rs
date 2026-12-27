//! One authenticated request per connection. No account discovery or
//! request codes in URLs. This route is absent on test relays.
use super::{IO, Relay, credential_digest};
use axum::{
    extract::{
        State,
        ws::{Message, WebSocketUpgrade},
    },
    http::{HeaderMap, StatusCode, Uri, header},
    response::Response,
};
use futures_util::StreamExt;
use mellow_wire::link::{MAX_FRAME, Request};
use tokio::time::timeout;

pub(super) async fn upgrade(
    State(relay): State<Relay>,
    uri: Uri,
    headers: HeaderMap,
    ws: WebSocketUpgrade,
) -> Result<Response, StatusCode> {
    if headers.contains_key(header::ORIGIN) || uri.query().is_some() {
        return Err(StatusCode::FORBIDDEN);
    }
    let mut headers = headers.get_all(header::AUTHORIZATION).iter();
    let secret = headers
        .next()
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .filter(|s| {
            s.len() == 43
                && s.bytes()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
        })
        .ok_or(StatusCode::UNAUTHORIZED)?;
    if headers.next().is_some() {
        return Err(StatusCode::UNAUTHORIZED);
    }
    let digest = credential_digest(secret);
    if !relay
        .with_log(move |db| db.recognizes_link(&digest))
        .await
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?
    {
        return Err(StatusCode::UNAUTHORIZED);
    }
    Ok(ws
        .max_message_size(MAX_FRAME)
        .max_frame_size(MAX_FRAME)
        .write_buffer_size(0)
        .on_upgrade(move |mut ws| async move {
            let Ok(Some(Ok(Message::Text(data)))) = timeout(IO, ws.next()).await else {
                return;
            };
            let Ok(input) = serde_json::from_slice::<Request>(data.as_bytes()) else {
                return;
            };
            let Ok(reply) = relay.with_log(move |db| db.register(digest, input)).await else {
                return;
            };
            let Ok(text) = serde_json::to_string(&reply) else {
                return;
            };
            let _ = timeout(IO, ws.send(Message::Text(text.into()))).await;
            let _ = timeout(IO, ws.send(Message::Close(None))).await;
        }))
}
