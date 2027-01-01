//! Chromium's own inspector, without a window or a port. Every observer on
//! a page sees all messages, so the numbers are shared.
use super::*;
use serde_json::{Value, json};
use std::{collections::BTreeMap, sync::atomic::AtomicI32};

/// A session for each frame in another renderer process, with that frame.
pub(super) type Sessions = Arc<Mutex<BTreeMap<String, String>>>;

// Empty for the page itself, or a session for one of its remote frames.
pub(super) fn call(host: &BrowserHost, session: &str, method: &str, params: Value) -> i32 {
    static LAST: AtomicI32 = AtomicI32::new(0);
    let id = LAST.fetch_add(1, Ordering::Relaxed).wrapping_add(1);
    let mut message = json!({"id": id, "method": method, "params": params});
    if !session.is_empty() {
        message["sessionId"] = session.into();
    }
    host.send_dev_tools_message(Some(message.to_string().as_bytes()));
    id
}

pub(super) fn attach_frames(host: &BrowserHost, session: &str) {
    call(
        host,
        session,
        "Target.setAutoAttach",
        json!({
            "autoAttach": true, "waitForDebuggerOnStart": false, "flatten": true,
            "filter": [{"type": "iframe"}]
        }),
    );
}

/// Keep the list up to date. Returns a session that just started.
pub(super) fn track(sessions: &Sessions, event: &Value) -> Option<String> {
    let session = event["params"]["sessionId"].as_str()?;
    match event["method"].as_str()? {
        "Target.attachedToTarget" => {
            let frame = event["params"]["targetInfo"]["targetId"].as_str()?;
            sessions
                .lock()
                .unwrap()
                .insert(session.to_owned(), frame.to_owned());
            Some(session.to_owned())
        }
        "Target.detachedFromTarget" => {
            sessions.lock().unwrap().remove(session);
            None
        }
        _ => None,
    }
}
