use super::*;
use mellow_host::optional::{self, Choices};

pub(super) const LABEL: &str = "Optional engines";

#[derive(Clone, Copy, Debug)]
pub(super) enum Action {
    Open,
    SetWebKit(bool),
}

#[derive(Clone, Copy, Debug)]
pub(super) enum Review {
    List(Options),
    WebKit(Options),
    Saving(Instant),
    Unavailable,
    Failed,
}

#[derive(Clone, Copy, Debug)]
pub(super) struct Options {
    saved: Choices,
    active: bool,
}

impl Options {
    fn capture(saved: Choices) -> Self {
        Self {
            saved,
            active: mellow_host::webkit_helper().is_some(),
        }
    }

    fn status(self) -> &'static str {
        match (
            self.active,
            self.saved.webkit,
            optional::webkit_overridden(),
        ) {
            (false, _, true) => "Unavailable",
            (true, _, true) => "Launch option",
            (true, true, _) => "On",
            (true, false, _) => "Off after restart",
            (false, true, _) if optional::webkit_requested_at_start() => "Unavailable",
            (false, true, _) => "On after restart",
            (false, false, _) => "Off",
        }
    }
}

fn open() -> Op {
    Op::ConfigureEngines(Action::Open)
}

impl Review {
    pub(super) fn header(self) -> (String, String) {
        let (title, detail) = match self {
            Self::List(_) => (
                LABEL,
                "These choices apply to local and synced tabs on this device. Restart Mellow Next after a change.",
            ),
            Self::WebKit(options) => {
                let next = if optional::webkit_overridden() {
                    "A launch option overrides this setting. Start without that option to use your saved choice."
                } else if options.saved.webkit
                    && optional::webkit_requested_at_start()
                    && !options.active
                {
                    "This option is saved but unavailable. Choose Turn on to check the helper again."
                } else {
                    "Restart Mellow Next after a change."
                };
                return (
                    "WebKit".into(),
                    format!(
                        "Add WebKit to the Rendering engine menu. It uses your system’s WebKitGTK libraries and WebKit content rules. {next}"
                    ),
                );
            }
            Self::Saving(_) => (LABEL, "Saving…"),
            Self::Unavailable => (
                "WebKit is unavailable",
                "Check that the extracted package includes the webkit folder. Install the WebKitGTK 6.0 runtime, version 2.54.6 or later, then try again.",
            ),
            Self::Failed => (
                "Couldn’t update optional engines",
                "Check the permissions on the browser data folder and try again.",
            ),
        };
        (title.into(), detail.into())
    }

    pub(super) fn items(self) -> Vec<Entry> {
        let mut entries = vec![];
        match self {
            Self::List(options) => {
                let review = Panel::OptionalEngines(Self::WebKit(options));
                entries
                    .push(Entry::new("compass", "WebKit", Op::Menu(review)).hint(options.status()));
                entries.push(
                    Entry::new("arrow-left", "Back to Settings", Op::Menu(Panel::Settings)).gap(),
                );
            }
            Self::WebKit(options) => {
                for (enabled, text) in [(true, "Turn on"), (false, "Turn off")] {
                    let op = Op::ConfigureEngines(Action::SetWebKit(enabled));
                    let current = options.saved.webkit == enabled;
                    let glyph = if current { "circle-dot" } else { "circle" };
                    entries.push(Entry::new(glyph, text, op).hint(if current {
                        "Saved"
                    } else {
                        ""
                    }));
                }
                entries.push(Entry::new("arrow-left", LABEL, open()).gap());
            }
            Self::Saving(_) => entries.push(Entry::new("corner-left-up", "Cancel", Op::Disabled)),
            Self::Failed | Self::Unavailable => {
                entries.push(Entry::new("arrow-left", LABEL, open()))
            }
        }
        entries
    }
}

impl Browser {
    pub(super) fn configure_engines(&mut self, action: Action, at: Pos, cx: &mut Cx) {
        if self.core.is_isolated() || self.sidebar.locked || self.importing {
            return;
        }
        let Action::SetWebKit(enabled) = action else {
            let state = optional::saved()
                .map(|saved| Review::List(Options::capture(saved)))
                .unwrap_or(Review::Failed);
            self.popup(Panel::OptionalEngines(state), at);
            return;
        };
        let started = Instant::now();
        self.popup(Panel::OptionalEngines(Review::Saving(started)), at);
        let core = self.core.clone();
        let worker = cx.background_executor().clone();
        cx.spawn(async move |this, cx| {
            let available = !enabled || worker.spawn(async { optional::webkit_available() }).await;
            let _ = this.update(cx, |this, cx| {
                // A dismissed check must not change the option. In particular
                // do not apply a late result after locking or changing profiles.
                if this.sidebar.locked || this.importing || !Arc::ptr_eq(&core, &this.core)
                    || !matches!(&this.menu, Some((Panel::OptionalEngines(Review::Saving(id)), _)) if *id == started)
                {
                    return;
                }
                let state = if available {
                    optional::save_webkit(enabled)
                        .map(|saved| Review::List(Options::capture(saved)))
                        .unwrap_or(Review::Failed)
                } else {
                    Review::Unavailable
                };
                this.popup(Panel::OptionalEngines(state), at);
                cx.notify();
            });
        }).detach();
    }
}
