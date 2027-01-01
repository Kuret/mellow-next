//! The operating system's light or dark preference. An offscreen page reads
//! it from Chromium's native theme. The command line fixes that theme for the
//! life of this process, which also covers frames from other origins.
//! Chromium has no call to change it later. Once the system moves away from
//! the starting value, each page gets the same override that the developer
//! tools use. Frames in other renderers need a session of their own.
use super::{
    devtools::{Observing, Sessions, attach_frames, call, track},
    *,
};
use mellow_surface::ColorScheme;
use serde_json::{Value, json};
use std::sync::OnceLock;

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
    attach_frames(host, session);
}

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
            let _observing = Observing::new();
            if let Some(Ok(event)) = message.map(serde_json::from_slice::<Value>)
                && let Some(session) = track(&self.sessions, &event)
                && let Some(host) = browser.and_then(|browser| browser.host())
            {
                watch(&host, &session);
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
    /// A linked pane already follows its frames for another reason.
    pub fn new(sessions: Sessions) -> Self {
        Self {
            sessions,
            ..Self::default()
        }
    }

    /// Does nothing at all while the system keeps its starting value.
    pub fn follow(&mut self, host: &BrowserHost) {
        if self.observer.is_none() {
            if current() == started() {
                return;
            }
            self.observer =
                host.add_dev_tools_message_observer(Some(&mut Frames::new(self.sessions.clone())));
            watch(host, "");
            self.repeat(host);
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
        for session in sessions.keys() {
            recolor(host, session);
        }
    }
}
