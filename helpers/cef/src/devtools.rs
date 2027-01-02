//! Chromium's own inspector, without a window or a port. Every observer on
//! a page sees all messages, so the numbers are shared.
//!
//! Chromium answers some messages before the call returns. With more than one
//! observer on a page it aborts if that happens while it still tells them
//! about another message. So nothing is ever sent from inside an observer.
use super::*;
use serde_json::{Value, json};
use std::{
    cell::{Cell, RefCell},
    collections::{BTreeMap, VecDeque},
    sync::atomic::AtomicI32,
};

thread_local! {
    static OBSERVING: Cell<u32> = const { Cell::new(0) };
    static LATER: RefCell<VecDeque<(BrowserHost, String)>> = const { RefCell::new(VecDeque::new()) };
}

/// Hold this for as long as an observer runs.
pub(super) struct Observing(());

impl Observing {
    pub fn new() -> Self {
        OBSERVING.set(OBSERVING.get() + 1);
        Self(())
    }
}

impl Drop for Observing {
    fn drop(&mut self) {
        OBSERVING.set(OBSERVING.get() - 1);
    }
}

wrap_task! {
    struct Send {}
    impl Task {
        fn execute(&self) {
            // A nested message loop can get here while an observer runs.
            while OBSERVING.get() == 0
                && let Some((host, message)) = LATER.with_borrow_mut(VecDeque::pop_front)
            {
                host.send_dev_tools_message(Some(message.as_bytes()));
            }
            if LATER.with_borrow(|later| !later.is_empty()) {
                post_task(ThreadId::UI, Some(&mut Send::new()));
            }
        }
    }
}

/// A session for each frame in another renderer process, with that frame.
pub(super) type Sessions = Arc<Mutex<BTreeMap<String, String>>>;

pub(super) fn next_id() -> i32 {
    static LAST: AtomicI32 = AtomicI32::new(0);
    LAST.fetch_add(1, Ordering::Relaxed).wrapping_add(1)
}

// Empty for the page itself, or a session for one of its remote frames.
pub(super) fn call(host: &BrowserHost, session: &str, method: &str, params: Value) -> i32 {
    let id = next_id();
    let mut message = json!({"id": id, "method": method, "params": params});
    if !session.is_empty() {
        message["sessionId"] = session.into();
    }
    send(host, message.to_string());
    id
}

/// A whole message, in the order of the calls.
pub(super) fn send(host: &BrowserHost, message: String) {
    let waiting = LATER.with_borrow(|later| !later.is_empty());
    if OBSERVING.get() == 0 && !waiting {
        host.send_dev_tools_message(Some(message.as_bytes()));
    } else {
        // In the same order as the numbers.
        LATER.with_borrow_mut(|later| later.push_back((host.clone(), message)));
        if !waiting {
            post_task(ThreadId::UI, Some(&mut Send::new()));
        }
    }
}

pub(super) fn attach_frames(host: &BrowserHost, session: &str) {
    call(
        host,
        session,
        "Target.setAutoAttach",
        json!({
            "autoAttach": true, "waitForDebuggerOnStart": true, "flatten": true,
            "filter": [{"type": "iframe"}, {"type":"worker"}, {"exclude":true}]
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
