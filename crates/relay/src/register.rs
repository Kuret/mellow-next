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
use mellow_wire::{devices, link};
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
    let manage = uri.path() == "/v1/devices";
    let recover = uri.path() == "/v1/recovery";
    let bound = if manage || recover {
        mellow_wire::MAX_FRAME
    } else {
        link::MAX_FRAME
    };
    if !relay
        .with_log(move |db| {
            if recover {
                db.recognizes_recovery(&digest)
            } else if manage {
                Ok(db.authenticate(&digest)?.is_some())
            } else {
                db.recognizes_link(&digest)
            }
        })
        .await
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?
    {
        return Err(StatusCode::UNAUTHORIZED);
    }
    Ok(ws
        .max_message_size(bound)
        .max_frame_size(bound)
        .write_buffer_size(0)
        .on_upgrade(move |mut ws| async move {
            let Ok(Some(Ok(Message::Text(data)))) = timeout(IO, ws.next()).await else {
                return;
            };
            let changes = relay.changes.clone();
            let Ok(text) = relay
                .with_log(move |db| {
                    Ok(if recover {
                        let request = serde_json::from_slice(data.as_bytes())?;
                        serde_json::to_string(&db.recover(digest, request)?)?
                    } else if manage {
                        let request = serde_json::from_slice::<devices::Request>(data.as_bytes())?;
                        let result = db.manage(digest, request)?;
                        if let devices::Reply::Removed(revision) = &result {
                            // Even if the caller loses its reply, all other
                            // streams must stop using the previous version.
                            changes.send_replace(*revision);
                        }
                        serde_json::to_string(&result)?
                    } else {
                        let input = serde_json::from_slice::<link::Request>(data.as_bytes())?;
                        serde_json::to_string(&db.register(digest, input)?)?
                    })
                })
                .await
            else {
                return;
            };
            if text.len() > bound {
                return;
            }
            let _ = timeout(IO, ws.send(Message::Text(text.into()))).await;
            let _ = timeout(IO, ws.send(Message::Close(None))).await;
        }))
}
