//! A local extension document gets its own Alloy browser, never a web tab.
//! The parent keeps its DOM and history. Only one of the two surfaces may
//! paint into the pane at a time.
use super::*;
use mellow_surface::BlockerPanel;

#[derive(Default)]
pub(in crate::worker) struct Layer {
    pub hidden: AtomicBool,
    entry: Option<String>,
    pub(super) requested: Mutex<Option<BlockerPanel>>,
}

impl Layer {
    pub(super) fn is_entry(&self, raw: &str) -> bool {
        self.entry.as_deref() == Some(raw)
    }
    pub fn internal(&self, raw: &str, origin: &str) -> bool {
        API.get()
            .is_some_and(|api| api.own_origin(origin) && api.resource(raw).is_some())
    }

    // CEF can route the extension's background XHRs to a request
    // context in the same process, including this dashboard. Keep
    // the panel itself limited to its bundled content.
    pub fn background_list(&self, origin: &str, raw: &str) -> bool {
        self.entry.is_some() && API.get().is_some_and(|api| api.own_origin(origin)) && web_url(raw)
    }

    pub fn allows(&self, raw: &str, main: bool) -> Option<bool> {
        let api = API.get()?;
        if let Some(entry) = &self.entry {
            return Some(if main {
                // Dashboard sections and logger filters change the hash.
                raw.split('#').next() == entry.split('#').next()
            } else {
                api.resource(raw).is_some()
                    || raw == "about:blank"
                    || raw.starts_with("data:image/")
            });
        }
        if !main && let Some(resource) = api.resource(raw) {
            // Chromium checks web_accessible_resources and uBO validates
            // the request token. Nothing else can open in a regular page.
            return Some(resource.starts_with("web_accessible_resources/"));
        }
        None
    }
}

pub(super) struct Panel {
    pub kind: BlockerPanel,
    pub state: Arc<State>,
    browser: Browser,
    host: BrowserHost,
    seat: input::Seat,
}

impl Panel {
    fn open(owner: &BrowserHost, page: &State, tab: i32, kind: BlockerPanel) -> Option<Self> {
        let path = match kind {
            BlockerPanel::Controls => format!("popup-fenix.html?tabId={tab}&intab=1"),
            BlockerPanel::Dashboard => "dashboard.html".into(),
            BlockerPanel::Logger => format!("logger-ui.html#_+{tab}"),
            BlockerPanel::Closed => return None,
        };
        let entry = API.get()?.url(&path);
        let mut state = State::new(
            *page.size.lock().unwrap(),
            page.output.clone(),
            page.origin.clone(),
            false,
            false,
        );
        state.layer.entry = Some(entry.clone());
        let state = Arc::new(state);
        let mut context = request_context_cef_create_context_shared(
            Some(&mut owner.request_context()?),
            Some(&mut ContextRequests::new(state.clone())),
        )?;
        let info = WindowInfo {
            windowless_rendering_enabled: 1,
            runtime_style: RuntimeStyle::ALLOY,
            ..Default::default()
        };
        let browser = browser_host_create_browser_sync(
            Some(&info),
            Some(&mut Page::new(state.clone())),
            Some(&CefString::from(entry.as_str())),
            Some(&BrowserSettings::default()),
            None,
            Some(&mut context),
        )?;
        let host = browser.host()?;
        host.set_audio_muted(1);
        host.set_focus(1);
        Some(Self {
            kind,
            state,
            host,
            browser,
            seat: input::Seat::default(),
        })
    }

    fn gone(&self) -> bool {
        self.state.closed.load(Ordering::Acquire) || self.state.failed.load(Ordering::Acquire)
    }

    fn close(self) {
        self.state.layer.hidden.store(true, Ordering::Release);
        if !self.state.closed.load(Ordering::Acquire) {
            self.host.close_browser(1);
        }
    }
}

impl Guard {
    pub fn close(&mut self) {
        if let Some(panel) = self.overlay.take() {
            panel.close();
        }
    }

    pub fn poll(&mut self, owner: &BrowserHost, page: &State, hidden: bool) {
        let requested = self
            .overlay
            .as_ref()
            .and_then(|p| p.state.layer.requested.lock().unwrap().take());
        if let Some(kind) = requested {
            self.show(owner, page, kind, hidden);
        } else if self.overlay.as_ref().is_some_and(Panel::gone) {
            self.show(owner, page, BlockerPanel::Closed, hidden);
        }
    }

    fn show(&mut self, owner: &BrowserHost, page: &State, kind: BlockerPanel, hidden: bool) {
        self.close();
        self.overlay = Panel::open(owner, page, self.tab.tab_id, kind);
        let covered = self.overlay.is_some();
        page.layer.hidden.store(covered, Ordering::Release);
        owner.set_focus(i32::from(!covered && !hidden));
        owner.was_hidden(i32::from(covered || hidden));
        if let Some(panel) = &self.overlay {
            panel.host.was_hidden(i32::from(hidden));
            panel.host.invalidate(PaintElementType::VIEW);
        } else if !hidden {
            owner.invalidate(PaintElementType::VIEW);
        }
        self.report(page);
    }

    pub fn route(
        &mut self,
        command: &Control,
        owner: &BrowserHost,
        page: &State,
        hidden: bool,
    ) -> bool {
        match command {
            Control::Web(WebAction::Blocker(kind)) => {
                self.show(owner, page, *kind, hidden);
                return true;
            }
            // Only the extension's own UI can change per-site protection.
            Control::Web(WebAction::Shield(_)) => return true,
            _ => {}
        }
        let Some(panel) = &mut self.overlay else {
            return false;
        };
        match command {
            Control::Input(Input::Resize(size)) => {
                panel.state.resize(&panel.host, *size);
                return false;
            }
            Control::Input(input) => panel.seat.apply(*input, &panel.host),
            Control::Web(WebAction::Load(_) | WebAction::Back | WebAction::Forward) => {
                self.show(owner, page, BlockerPanel::Closed, hidden);
                return false;
            }
            Control::Web(
                WebAction::Mute(_) | WebAction::ExitFullscreen | WebAction::Reload { .. },
            ) => return false,
            Control::Web(action) => panel.seat.web(action.clone(), &panel.browser, &panel.host),
            Control::Inspector(..) => {}
            Control::Freeze(frozen) => {
                panel.host.was_hidden(i32::from(*frozen));
                if !frozen {
                    panel.host.invalidate(PaintElementType::VIEW);
                }
                return false;
            }
            _ => return false,
        }
        true
    }
}
