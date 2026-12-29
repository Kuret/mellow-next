use super::*;
use mellow_host::optional::{self, Choices, Helper};

pub(super) const LABEL: &str = "Optional engines";

#[derive(Clone, Copy, Debug)]
pub(super) enum Action {
    Open,
    Set(Helper, bool),
}

#[derive(Clone, Copy, Debug)]
pub(super) enum Review {
    List(Options),
    Change(Options, Helper),
    Saving(Instant),
    Unavailable(Helper),
    Failed,
}

#[derive(Clone, Copy, Debug)]
pub(super) struct Options {
    saved: Choices,
    webkit: bool,
    chromium_ubo: bool,
}

impl Options {
    fn capture(saved: Choices) -> Self {
        Self {
            saved,
            webkit: Helper::WebKit.active(),
            chromium_ubo: Helper::ChromiumUbo.active(),
        }
    }

    fn active(self, helper: Helper) -> bool {
        match helper {
            Helper::WebKit => self.webkit,
            Helper::ChromiumUbo => self.chromium_ubo,
        }
    }

    fn status(self, helper: Helper) -> &'static str {
        let active = self.active(helper);
        let enabled = self.saved.enabled(helper);
        match (active, enabled, helper.overridden()) {
            (false, _, true) => "Unavailable",
            (true, _, true) => "Launch option",
            (true, true, _) => "On",
            (true, false, _) => "Off after restart",
            (false, true, _) if helper.requested_at_start() => "Unavailable",
            (false, true, _) => "On after restart",
            (false, false, _) => "Off",
        }
    }
}

fn label(helper: Helper) -> &'static str {
    match helper {
        Helper::WebKit => "WebKit",
        Helper::ChromiumUbo => "Chromium with uBlock Origin",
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
            Self::Change(options, helper) => {
                let info = match helper {
                    Helper::WebKit => {
                        "Add WebKit to the Rendering engine menu. It uses your system’s WebKitGTK libraries and WebKit content rules."
                    }
                    Helper::ChromiumUbo => {
                        "This experimental Chromium helper keeps its own sign-ins and site data. Preview and protected Spaces still use the standard Chromium helper."
                    }
                };
                let next = if helper.overridden() {
                    "A launch option overrides this setting. Start without that option to use your saved choice."
                } else if options.saved.enabled(helper)
                    && helper.requested_at_start()
                    && !options.active(helper)
                {
                    "This option is saved but unavailable. Choose Turn on to check the helper again."
                } else {
                    "Restart Mellow Next after a change."
                };
                return (label(helper).into(), format!("{info} {next}"));
            }
            Self::Saving(_) => (LABEL, "Saving…"),
            Self::Unavailable(Helper::WebKit) => (
                "WebKit is unavailable",
                "Check that the extracted package includes the webkit folder. Install the WebKitGTK 6.0 runtime, version 2.54.6 or later, then try again.",
            ),
            Self::Unavailable(Helper::ChromiumUbo) => (
                "Chromium with uBlock Origin is unavailable",
                "Extract the Linux x64 package, including the cef-ubo folder, and try again.",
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
                for (helper, icon) in [
                    (Helper::ChromiumUbo, "shield-check"),
                    (Helper::WebKit, "compass"),
                ] {
                    let review = Self::Change(options, helper);
                    entries.push(
                        Entry::new(
                            icon,
                            label(helper),
                            Op::Menu(Panel::OptionalEngines(review)),
                        )
                        .hint(options.status(helper)),
                    );
                }
                entries.push(
                    Entry::new("arrow-left", "Back to Settings", Op::Menu(Panel::Settings)).gap(),
                );
            }
            Self::Change(options, helper) => {
                for (enabled, text) in [(true, "Turn on"), (false, "Turn off")] {
                    let op = Op::ConfigureEngines(Action::Set(helper, enabled));
                    let current = options.saved.enabled(helper) == enabled;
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
            Self::Failed | Self::Unavailable(_) => {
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
        let Action::Set(helper, enabled) = action else {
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
            let available = !enabled || worker.spawn(async move { helper.available() }).await;
            let _ = this.update(cx, |this, cx| {
                // A dismissed check must not change either option. In particular
                // do not apply a late result after locking or changing profiles.
                if this.sidebar.locked || this.importing || !Arc::ptr_eq(&core, &this.core)
                    || !matches!(&this.menu, Some((Panel::OptionalEngines(Review::Saving(id)), _)) if *id == started)
                {
                    return;
                }
                let state = if available {
                    helper.save(enabled)
                        .map(|saved| Review::List(Options::capture(saved)))
                        .unwrap_or(Review::Failed)
                } else {
                    Review::Unavailable(helper)
                };
                this.popup(Panel::OptionalEngines(state), at);
                cx.notify();
            });
        }).detach();
    }
}
