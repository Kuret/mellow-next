//! One CEF browser surface. Its state, input seat and developer tools
//! belong to this view even when other views share the network context.
use super::*;
use mellow_surface::Step;

pub(super) struct View {
    pub state: Arc<State>,
    pub space: Option<std::num::NonZeroU32>,
    initial_url: String,
    browser: Browser,
    host: BrowserHost,
    seat: input::Seat,
    tools: inspector::Dock,
    scheme: scheme::Override,
    inspectable: bool,
    /// May answer questions about its controls.
    linked: Option<compare::Questions>,
    _answers: Option<Registration>,
    documents: documents::Watch,
    navigation: Option<(Instant, String, Control)>,
    closing: bool,
    muted: bool,
    hidden: bool,
}

impl View {
    pub fn new(
        size: Viewport,
        page: String,
        output: Arc<output::Output>,
        web: bool,
        filtering: bool,
        profile: Option<&mut RequestContext>,
        linked: bool,
        policy: Option<rules::Snapshot>,
    ) -> Result<Self> {
        let state = Arc::new(State::new(
            size,
            output,
            Url::parse(&page)?.origin(),
            web,
            filtering,
        ));
        if let Some(policy) = policy {
            state.install(policy);
        }
        if web {
            state.emit(WebEvent::Version(chromium_version()));
        }
        let mut client = Page::new(state.clone());
        let info = WindowInfo {
            windowless_rendering_enabled: 1,
            #[cfg(target_os = "linux")]
            shared_texture_enabled: i32::from(
                profile.is_some()
                    && matches!(env::var("MELLOW_DMABUF").as_deref(), Ok("1" | "2"))
                    && graphics::available(),
            ),
            #[cfg(target_os = "windows")]
            shared_texture_enabled: i32::from(
                profile.is_some()
                    && env::var("MELLOW_D3D11").as_deref() == Ok("1")
                    && state.output.graphics.available(),
            ),
            runtime_style: RuntimeStyle::ALLOY,
            ..Default::default()
        };
        let settings = BrowserSettings {
            windowless_frame_rate: 60,
            // Without this, the shell's own canvas shows through any page
            // that sets no background. Chromium still replaces white with
            // its dark canvas for a page that supports a dark color scheme.
            background_color: 0xffff_ffff,
            ..Default::default()
        };
        let mut handler = ContextRequests::new(state.clone());
        // A context wrapper per view keeps its filtering and DevTools
        // callbacks local. Only Chromium itself can read the shared storage.
        let mut context = if let Some(root) = profile {
            let context = request_context_cef_create_context_shared(Some(root), Some(&mut handler))
                .context("CEF did not create a shared request context.")?;
            ensure!(
                context.is_sharing_with(Some(root)) != 0,
                "CEF could not join this profile."
            );
            context
        } else {
            request_context_create_context(
                Some(&RequestContextSettings::default()),
                Some(&mut handler),
            )
            .context("CEF did not create an isolated request context.")?
        };
        let browser = browser_host_create_browser_sync(
            Some(&info),
            Some(&mut client),
            Some(&CefString::from(page.as_str())),
            Some(&settings),
            None,
            Some(&mut context),
        )
        .context("CEF did not create an offscreen browser.")?;
        let host = browser
            .host()
            .context("CEF did not create a browser host.")?;
        host.set_focus(1);
        let documents = documents::Watch::new(&browser, &host, state.clone(), &page)?;
        let (linked, _answers) = match linked && web {
            true => {
                let (questions, answers) = compare::Questions::watch(state.clone(), &host);
                (Some(questions), answers)
            }
            false => (None, None),
        };
        let mut scheme = match &linked {
            Some(questions) => scheme::Override::new(questions.sessions.clone()),
            None => scheme::Override::default(),
        };
        scheme.follow(&host);

        // A linked pane can sit next to tabs with developer tools. Its own
        // stay off, so nothing else can take the input meant for its page.
        let inspectable =
            web && linked.is_none() && env::var("MELLOW_INSPECTABLE").as_deref() == Ok("1");
        Ok(Self {
            space: None,
            initial_url: page,
            state,
            browser,
            host,
            seat: input::Seat::new(linked.is_some()),
            tools: inspector::Dock::default(),
            scheme,
            inspectable,
            linked,
            _answers,
            documents,
            navigation: None,
            closing: false,
            muted: false,
            hidden: false,
        })
    }

    pub fn policy_failure_url(&self) -> String {
        self.browser
            .main_frame()
            .map(|frame| CefString::from(&frame.url()).to_string())
            .filter(|url| web_url(url))
            .unwrap_or_else(|| self.initial_url.clone())
    }

    pub fn recolor(&mut self) {
        if !self.closing && !self.closed() {
            self.scheme.follow(&self.host);
        }
    }

    pub fn closed(&self) -> bool {
        self.state.closed.load(Ordering::Acquire)
    }

    pub fn tick(&mut self) {
        if self.closed() || self.closing {
            return;
        }
        if self.state.failed.load(Ordering::Acquire) {
            self.close();
            return;
        }
        self.flush_ime();
        self.documents.expire(&self.state);
        if let Some((start, url, command)) = self.navigation.take() {
            if start.elapsed() >= documents::MAIN_LIMIT {
                self.state.emit(WebEvent::Failure {
                    url,
                    code: mellow_surface::RULES_UNUSABLE,
                });
            } else if self.documents.prepare(&self.state, &self.host, &url) {
                self.apply(command);
            } else {
                self.navigation = Some((start, url, command));
            }
        }
        self.state.report();
        self.state.expire_dialog();
        self.state.expire_download();
        self.state.expire_files();
        self.state.expire_capture();
        self.state.send_accessibility();
        self.tools.tick(&self.host, &self.state);
        self.scheme.tick(&self.host, self.tools.active());
    }

    pub fn close(&mut self) {
        if self.closing {
            return;
        }
        self.closing = true;
        self.state.hide_dialogs(true);
        self.state.hide_files(true);
        self.state.hide_capture(true);
        self.state.abort_download(None);
        self.tools.close(&self.host, &self.state);
        if !self.closed() {
            self.host.close_browser(1);
        }
    }

    fn sound(&self) {
        self.host
            .set_audio_muted(i32::from(self.muted || self.hidden));
        self.state.emit(WebEvent::Sound {
            requested: self.muted,
            hidden: self.hidden,
            muted: self.host.is_audio_muted() != 0,
        });
    }

    fn flush_ime(&mut self) {
        loop {
            let next = self.state.ime.lock().unwrap().next();
            match next {
                Ok(None) => break,
                Ok(Some(command)) => self.apply(command),
                Err(()) => {
                    self.host.ime_cancel_composition();
                    self.state.emit(WebEvent::InputInterrupted);
                    break;
                }
            }
        }
    }

    pub fn dispatch(&mut self, command: Control) {
        if self.closing || self.closed() {
            return;
        }
        if self.state.once
            && matches!(
                command,
                Control::Web(
                    WebAction::Load(_)
                        | WebAction::Reload { .. }
                        | WebAction::Back
                        | WebAction::Forward
                        | WebAction::Compare(_)
                        | WebAction::OpenStopped(_)
                        | WebAction::Shield(_)
                ) | Control::Rules(_)
                    | Control::Inspector(..)
                    | Control::SignIn { .. }
            )
        {
            return;
        }
        if self.state.web {
            self.flush_ime();
            if self.state.ime.lock().unwrap().defer(&command) {
                return;
            }
        }
        if let Control::Web(action) = &command {
            let url = match action {
                WebAction::Load(url) | WebAction::OpenStopped(url) => Some(url.clone()),
                WebAction::Reload { .. } => self
                    .browser
                    .main_frame()
                    .map(|f| CefString::from(&f.url()).to_string()),
                WebAction::Back | WebAction::Forward | WebAction::Stop => {
                    self.navigation = None;
                    None
                }
                _ => None,
            };
            if let Some(url) = url
                && web_url(&url)
            {
                self.navigation = None;
                if !self.documents.prepare(&self.state, &self.host, &url) {
                    self.navigation = Some((Instant::now(), url, command));
                    return;
                }
            }
        }
        self.apply(command);
    }

    fn apply(&mut self, command: Control) {
        if self.closing || self.closed() {
            return;
        }
        let Self {
            ref state,
            ref browser,
            ref host,
            ref mut tools,
            ref mut seat,
            inspectable,
            ref linked,
            ..
        } = *self;
        let command = match command {
            Control::Bound { answer, steps } => {
                let keys = steps
                    .iter()
                    .any(|step| matches!(step, Step::Act(action) if action.keyboard_input()));
                let holds = !self.hidden
                    && linked.as_ref().is_some_and(|questions| {
                        questions.holds(answer) && (!keys || questions.focused(answer, browser))
                    });
                if !holds {
                    state.emit(WebEvent::Dropped(answer));
                    return;
                }
                for step in steps {
                    self.apply(match step {
                        Step::Motion(x, y) => Control::Input(Input::Motion(x, y)),
                        // Chromium animates any distance.
                        Step::Scroll(x, y) | Step::Wheel(x, y) => {
                            Control::Input(Input::Scroll(x, y))
                        }
                        Step::Act(action) => Control::Web(action),
                    });
                }
                return;
            }
            Control::SignIn { field, action } => {
                if self.hidden || tools.active() || !state.accepts_field(field, browser) {
                    // A normal Tab press can change focus before its key-up.
                    if !matches!(action, WebAction::Key { down: false, .. }) {
                        state.cancel_composition(host);
                        state.emit(WebEvent::InputInterrupted);
                    }
                    return;
                }
                Control::Web(action)
            }
            command => command,
        };
        if let Control::Web(WebAction::Accessibility(generation)) = &command {
            if state.web && !self.hidden {
                state.accessibility(host, *generation);
            }
            return;
        }
        if let Control::Web(WebAction::Assist {
            generation,
            id,
            activate,
        }) = command
        {
            if state.web
                && !self.hidden
                && let Some((code, text)) = state.assist(host, generation, id, activate)
            {
                for down in [true, false] {
                    self.dispatch(Control::Web(WebAction::Key {
                        code,
                        text: text.into(),
                        modifiers: 0,
                        down,
                    }));
                }
            }
            return;
        }
        if state.web && state.composition(host, &command, self.hidden) {
            return;
        }
        let web = state.web;
        // A click and a paste can be waiting in the same pipe read.
        // Never reuse the old field while Blink is processing the click.
        if web
            && matches!(
                &command,
                Control::Input(Input::Button(_, true))
                    | Control::Web(
                        WebAction::Click { down: true, .. }
                            | WebAction::Key {
                                code: 9,
                                down: true,
                                ..
                            }
                    )
            )
        {
            state.focus_field(false);
        }
        if matches!(
            &command,
            Control::Web(
                WebAction::Click {
                    button: mellow_surface::Button::Left,
                    down: true,
                    ..
                } | WebAction::Key {
                    code: 13 | 32,
                    down: true,
                    ..
                }
            )
        ) {
            state.file_input();
            state.capture_input();
        }
        match &command {
            Control::Input(Input::Button(_, true) | Input::Key(_, true))
            | Control::Web(
                WebAction::Click { down: true, .. }
                | WebAction::Key { down: true, .. }
                | WebAction::Text(_),
            ) => state.dialog_input(),
            Control::Web(
                WebAction::Load(_)
                | WebAction::Reload { .. }
                | WebAction::Back
                | WebAction::Forward,
            ) => {
                state.reset_dialog();
                state.reset_files();
                state.cancel_capture();
                state.dialog_input();
            }
            _ => {}
        }
        match command {
            Control::Input(Input::Resize(size)) => state.resize(host, size),
            Control::Input(input) => seat.apply(input, host),
            Control::Web(WebAction::Compare(query)) if web && !self.hidden => {
                if let Some(questions) = linked {
                    questions.ask(host, query);
                }
            }
            Control::Web(WebAction::Mute(value)) if web => {
                self.muted = value;
                self.sound();
            }
            Control::Web(WebAction::Shield(active)) if web => {
                state.filtering.store(active, Ordering::Release);
                browser.reload_ignore_cache();
            }
            Control::Web(WebAction::OpenStopped(url)) if web => {
                if state.filters.lock().unwrap().confirm(&url) {
                    seat.web(WebAction::Load(url), browser, host);
                }
            }
            Control::Web(action) if web => seat.web(action, browser, host),
            Control::Inspector(id, action) if inspectable => tools.command(id, action, host, state),
            Control::Pulse {
                id,
                document,
                renderer,
            } if web => {
                if document {
                    if let Some(frame) = browser.main_frame() {
                        pulse(&frame, id, renderer);
                    }
                } else {
                    state.emit(WebEvent::Pulse(id));
                }
            }
            Control::Capture(command) => state.capture_command(browser, command),
            Control::Dialog(reply) => state.answer_dialog(browser, reply),
            Control::Upload(reply) => state.answer_files(browser, reply),
            Control::Download(command) => state.answer_download(command),
            Control::SignIn { .. } | Control::Bound { .. } => {
                state.emit(WebEvent::InputInterrupted)
            }
            Control::Web(_) | Control::Inspector(..) | Control::Pulse { .. } => {}
            Control::Freeze(frozen) => {
                if frozen {
                    state.accessibility(host, 0);
                }
                state.hide_dialogs(frozen);
                state.hide_files(frozen);
                state.hide_capture(frozen);
                state.hide_downloads(frozen);
                tools.freeze(frozen, host, state);
                host.was_hidden(i32::from(frozen));
                if web {
                    self.hidden = frozen;
                    self.sound();
                    if !frozen {
                        host.invalidate(PaintElementType::VIEW);
                    }
                }
            }
            Control::ColorScheme(value) => {
                scheme::set(value);
                self.recolor();
            }
            Control::Rules(_) => {}
            Control::Close => self.close(),
        }
    }
}
