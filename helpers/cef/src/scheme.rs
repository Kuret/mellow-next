//! The operating system's light or dark preference. An offscreen page reads
//! it from Chromium's native theme. The command line fixes that theme for the
//! life of this process, which also covers frames from other origins.
//! Chromium has no call to change it later. Once the system moves away from
//! the starting value, each page gets the same override that the developer
//! tools use. Frames in other renderers need a session of their own.
use super::*;
use mellow_surface::ColorScheme;
use serde_json::{Value, json};
use std::{collections::BTreeSet, sync::OnceLock, sync::atomic::AtomicI32};

static CURRENT: Mutex<Option<ColorScheme>> = Mutex::new(None);

fn started() -> ColorScheme {
    static STARTED: OnceLock<ColorScheme> = OnceLock::new();
    *STARTED.get_or_init(|| ColorScheme::from_env().unwrap_or_default())
}

fn current() -> ColorScheme {
    CURRENT.lock().unwrap().unwrap_or_else(started)
}

pub(super) fn set(scheme: ColorScheme) {
    *CURRENT.lock().unwrap() = Some(scheme);
}

// Empty for the page itself, or a session for one of its remote frames.
fn call(host: &BrowserHost, session: &str, method: &str, params: Value) {
    static LAST: AtomicI32 = AtomicI32::new(0);
    let mut message = json!({
        "id": LAST.fetch_add(1, Ordering::Relaxed).wrapping_add(1),
        "method": method,
        "params": params,
    });
    if !session.is_empty() {
        message["sessionId"] = session.into();
    }
    host.send_dev_tools_message(Some(message.to_string().as_bytes()));
}

fn recolor(host: &BrowserHost, session: &str) {
    call(
        host,
        session,
        "Emulation.setEmulatedMedia",
        json!({"features": [{"name": "prefers-color-scheme", "value": current().name()}]}),
    );
}

fn watch(host: &BrowserHost, session: &str) {
    recolor(host, session);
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

type Sessions = Arc<Mutex<BTreeSet<String>>>;

wrap_dev_tools_message_observer! {
    struct Frames {
        sessions: Sessions,
    }
    impl DevToolsMessageObserver {
        fn on_dev_tools_message(
            &self,
            browser: Option<&mut Browser>,
            message: Option<&[u8]>,
        ) -> i32 {
            if let Some(Ok(event)) = message.map(serde_json::from_slice::<Value>)
                && let Some(session) = event["params"]["sessionId"].as_str()
            {
                match event["method"].as_str() {
                    Some("Target.attachedToTarget") => {
                        self.sessions.lock().unwrap().insert(session.to_owned());
                        if let Some(host) = browser.and_then(|browser| browser.host()) {
                            watch(&host, session);
                        }
                    }
                    Some("Target.detachedFromTarget") => {
                        self.sessions.lock().unwrap().remove(session);
                    }
                    _ => {}
                }
            }
            1
        }
    }
}

#[derive(Default)]
pub(super) struct Override {
    sessions: Sessions,
    observer: Option<Registration>,
    tools: bool,
    settle: Option<(Instant, Instant)>,
}

impl Override {
    /// Does nothing at all while the system keeps its starting value.
    pub fn follow(&mut self, host: &BrowserHost) {
        if self.observer.is_none() {
            if current() == started() {
                return;
            }
            self.observer =
                host.add_dev_tools_message_observer(Some(&mut Frames::new(self.sessions.clone())));
            watch(host, "");
            return;
        }
        self.repeat(host);
    }

    /// The developer tools clear this setting without a notice, both when
    /// their own client joins the page and when it leaves. Restore it during
    /// that time only. Later on, a choice made in the tools should win.
    pub fn tick(&mut self, host: &BrowserHost, tools: bool) {
        if self.observer.is_none() {
            self.tools = tools;
            return;
        }
        let now = Instant::now();
        if self.tools != tools {
            self.tools = tools;
            self.settle = Some((now, now + Duration::from_secs(6)));
        }
        if let Some((next, end)) = self.settle
            && now >= next
        {
            self.repeat(host);
            self.settle = (now < end).then_some((now + Duration::from_millis(250), end));
        }
    }

    fn repeat(&self, host: &BrowserHost) {
        recolor(host, "");
        let sessions = self.sessions.lock().unwrap().clone();
        for session in &sessions {
            recolor(host, session);
        }
    }
}
