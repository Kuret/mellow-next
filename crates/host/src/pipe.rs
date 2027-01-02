mod capture;
mod dialog;
mod download;
mod forms;
use forms::Message;
mod gecko;
mod lifetime;
pub use lifetime::wait_for_renderers;
mod process;
pub use process::{PasswordProcess, trusted_program};
mod profile;
mod renderer;
pub(crate) mod rules;
#[cfg(target_os = "linux")]
pub use profile::browse_webkit;
pub use renderer::RendererStatus;
#[cfg(target_os = "linux")]
mod seat;
mod temporary;
#[cfg(windows)]
pub mod texture_probe;
mod upload;
use crate::{Frame, Host, Input, InspectorCommand, Size, Surface};
use anyhow::{Context, Result, bail, ensure};
use mellow_surface::{Control, Packet, WebAction, WebEvent, validate, web_url};
use process::Process;
pub use profile::SiteData;
use std::{
    collections::VecDeque,
    io::{BufWriter, Read, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, SyncSender},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};
use temporary::TemporaryHome;
pub use temporary::{cleanup_temporary_profiles, keep_temporary_sites_in};
pub use upload::{FileSelection, PreparedUpload, UploadTarget};

#[derive(Default)]
struct State {
    view_rules_failed: AtomicBool,
    rules: Arc<rules::Status>,
    window: std::sync::OnceLock<std::task::Waker>,
    frame: Mutex<Option<Surface>>,
    events: Mutex<Vec<WebEvent>>,
    forms: Mutex<forms::Route>,
    ladybird_tab: bool,
    ladybird_fill: AtomicBool,
    dialogs: Mutex<dialog::Inbox>,
    transfer: Mutex<download::Transfer>,
    upload: Mutex<upload::Inbox>,
    error: Mutex<Option<String>>,
    stop: AtomicBool,
    frozen: AtomicBool,
    witness: Mutex<Witness>,
    #[cfg(target_os = "linux")]
    output: Option<NativeOutput>,
}

/// WebKitGTK gets its pointer from a seat of ours, past its helper. So this
/// side has to know which page an answer came from, and if it is still here.
#[derive(Default)]
struct Witness {
    page: u64,
    leaving: bool,
    answers: std::collections::VecDeque<(std::num::NonZeroU32, u64)>,
}

impl Witness {
    fn see(&mut self, event: &WebEvent) {
        match event {
            WebEvent::Loading { running: true, .. } => self.leaving = true,
            WebEvent::Loading { .. } | WebEvent::Failure { .. } => self.leaving = false,
            WebEvent::Address { same_document, .. } => {
                self.leaving = false;
                self.page += u64::from(!same_document);
            }
            WebEvent::Compared(reply) => {
                if self.answers.len() >= 256 {
                    self.answers.pop_front();
                }
                self.answers.push_back((reply.id(), self.page));
            }
            _ => {}
        }
    }

    fn holds(&self, answer: std::num::NonZeroU32) -> bool {
        !self.leaving && self.answers.contains(&(answer, self.page))
    }

    /// A click or a key goes around the helper. This side can't be sure that
    /// the page didn't change a moment ago, so those stay in the leading pane.
    /// Scrolling and pointing do no harm.
    fn allows(&self, answer: std::num::NonZeroU32, steps: &[mellow_surface::Step]) -> bool {
        self.holds(answer)
            && !steps
                .iter()
                .any(|step| matches!(step, mellow_surface::Step::Act(_)))
    }
}

impl State {
    fn wake_on_output(&self, wake: &std::task::Waker) -> bool {
        self.window.get_or_init(|| wake.clone()).will_wake(wake)
    }

    fn notify_window(&self) {
        if let Some(window) = self.window.get() {
            window.wake_by_ref();
        }
    }

    // Semantics describe the whole current document. Retain at most one
    // pending copy, preserving the relative order of every discrete event.
    fn enqueue(&self, event: WebEvent) -> bool {
        if let WebEvent::Failure {
            code: mellow_surface::RULES_UNUSABLE,
            ..
        } = &event
        {
            self.view_rules_failed.store(true, Ordering::Release);
        }
        if matches!(event, WebEvent::RendererProcess(_)) {
            return true;
        }
        self.form_navigation(&event);
        self.witness.lock().unwrap().see(&event);
        let mut events = self.events.lock().unwrap();
        if self.stop.load(Ordering::Acquire) {
            return true;
        }
        if matches!(
            event,
            WebEvent::Accessibility(_)
                | WebEvent::Address {
                    same_document: false,
                    ..
                }
        ) {
            events.retain(|e| !matches!(e, WebEvent::Accessibility(_)));
            if matches!(event, WebEvent::Accessibility(_)) && self.frozen.load(Ordering::Acquire) {
                return true;
            }
        }
        if matches!(event, WebEvent::SignInField(_)) {
            events.retain(|e| !matches!(e, WebEvent::SignInField(_)));
        }
        // Never let an unresponsive UI turn a stream into an unbounded allocation.
        if events.len() >= 512 {
            return false;
        }
        events.push(event);
        drop(events);
        self.notify_window();
        true
    }

    // A receiver may already have selected a route when its owner locks
    // the Space. Check the flag under the same lock used for discarding.
    fn publish(&self, surface: Option<Surface>) {
        let mut slot = self.frame.lock().unwrap();
        if !self.stop.load(Ordering::Acquire) {
            *slot = surface;
            drop(slot);
            self.notify_window();
        }
    }

    fn discard(&self) {
        self.stop.store(true, Ordering::Release);
        self.frame.lock().unwrap().take();
        self.events.lock().unwrap().clear();
        self.forms.lock().unwrap().invalidate();
    }

    fn set_frozen(&self, frozen: bool) {
        self.frozen.store(frozen, Ordering::Release);
        if frozen {
            self.events
                .lock()
                .unwrap()
                .retain(|e| !matches!(e, WebEvent::Accessibility(_)));
        }
    }
}

// Only the private compositor can supply frames in native mode. The helper
// still controls document state over the authenticated event connection.
#[cfg(target_os = "linux")]
struct NativeOutput {
    viewport: Mutex<Size>,
    resizes: std::sync::atomic::AtomicU32,
    present: AtomicBool,
    focus: Option<Mutex<Option<Instant>>>,
}

#[cfg(target_os = "linux")]
impl NativeOutput {
    fn new(size: Size, uses_seat: bool) -> Self {
        Self {
            viewport: Mutex::new(Self::extent(size)),
            resizes: Default::default(),
            present: AtomicBool::new(false),
            focus: (!uses_seat).then(|| Mutex::new(Some(Instant::now()))),
        }
    }

    fn extent(size: Size) -> Size {
        // A compositor configures physical pixels. Always rounding up could
        // change a 721 CSS px viewport into 722 CSS px at 125% scaling.
        let axis = |logical: u32| (logical as f32 * size.factor()).round() as u32;
        Size::new(axis(size.width()), axis(size.height()))
    }
}

/// Consecutive motion or resize samples supersede each other. Preserve the
/// sample on either side of every click, wheel event or keyboard command.
#[derive(Default)]
struct Pending {
    fifo: Mutex<VecDeque<Message>>,
    scheme: crate::scheme::Follower,
    monitor: Option<gecko::Monitor>,
}
impl Pending {
    fn push(&self, message: Control) -> bool {
        let mut fifo = self.fifo.lock().unwrap();
        #[cfg(target_os = "linux")]
        if matches!(message, Control::Input(Input::Resize(_)))
            && let Some(monitor) = &self.monitor
        {
            monitor.queued();
        }
        if message == Control::Close {
            fifo.clear();
        } else if let Some(Message::Ordinary(last)) = fifo.back_mut()
            && (matches!(
                (&*last, &message),
                (
                    Control::Input(Input::Motion(..)),
                    Control::Input(Input::Motion(..))
                ) | (
                    Control::Input(Input::Resize(_)),
                    Control::Input(Input::Resize(_))
                )
            ) || matches!(
                (&*last, &message),
                (Control::Pulse { document: a, .. }, Control::Pulse { document: b, .. }) if a == b
            ))
        {
            *last = message;
            return true;
        }
        if fifo.len() >= 256 {
            return false;
        }
        fifo.push_back(Message::Ordinary(message));
        true
    }
    fn pop(&self) -> Option<Control> {
        let mut fifo = self.fifo.lock().unwrap();
        if !matches!(fifo.front(), Some(Message::Ordinary(_))) {
            return None;
        }
        let Some(Message::Ordinary(command)) = fifo.pop_front() else {
            unreachable!()
        };
        Some(command)
    }

    // Only the most recent request needs a receipt. A newer resize
    // separated by another input event may already be queued behind it.
    #[cfg(target_os = "linux")]
    fn resize_ticket(&self) -> Option<std::num::NonZeroU32> {
        let fifo = self.fifo.lock().unwrap();
        if fifo
            .iter()
            .any(|c| matches!(c, Message::Ordinary(Control::Input(Input::Resize(_)))))
        {
            return None;
        }
        self.monitor.as_ref()?.ticket()
    }
}

#[derive(Clone, Copy)]
pub enum Backend {
    Unfiltered,
    #[cfg(all(feature = "windows-ladybird", any(windows, target_os = "linux")))]
    LadybirdBrowser,
    #[cfg(feature = "ladybird-guide")]
    LadybirdGuide,
    #[cfg(all(target_os = "linux", feature = "ladybird-profiles"))]
    LadybirdProfile {
        filter: Option<&'static str>,
        textures: bool,
    },
    #[cfg(target_os = "linux")]
    LadybirdProbe {
        filter: crate::LadybirdFilter,
        linked: bool,
    },
    Probe {
        filtering: bool,
    },
    Chromium {
        filtering: bool,
        inspector: bool,
        /// A pane of a linked comparison in a process of its own.
        linked: bool,
    },
    Gecko {
        inspector: bool,
    },
    #[cfg(target_os = "linux")]
    WebKit {
        filtering: bool,
        dedicated: bool,
    },
}

impl Backend {
    fn web_channel(self) -> bool {
        match self {
            #[cfg(target_os = "linux")]
            Self::LadybirdProbe { linked, .. } => cfg!(feature = "ladybird-comparison") && linked,
            #[cfg(feature = "ladybird-guide")]
            Self::LadybirdGuide => true,
            _ => !self.probe(),
        }
    }

    /// Requests this view has no way to answer never reach the window.
    fn accepts(self, event: &WebEvent) -> bool {
        match (self, event) {
            #[cfg(all(feature = "windows-ladybird", any(windows, target_os = "linux")))]
            (Self::LadybirdBrowser, event) => matches!(
                event,
                WebEvent::RulesApplied(_)
                    | WebEvent::Filtering { .. }
                    | WebEvent::Stopped { .. }
                    | WebEvent::Version(_)
                    | WebEvent::Pulse(_)
                    | WebEvent::Address { .. }
                    | WebEvent::Title { .. }
                    | WebEvent::Loading { .. }
                    | WebEvent::Failure { .. }
                    | WebEvent::Cursor(_)
                    | WebEvent::Hover(_)
                    | WebEvent::Edited
                    | WebEvent::Refused
                    | WebEvent::Compared(_)
                    | WebEvent::Dropped(_)
                    | WebEvent::InputInterrupted
            ),
            _ => true,
        }
    }

    fn probe(self) -> bool {
        match self {
            #[cfg(feature = "ladybird-guide")]
            Self::LadybirdGuide => true,
            Self::Probe { .. } => true,
            #[cfg(target_os = "linux")]
            Self::LadybirdProbe { .. } => true,
            _ => false,
        }
    }

    fn native(self) -> bool {
        #[cfg(target_os = "linux")]
        if matches!(self, Self::WebKit { .. }) {
            return true;
        }
        cfg!(target_os = "linux")
            && matches!(self, Self::Gecko { .. })
            && !gecko::compositor_requested()
            && std::env::var("MELLOW_GECKO_WAYLAND").as_deref() != Ok("0")
    }
    fn inspectable(self) -> bool {
        matches!(
            self,
            Self::Chromium {
                inspector: true,
                ..
            } | Self::Gecko { inspector: true }
        )
    }

    fn label(self) -> &'static str {
        match self {
            #[cfg(all(feature = "windows-ladybird", any(windows, target_os = "linux")))]
            Self::LadybirdBrowser => "Ladybird",
            #[cfg(target_os = "linux")]
            Self::LadybirdProbe { .. } => "Ladybird",
            #[cfg(all(target_os = "linux", feature = "ladybird-profiles"))]
            Self::LadybirdProfile { .. } => "Ladybird",
            #[cfg(feature = "ladybird-guide")]
            Self::LadybirdGuide => "Ladybird",
            Self::Unfiltered | Self::Probe { .. } | Self::Chromium { .. } => "CEF",
            Self::Gecko { .. } => "Gecko",
            #[cfg(target_os = "linux")]
            Self::WebKit { .. } => "WebKit",
        }
    }

    fn connect(
        self,
        binary: &Path,
        home: &Path,
        probe: Option<&str>,
        stop: &AtomicBool,
        native: bool,
        files: Option<&rules::Files>,
    ) -> Result<Connection> {
        match self {
            #[cfg(all(feature = "windows-ladybird", any(windows, target_os = "linux")))]
            Self::LadybirdBrowser => {
                let mut child = ladybird_command(binary, home, false);
                files.context(rules::UNAVAILABLE)?.configure(&mut child);
                Connection::piped(&mut child)
            }
            #[cfg(target_os = "linux")]
            Self::WebKit { .. } => bail!("WebKit requires a profile."),
            #[cfg(all(target_os = "linux", feature = "ladybird-profiles"))]
            Self::LadybirdProfile { .. } => {
                bail!("Ladybird profile tests need a separate lab store.")
            }
            #[cfg(feature = "ladybird-guide")]
            Self::LadybirdGuide => {
                let port = probe
                    .and_then(crate::guide::port)
                    .context("Choose the built-in trail guide.")?;
                let mut child = isolated(binary, home);
                child
                    .stdin(Stdio::piped())
                    .stdout(Stdio::piped())
                    .env("MELLOW_MODE", "ladybird-guide-1")
                    .env("MELLOW_GUIDE_PORT", port.to_string());
                if crate::guide::verifying() {
                    child.env("MELLOW_GUIDE_VERIFY", "1");
                }
                Connection::piped(&mut child)
            }
            #[cfg(target_os = "linux")]
            Self::LadybirdProbe { filter, .. } => {
                let address = probe.context("Ladybird requires a local test page.")?;
                validate(address)?;
                let mut child = isolated(binary, home);
                child
                    .stdin(Stdio::piped())
                    .stdout(Stdio::piped())
                    .env(
                        "MELLOW_MODE",
                        if !self.web_channel() {
                            "ladybird-probe-1"
                        } else if crate::standalone_ladybird_site(address) {
                            "ladybird-site-2"
                        } else {
                            "ladybird-compare-1"
                        },
                    )
                    .env("MELLOW_PROBE", address)
                    .env(
                        "MELLOW_FILTER",
                        match filter {
                            crate::LadybirdFilter::Off => "off",
                            crate::LadybirdFilter::Native => "native",
                        },
                    );
                Connection::piped(&mut child)
            }
            Self::Gecko { inspector } => gecko::connect(
                binary,
                home,
                stop,
                inspector,
                gecko::Mode::Dedicated { native },
                files,
            ),
            Self::Unfiltered => {
                let mut child = command(binary, home, None, false, false);
                Connection::piped(child.env("MELLOW_UNFILTERED_ONCE", "1"))
            }
            Self::Probe { filtering } | Self::Chromium { filtering, .. } => {
                let mut child = command(binary, home, probe, filtering, self.inspectable());
                let linked = matches!(self, Self::Chromium { linked: true, .. });
                linked_pane(&mut child, linked);
                if let Some(files) = files {
                    files.configure(&mut child);
                }
                Connection::piped(&mut child)
            }
        }
    }
}

#[cfg(all(feature = "windows-ladybird", any(windows, target_os = "linux")))]
fn ladybird_command(binary: &Path, home: &Path, profile: bool) -> Command {
    let mut child = isolated(binary, home);
    child
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .env("MELLOW_MODE", mellow_surface::ladybird_protocol(profile));
    // Let the browser use its own driver probe. Frames still come back
    // through ordinary IPC, without a shared texture or a GPU handle.
    #[cfg(windows)]
    if profile && crate::acceleration::shared() {
        child.env("MELLOW_LADYBIRD_GPU", "1");
    }
    #[cfg(any(debug_assertions, target_os = "linux"))]
    if let Some(runtime) = std::env::var_os("MELLOW_LADYBIRD_RUNTIME") {
        child.env("MELLOW_LADYBIRD_RUNTIME", runtime);
    }
    child
}

struct Connection {
    child: Process,
    output: Box<dyn Read + Send>,
    input: Box<dyn Write + Send>,
}

impl Connection {
    fn piped(command: &mut Command) -> Result<Self> {
        let mut child = Process::spawn(command)?;
        let output = child
            .child
            .stdout
            .take()
            .context("Missing browser output pipe.")?;
        let input = child
            .child
            .stdin
            .take()
            .context("Missing browser input pipe.")?;
        Ok(Connection {
            child,
            output: Box::new(output),
            input: Box::new(input),
        })
    }
}

pub struct PipeHost {
    engine: Option<crate::Engine>,
    once: bool,
    state: Arc<State>,
    control: Arc<Pending>,
    wake: SyncSender<()>,
    worker: Option<JoinHandle<()>>,
    profile: Option<std::sync::Weak<profile::Hub>>,
    owner: Option<Box<profile::Pool>>,
    view: Option<mellow_surface::ViewId>,
    size: Size,
    web: bool,
    /// Only ever shows the test page that is built into its helper.
    fixed: bool,
    /// Pointer input goes to the page past its helper.
    seated: bool,
    linked: bool,
    inspectable: bool,
    capture: bool,
}

impl PipeHost {
    pub fn launch(binary: PathBuf, url: String, size: Size, backend: Backend) -> Result<Self> {
        let web = !backend.probe();
        let label = backend.label();
        if web {
            ensure!(web_url(&url), "This web address cannot open here.");
        } else {
            validate(&url)?;
        }
        let binary = binary.canonicalize()?;
        ensure!(binary.is_file(), "Choose a {label} host executable.");
        let control = Arc::new(Pending {
            monitor: matches!(backend, Backend::Gecko { .. })
                .then(|| gecko::Monitor::new(backend.native())),
            ..Pending::default()
        });
        let (wake, reader) = mpsc::sync_channel(1);
        control.push(Control::Input(Input::Resize(size)));
        // The first address travels through the private input pipe. Child processes
        // never inherit a user's URL in their environment or argument list.
        let probe = if web {
            control.push(Control::Web(WebAction::Load(url)));
            None
        } else {
            Some(url)
        };
        let state = Arc::new(State {
            #[cfg(target_os = "linux")]
            output: backend.native().then(|| NativeOutput::new(size, false)),
            ..State::default()
        });
        let target = state.clone();
        let pending = control.clone();
        control.scheme.start(&wake);
        wake.try_send(())?;
        let registered = lifetime::register();
        let worker = thread::Builder::new()
            .name(format!("mellow-{label}"))
            .spawn(move || {
                let _guard = registered;
                if let Err(e) = serve(&target, pending, reader, &binary, probe.as_deref(), backend)
                    && !target.stop.load(Ordering::Acquire)
                {
                    *target.error.lock().unwrap() = Some(e.to_string());
                }
            })?;
        Ok(Self {
            state,
            control,
            wake,
            worker: Some(worker),
            profile: None,
            owner: None,
            view: None,
            size,
            web: backend.web_channel(),
            once: matches!(backend, Backend::Unfiltered),
            engine: match backend {
                Backend::Unfiltered | Backend::Chromium { .. } => Some(crate::Engine::Chromium),
                Backend::Gecko { .. } => Some(crate::Engine::Gecko),
                #[cfg(all(feature = "windows-ladybird", any(windows, target_os = "linux")))]
                Backend::LadybirdBrowser => Some(crate::Engine::Ladybird),
                _ => None,
            },
            fixed: !web,
            seated: false,
            linked: false,
            inspectable: backend.inspectable(),
            capture: false,
        })
    }
    fn notify(&self) {
        if let Some(worker) = &self.worker {
            worker.thread().unpark();
        }
        #[cfg(target_os = "linux")]
        if let Some(hub) = self.profile.as_ref().and_then(std::sync::Weak::upgrade) {
            hub.notify();
        }
    }

    fn post(&self, message: Control) {
        if self.state.stop.load(Ordering::Acquire) {
            return;
        }
        self.interrupt_forms(&message);
        if !self.control.push(message)
            || matches!(
                self.wake.try_send(()),
                Err(mpsc::TrySendError::Disconnected(_))
            )
        {
            *self.state.error.lock().unwrap() = Some("The engine stopped accepting input.".into());
            self.stop();
        }
    }
}

impl Host for PipeHost {
    fn rules_unusable(&self) -> bool {
        self.state.view_rules_failed.load(Ordering::Acquire)
            || self.state.rules.unusable.load(Ordering::Acquire)
    }
    fn rules_fallback(&self) -> Option<crate::RulesFallback> {
        *self.state.rules.fallback.lock().unwrap()
    }
    fn engine(&self) -> Option<crate::Engine> {
        self.engine
    }
    fn unfiltered_once(&self) -> bool {
        self.once
    }
    fn wake_on_output(&self, wake: &std::task::Waker) -> bool {
        self.state.wake_on_output(wake)
    }

    fn opening_status(&self) -> Option<crate::OpeningStatus> {
        self.profile.as_ref()?.upgrade()?.opening_status(self.view?)
    }
    fn web(&self, action: WebAction) {
        if self.once
            && matches!(
                action,
                WebAction::Load(_)
                    | WebAction::OpenStopped(_)
                    | WebAction::Reload { .. }
                    | WebAction::Back
                    | WebAction::Forward
                    | WebAction::Compare(_)
                    | WebAction::Shield(_)
            )
        {
            return;
        }
        // An ordinary tab never answers questions about its controls. Only
        // a pane opened for linked input does, and its inspector stays off.
        if matches!(action, WebAction::Compare(_))
            && (self.profile.is_some() && self.owner.is_none() && !self.linked || self.inspectable)
        {
            return;
        }
        if self.web && action.valid() {
            #[cfg(target_os = "linux")]
            if let Some(focus) = self
                .state
                .output
                .as_ref()
                .and_then(|output| output.focus.as_ref())
                && matches!(
                    action,
                    WebAction::Focus(_) | WebAction::Click { down: true, .. }
                )
            {
                *focus.lock().unwrap() =
                    (!matches!(action, WebAction::Focus(false))).then(Instant::now);
                self.notify();
            }
            self.post(Control::Web(action));
        }
    }
    fn ladybird_fill(&self) -> bool {
        self.engine == Some(crate::Engine::Ladybird)
            && self.state.ladybird_tab
            && !self.linked
            && !self.state.stop.load(Ordering::Acquire)
            && self.state.ladybird_fill.load(Ordering::Acquire)
    }
    fn forms(&self, command: mellow_surface::forms::Command) -> bool {
        self.post_form(command)
    }
    fn form_events(&self) -> Vec<mellow_surface::forms::Event> {
        self.drain_forms()
    }
    fn sign_in(&self, field: std::num::NonZeroU32, action: WebAction) -> bool {
        if self.web && !self.frozen() && action.keyboard_input() && action.valid() {
            self.post(Control::SignIn { field, action });
            return true;
        }
        false
    }
    fn bound(&self, answer: std::num::NonZeroU32, steps: Vec<mellow_surface::Step>) {
        if !self.web || self.frozen() || !steps.iter().all(mellow_surface::Step::valid) {
            return;
        }
        if self.seated {
            if !self.state.witness.lock().unwrap().allows(answer, &steps) {
                self.state.enqueue(WebEvent::Dropped(answer));
                return;
            }
        } else if !self.fixed {
            self.post(Control::Bound { answer, steps });
            return;
        }
        for step in steps {
            use mellow_surface::Step;
            self.post(match step {
                Step::Motion(x, y) => Control::Input(Input::Motion(x, y)),
                Step::Scroll(x, y) | Step::Wheel(x, y) => Control::Input(Input::Scroll(x, y)),
                Step::Act(action) => Control::Web(action),
            });
        }
    }
    fn pulse(&self, id: std::num::NonZeroU32, document: bool) {
        if self.web && !self.frozen() {
            self.post(Control::Pulse {
                id,
                document,
                renderer: false,
            });
        }
    }
    fn renderer_status(&self) -> Option<RendererStatus> {
        if let (Some(hub), Some(id)) = (
            self.profile.as_ref().and_then(std::sync::Weak::upgrade),
            self.view,
        ) && !self.state.stop.load(Ordering::Acquire)
            && let Some(check) = hub.renderer.get()
        {
            return check.poll(id, |command| self.post(command));
        }
        Some(RendererStatus::Unsupported)
    }
    fn can_request_capture(&self) -> bool {
        self.capture && self.view.is_some() && !self.state.stop.load(Ordering::Acquire)
    }
    fn capture(&self, command: crate::CaptureCommand) -> bool {
        if !self.can_request_capture()
            || !command.valid()
            || self.frozen() && !matches!(command, crate::CaptureCommand::Cancel(_))
        {
            return false;
        }
        if let crate::CaptureCommand::Allow(request) = &command {
            let Some(hub) = self.profile.as_ref().and_then(std::sync::Weak::upgrade) else {
                return false;
            };
            if !self
                .view
                .is_some_and(|id| hub.capture.authorize(id, request))
            {
                self.post(Control::Capture(crate::CaptureCommand::Cancel(request.id)));
                return false;
            }
        }
        self.post(Control::Capture(command));
        !self.state.stop.load(Ordering::Acquire)
    }
    fn answer_dialog(&self, reply: crate::DialogReply) -> bool {
        if self.view.is_none()
            || self.state.stop.load(Ordering::Acquire)
            || self.frozen() && reply.value.is_some()
            || !self.state.dialogs.lock().unwrap().answer(&reply)
        {
            return false;
        }
        self.post(Control::Dialog(reply));
        !self.state.stop.load(Ordering::Acquire)
    }

    fn upload_target(&self, id: crate::UploadId) -> Option<UploadTarget> {
        self.pick_target(id)
    }
    fn answer_upload(&self, id: crate::UploadId, files: Option<PreparedUpload>) -> bool {
        self.send_files(id, files)
    }
    fn download(&self, command: crate::DownloadCommand) -> bool {
        if self.view.is_none()
            || self.state.stop.load(Ordering::Acquire)
            || self.frozen() && matches!(command, crate::DownloadCommand::Accept(_))
            || !self.state.transfer.lock().unwrap().command(&command)
        {
            return false;
        }
        self.post(Control::Download(command));
        !self.state.stop.load(Ordering::Acquire)
    }

    fn take_download(&self, id: crate::DownloadId) -> Result<std::fs::File> {
        ensure!(
            !self.state.stop.load(Ordering::Acquire),
            "This session has ended."
        );
        let view = self.view.context("Downloads are unavailable here.")?;
        let root = self
            .profile
            .as_ref()
            .and_then(std::sync::Weak::upgrade)
            .context("This session has ended.")?;
        let directory = root
            .staging
            .get()
            .context("Downloads are unavailable here.")?;
        let length = self.state.transfer.lock().unwrap().take(id)?;
        download::take_file(directory, view, id, length)
    }

    fn can_inspect(&self) -> bool {
        self.inspectable && !self.state.stop.load(Ordering::Acquire)
    }

    fn inspect(&self, id: u32, action: InspectorCommand) -> bool {
        if id == 0
            || !action.valid()
            || !self.can_inspect()
            || self.frozen() && action != InspectorCommand::Close
        {
            return false;
        }
        self.post(Control::Inspector(id, action));
        true
    }

    fn has_pending_edit(&self) -> bool {
        self.state
            .events
            .lock()
            .unwrap()
            .iter()
            .any(|e| matches!(e, WebEvent::Edited))
    }
    fn events(&self) -> Vec<WebEvent> {
        std::mem::take(&mut *self.state.events.lock().unwrap())
    }
    fn send(&mut self, input: Input) {
        if let Input::Resize(size) = input {
            if self.size == size {
                return;
            }
            if size.factor() != self.size.factor()
                && let Some(monitor) = &self.control.monitor
            {
                monitor.changed();
            }
            self.size = size;
            #[cfg(target_os = "linux")]
            if let Some(output) = self.state.output.as_ref() {
                *output.viewport.lock().unwrap() = NativeOutput::extent(size);
                output.resizes.fetch_add(1, Ordering::AcqRel);
                self.notify();
            }
        }
        let gecko = self.control.monitor.is_some();
        self.post(Control::Input(if gecko {
            input
        } else {
            input.without_wheel()
        }));
    }
    fn take_frame(&self) -> Option<Frame> {
        self.take_surface()?
            .into_frame()
            .map_err(|error| {
                *self.state.error.lock().unwrap() = Some(error.to_string());
            })
            .ok()
    }
    fn take_surface(&self) -> Option<Surface> {
        if self.state.stop.load(Ordering::Acquire) || self.frozen() {
            return None;
        }
        #[cfg(target_os = "linux")]
        if let Some(output) = &self.state.output
            && !output.present.load(Ordering::Acquire)
        {
            return None;
        }
        let mut slot = self.state.frame.lock().unwrap();
        if !self.size.accepts(slot.as_ref()?.size()) {
            slot.take();
            return None;
        }
        if let Some(monitor) = &self.control.monitor
            && !monitor.ready(Instant::now())
        {
            return None;
        }
        slot.take()
    }
    fn error(&self) -> Option<String> {
        self.state.error.lock().unwrap().clone().or_else(|| {
            self.worker
                .as_ref()
                .is_some_and(|w| w.is_finished())
                .then(|| "The engine stopped.".into())
        })
    }
    fn freeze(&self, frozen: bool) {
        self.post(Control::Freeze(frozen));
        self.state.set_frozen(frozen);
        self.notify();
    }
    fn frozen(&self) -> bool {
        self.state.frozen.load(Ordering::Acquire)
    }
    fn uses_saved_site_data(&self) -> bool {
        self.profile
            .as_ref()
            .and_then(std::sync::Weak::upgrade)
            .is_some_and(|hub| hub.saved)
    }
    fn restart_stalled(&self) -> bool {
        self.profile
            .as_ref()
            .and_then(std::sync::Weak::upgrade)
            .zip(self.view)
            .is_some_and(|(hub, id)| {
                let fresh = hub.restart_stalled(id);
                if hub.stopping() {
                    let _ = self.wake.try_send(());
                    self.notify();
                }
                fresh
            })
    }
    fn stop(&self) {
        if !self.state.stop.swap(true, Ordering::AcqRel) {
            if let (Some(hub), Some(id)) = (
                self.profile.as_ref().and_then(std::sync::Weak::upgrade),
                self.view,
            ) {
                hub.capture.close(id, Instant::now());
            }
            self.state.discard();
            self.control.push(Control::Close);
            let _ = self.wake.try_send(());
            self.notify();
        }
    }
}

impl Drop for PipeHost {
    fn drop(&mut self) {
        self.stop();
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

#[cfg(target_os = "linux")]
mod audio;

#[cfg(target_os = "linux")]
fn wayland_socket() -> Option<PathBuf> {
    use std::{env, os::unix::fs::FileTypeExt};
    let display = PathBuf::from(env::var_os("WAYLAND_DISPLAY")?);
    let path = if display.is_absolute() {
        display
    } else {
        PathBuf::from(env::var_os("XDG_RUNTIME_DIR")?).join(display)
    };
    (path.is_absolute() && path.metadata().ok()?.file_type().is_socket()).then_some(path)
}

pub(super) fn desktop_available() -> bool {
    #[cfg(target_os = "linux")]
    return wayland_socket().is_some();
    #[cfg(not(target_os = "linux"))]
    cfg!(any(target_os = "windows", target_os = "macos"))
}

/// Chromium docks its DevTools below the page. They open in a window of
/// their own only for someone who asks for that.
fn tools_window() -> bool {
    std::env::var("MELLOW_CHROMIUM_TOOLS").as_deref() == Ok("window")
}

/// Docked tools are drawn off screen. Only a window needs the desktop.
pub(super) fn chromium_tools() -> bool {
    !tools_window() || desktop_available()
}

// These app modes serve only the built-in loopback fixtures, use disposable
// profiles and exit after the check. They must never prompt for access to
// the user's login keychain. No profile, URL or environment override opts in.
// The host tests need the same. Their cargo feature is never in an app.
#[cfg(any(test, target_os = "macos"))]
fn mac_fixture(args: &[std::ffi::OsString]) -> bool {
    match args {
        [flag] => flag == "--check-renderers" || flag == "--check-engines",
        [flag, _, _] => flag == "--check-webkit-comparison",
        _ => false,
    }
}

/// Only a pane of a comparison answers questions about its page.
fn linked_pane(child: &mut Command, linked: bool) {
    if linked {
        child.env("MELLOW_LINKED", "1");
    } else {
        child.env_remove("MELLOW_LINKED");
    }
}

fn command(
    binary: &Path,
    home: &Path,
    probe: Option<&str>,
    filtering: bool,
    inspector: bool,
) -> Command {
    let mut child = isolated(binary, home);
    child
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .env(
            "MELLOW_MODE",
            if probe.is_none() {
                mellow_surface::WEB_PROTOCOL
            } else {
                "probe"
            },
        )
        .env("MELLOW_HOST_HOME", home)
        .env("MELLOW_FILTER", if filtering { "1" } else { "0" })
        .args(["--disable-background-networking", "--no-first-run"]);
    if let Some(url) = probe {
        child.env("MELLOW_PROBE", url);
    } else if inspector {
        child.env(
            "MELLOW_INSPECTABLE",
            if tools_window() { "window" } else { "1" },
        );
    }
    #[cfg(target_os = "windows")]
    if !inspector || probe.is_some() || !crate::acceleration::chromium() {
        child.arg("--disable-gpu");
    }
    #[cfg(not(any(target_os = "linux", target_os = "windows")))]
    child.arg("--disable-gpu");
    #[cfg(target_os = "macos")]
    if mac_fixture(&std::env::args_os().skip(1).collect::<Vec<_>>()) {
        child.arg("--use-mock-keychain");
    }
    #[cfg(target_os = "linux")]
    {
        if inspector
            && probe.is_none()
            && let Some(display) = wayland_socket()
        {
            // Let Chromium check the driver and create its own sandboxed
            // GPU process. Never force a blocked driver or a software GL API.
            if !crate::acceleration::chromium() {
                child.arg("--disable-gpu");
            }
            child
                .arg("--ozone-platform=wayland")
                // Chromium 158's per-surface scale overrides GetScreenInfo.
                // OSR has no native view, so it forced every screen to 1x.
                // Let the host supply the exact scale for each pane instead.
                .arg("--disable-features=WaylandFractionalScaleV1")
                .env("WAYLAND_DISPLAY", display)
                .env("XDG_SESSION_TYPE", "wayland")
                .env("GDK_BACKEND", "wayland")
                .env("NO_AT_BRIDGE", "1");
        } else {
            child.arg("--ozone-platform=headless").arg("--disable-gpu");
            if tools_window() {
                child.env_remove("MELLOW_INSPECTABLE");
            }
        }
        child.env("LD_LIBRARY_PATH", binary.parent().unwrap());
    }
    child
}

fn isolated(binary: &Path, home: &Path) -> Command {
    let mut child = Command::new(binary);
    child
        .current_dir(home)
        .env_clear()
        .env("HOME", home)
        .env("TMPDIR", home)
        .env("LANG", "C.UTF-8");
    crate::scheme::configure(&mut child);
    #[cfg(target_os = "linux")]
    child
        .env("PATH", "/usr/bin:/bin")
        .env("XDG_RUNTIME_DIR", home);
    #[cfg(target_os = "macos")]
    child.env("PATH", "/usr/bin:/bin:/usr/sbin:/sbin");
    #[cfg(target_os = "windows")]
    {
        child
            .env("TEMP", home)
            .env("TMP", home)
            .env("USERPROFILE", home)
            .env("LOCALAPPDATA", home)
            .env("APPDATA", home);
        for var in [
            "SystemRoot",
            "WINDIR",
            "SystemDrive",
            "ProgramFiles",
            "ProgramFiles(x86)",
        ] {
            if let Some(value) = std::env::var_os(var) {
                child.env(var, value);
            }
        }
    }
    child
}

fn serve(
    target: &Arc<State>,
    pending: Arc<Pending>,
    reader: Receiver<()>,
    binary: &Path,
    probe: Option<&str>,
    backend: Backend,
) -> Result<()> {
    let label = backend.label();
    let dir = TemporaryHome::new(label)?;
    #[cfg(target_os = "linux")]
    let mut surface = target
        .output
        .as_ref()
        .map(|output| {
            let size = *output.viewport.lock().unwrap();
            mellow_wayland::Host::attach(dir.path(), size)
        })
        .transpose()?;
    #[cfg(target_os = "linux")]
    let native = surface.is_some();
    #[cfg(not(target_os = "linux"))]
    let native = false;
    let mut settings = rules::Settings::default();
    if let Backend::Chromium { filtering, .. } = backend {
        settings.filtering = Some(filtering);
    }
    let mut delivery = rules::Delivery::new(settings);
    delivery.status = target.rules.clone();
    let single = rules::target(backend)
        .map(|_| rules::Single::take(&pending, native))
        .transpose()?;
    let Connection {
        mut child,
        input,
        output,
    } = delivery.start(
        backend,
        single,
        &target.stop,
        || Ok(()),
        |files| backend.connect(binary, dir.path(), probe, &target.stop, native, files),
    )?;
    let frame_target = target.clone();
    #[cfg(target_os = "linux")]
    let supervisor = thread::current();
    #[cfg(target_os = "linux")]
    let receipts = pending.clone();
    let web = backend.web_channel();
    let frames = thread::Builder::new()
        .name(format!("{label}-frames"))
        .spawn(move || {
            let mut incoming = mellow_surface::forms::Reader::new(output);
            while let Ok(packet) = Packet::read(&mut incoming) {
                if frame_target.stop.load(Ordering::Acquire) {
                    break;
                }
                match packet {
                    Packet::Pixels(frame)
                        if !native && !frame_target.frozen.load(Ordering::Acquire) =>
                    {
                        frame_target.publish(Some(Surface::Pixels(frame)));
                    }
                    #[cfg(target_os = "linux")]
                    Packet::GeckoPainted(ticket) if native => {
                        if let Some(monitor) = &receipts.monitor {
                            monitor.painted(ticket, Instant::now());
                        }
                    }
                    Packet::Forms(event) if web => frame_target.form_event(event),
                    Packet::Event(event) if web && backend.accepts(&event) => {
                        #[cfg(target_os = "linux")]
                        if let Some(output) = frame_target.output.as_ref()
                            && matches!(event, WebEvent::Address { .. })
                        {
                            output.present.store(true, Ordering::Release);
                            supervisor.unpark();
                        }
                        if !frame_target.enqueue(event) {
                            break;
                        }
                    }
                    _ => {}
                }
            }
        })?;
    #[cfg(target_os = "linux")]
    let presentation = pending.clone();
    let control_target = target.clone();
    let events = thread::Builder::new()
        .name(format!("{label}-controls"))
        .spawn(move || {
            let mut out = BufWriter::new(input);
            for () in reader {
                // Filtered views have already sent their initial commands.
                loop {
                    if let Some(command) = pending.take_form(&control_target) {
                        if mellow_surface::write_forms(out.get_mut(), None, command).is_err() {
                            return;
                        }
                        continue;
                    }
                    let Some(command) = pending
                        .pop()
                        .or_else(|| pending.scheme.change().map(Control::ColorScheme))
                    else {
                        break;
                    };
                    #[cfg(target_os = "linux")]
                    if native
                        && matches!(command, Control::Input(Input::Resize(_)))
                        && let Some(ticket) = pending.resize_ticket()
                    {
                        if command.write_gecko_resize(ticket, &mut out).is_err() {
                            return;
                        }
                        continue;
                    }
                    if command.write(&mut out).is_err() || command == Control::Close {
                        return;
                    }
                }
            }
        })?;
    #[cfg(target_os = "linux")]
    let mut resizes = 0;
    while !target.stop.load(Ordering::Acquire) {
        if let Some(status) = child.try_wait()? {
            if status.code() == Some(mellow_surface::RULES_UNUSABLE) {
                target.rules.unusable.store(true, Ordering::Release);
            }
            bail!("{label} stopped ({status}).")
        }
        ensure!(
            !events.is_finished() && !frames.is_finished(),
            "The {label} host connection closed."
        );
        #[cfg(target_os = "linux")]
        if let (Some(host), Some(output)) = (&mut surface, &target.output) {
            if let Some(error) = host.error() {
                bail!(error);
            }
            host.send(Input::Resize(*output.viewport.lock().unwrap()));
            let latest = output.resizes.load(Ordering::Acquire);
            if latest != resizes {
                resizes = latest;
                host.settle();
            }
            let frozen = target.frozen.load(Ordering::Acquire);
            if frozen != host.frozen() {
                host.freeze(frozen)
            }
            if output.present.load(Ordering::Acquire)
                && !frozen
                && let Some(frame) = host.take_frame()
            {
                target.publish(Some(Surface::Pixels(frame)));
                if let Some(monitor) = &presentation.monitor {
                    monitor.published();
                }
            }
        }
        // The socket readers and renderer run independently. Only the
        // process liveness check needs a timer. Native frames, resizes and
        // shutdown all wake the supervisor immediately.
        thread::park_timeout(Duration::from_millis(200));
    }
    let deadline = Instant::now() + Duration::from_millis(600);
    while child.try_wait()?.is_none() && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(10));
    }
    drop(child);
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn input_past_the_helper_needs_the_page_that_gave_the_answer() {
        use mellow_surface::compare::{Reason, Reply};
        let id = |n| std::num::NonZeroU32::new(n).unwrap();
        let mut witness = Witness::default();
        let answer = |n| WebEvent::Compared(Reply::stopped(id(n), Reason::Control));
        let address = |same_document| WebEvent::Address {
            url: "https://example.test/".into(),
            share: true,
            same_document,
        };
        let loading = |running| WebEvent::Loading {
            running,
            back: false,
            forward: false,
        };
        witness.see(&address(false));
        assert!(!witness.holds(id(1)));
        witness.see(&answer(1));
        assert!(witness.holds(id(1)));
        // A load that comes to nothing leaves the page in place.
        witness.see(&loading(true));
        assert!(!witness.holds(id(1)));
        witness.see(&loading(false));
        assert!(witness.holds(id(1)));
        witness.see(&address(true));
        assert!(witness.holds(id(1)));
        // The same address, another document.
        witness.see(&address(false));
        assert!(!witness.holds(id(1)));
        witness.see(&answer(2));
        assert!(witness.holds(id(2)) && !witness.holds(id(3)));
        // Only what does no harm on another page goes at all.
        use mellow_surface::{Button, Step};
        let click = |down| {
            Step::Act(WebAction::Click {
                button: Button::Left,
                down,
                count: 1,
                modifiers: 0,
            })
        };
        let (point, scroll) = (Step::Motion(1., 1.), Step::Scroll(0., 9.));
        for (steps, goes) in [
            (vec![point.clone()], true),
            (vec![point.clone(), scroll], true),
            (vec![point, click(true)], false),
            (vec![click(false)], false),
            (vec![Step::Act(WebAction::Text("a".into()))], false),
        ] {
            assert_eq!(witness.allows(id(2), &steps), goes, "{steps:?}");
            assert!(!witness.allows(id(1), &steps));
        }
    }

    #[test]
    fn only_a_pane_of_a_comparison_is_told_so() {
        for linked in [true, false] {
            let mut child = Command::new("helper");
            child.env("MELLOW_LINKED", "1");
            linked_pane(&mut child, linked);
            let told = child
                .get_envs()
                .any(|(name, value)| name == "MELLOW_LINKED" && value.is_some());
            assert_eq!(told, linked);
        }
    }

    #[test]
    fn a_protected_space_never_lends_its_profile_to_a_comparison() {
        assert!(SiteData::default().for_comparison(false).is_some());
        assert!(SiteData::default().for_comparison(true).is_none());
        for protected in [true, false] {
            let mut data = SiteData::restricted(None);
            assert!(data.for_comparison(protected).is_none());
        }
    }

    #[cfg(all(feature = "windows-ladybird", any(windows, target_os = "linux")))]
    #[test]
    fn disposable_ladybird_cannot_open_another_page_or_use_the_keychain() {
        let host = Backend::LadybirdBrowser;
        let url = "https://example.test/".to_owned();
        assert!(!host.accepts(&WebEvent::Open {
            url: url.clone(),
            background: false,
        }));
        assert!(!host.accepts(&WebEvent::SignInField(std::num::NonZeroU32::new(1))));
        assert!(!host.accepts(&WebEvent::Selection("clipboard".into())));
        assert!(host.accepts(&WebEvent::Address {
            url,
            share: false,
            same_document: false,
        }));
    }

    #[test]
    fn only_dedicated_mac_checks_can_use_a_temporary_keychain() {
        let fixture = |args: &[&str]| mac_fixture(&args.iter().map(Into::into).collect::<Vec<_>>());
        assert!(fixture(&["--check-engines"]));
        assert!(fixture(&["--check-renderers"]));
        assert!(fixture(&[
            "--check-webkit-comparison",
            "Chromium,WebKit",
            "100"
        ]));
        assert!(!fixture(&[]));
        assert!(!fixture(&["--profile", "--check-engines"]));
        assert!(!fixture(&["--check-engines", "--profile", "personal"]));
        assert!(!fixture(&["--compare-guide", "Chromium,Ladybird", "100"]));
    }
    #[test]
    fn only_a_live_view_wakes_its_own_window() {
        #[derive(Default)]
        struct Pulse(AtomicBool);
        impl std::task::Wake for Pulse {
            fn wake(self: Arc<Self>) {
                self.0.store(true, Ordering::Release);
            }
        }
        let state = State::default();
        let pulse = Arc::new(Pulse::default());
        let wake = std::task::Waker::from(pulse.clone());
        assert!(state.wake_on_output(&wake));
        assert!(state.wake_on_output(&wake));
        assert!(!state.wake_on_output(std::task::Waker::noop()));
        state.publish(None);
        assert!(pulse.0.swap(false, Ordering::Acquire));
        assert!(state.enqueue(WebEvent::Edited));
        assert!(state.enqueue(WebEvent::RulesApplied(7)));
        assert!(pulse.0.swap(false, Ordering::Acquire));
        assert_eq!(
            *state.events.lock().unwrap(),
            [WebEvent::Edited, WebEvent::RulesApplied(7)]
        );
        state.discard();
        state.publish(None);
        assert!(state.enqueue(WebEvent::Edited));
        assert!(!pulse.0.load(Ordering::Acquire));
    }

    #[test]
    fn only_the_last_visible_reading_order_can_wait_in_the_queue() {
        let state = State::default();
        let snapshot = |generation| {
            WebEvent::Accessibility(mellow_surface::PageSemantics {
                generation,
                nodes: vec![],
                truncated: false,
            })
        };
        assert!(state.enqueue(snapshot(1)));
        assert!(state.enqueue(WebEvent::Edited));
        for n in 2..=900 {
            assert!(state.enqueue(snapshot(n)));
        }
        assert_eq!(
            *state.events.lock().unwrap(),
            vec![WebEvent::Edited, snapshot(900)]
        );
        state.set_frozen(true);
        assert!(state.enqueue(snapshot(901)));
        assert_eq!(*state.events.lock().unwrap(), vec![WebEvent::Edited]);
        state.set_frozen(false);
        assert!(state.enqueue(snapshot(902)));
        assert!(state.enqueue(WebEvent::Address {
            url: "https://example.org".into(),
            share: true,
            same_document: false
        }));
        assert!(matches!(
            state.events.lock().unwrap().as_slice(),
            [WebEvent::Edited, WebEvent::Address { .. }]
        ));
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn only_the_last_queued_resize_requests_a_paint_receipt() {
        let q = Pending {
            monitor: Some(gecko::Monitor::new(true)),
            ..Pending::default()
        };
        let resize = |w| Control::Input(Input::Resize(Size::new(w, 500)));
        q.monitor.as_ref().unwrap().changed();
        q.push(resize(720));
        q.push(resize(721));
        q.push(Control::Web(WebAction::Back));
        q.push(resize(900));
        assert_eq!(q.pop(), Some(resize(721)));
        assert!(q.resize_ticket().is_none());
        assert_eq!(q.pop(), Some(Control::Web(WebAction::Back)));
        assert_eq!(q.pop(), Some(resize(900)));
        let ticket = q.resize_ticket().unwrap();
        q.push(resize(900));
        q.pop();
        assert_ne!(ticket, q.resize_ticket().unwrap());
    }

    #[test]
    fn pointer_floods_preserve_click_locations() {
        let q = Pending::default();
        for n in 0..15_000 {
            assert!(q.push(Control::Input(Input::Motion(n as f64, 3.))));
            if n == 9000 {
                assert!(q.push(Control::Input(Input::Button(1, true))))
            }
        }
        assert_eq!(q.pop(), Some(Control::Input(Input::Motion(9000., 3.))));
        assert_eq!(q.pop(), Some(Control::Input(Input::Button(1, true))));
        assert_eq!(q.pop(), Some(Control::Input(Input::Motion(14999., 3.))));
        assert_eq!(q.pop(), None);
    }
    #[test]
    fn bounded_queue_always_allows_shutdown() {
        let q = Pending::default();
        for _ in 0..256 {
            assert!(q.push(Control::Web(WebAction::Back)))
        }
        assert!(!q.push(Control::Web(WebAction::Forward)));
        assert!(q.push(Control::Close));
        assert_eq!(q.pop(), Some(Control::Close));
        assert_eq!(q.pop(), None);
    }
}

#[cfg(test)]
mod tools {
    use super::*;
    #[test]
    #[ignore = "Run via scripts/desktop-lab.sh with the sandboxed CEF helper"]
    fn chromium_temporary_components() -> Result<()> {
        let binary = PathBuf::from(std::env::var("MELLOW_CEF_OSR")?);
        for saved in [false, true] {
            let home = TemporaryHome::new("CEF")?;
            let mut cmd = command(&binary, home.path(), None, true, false);
            cmd.env("MELLOW_PROFILE", "1");
            if saved {
                cmd.env("MELLOW_SITES", home.path());
            }
            // EOF before the first Open initializes and flushes Chromium
            // local state without navigating or waiting for the update timer.
            assert!(
                !cmd.get_args()
                    .any(|arg| arg == "--disable-component-update")
            );
            let output = cmd.stdin(Stdio::null()).output()?;
            assert!(output.status.success(), "{output:?}");
            let state: serde_json::Value =
                serde_json::from_slice(&std::fs::read(home.path().join("Local State"))?)?;
            let enabled = state["component_updates"]["component_updates_enabled"].as_bool();
            if saved {
                assert_ne!(enabled, Some(false));
            } else {
                assert_eq!(enabled, Some(false));
            }
        }
        Ok(())
    }

    #[test]
    fn tools_require_an_explicit_capability_on_an_ordinary_tab() {
        for backend in [
            Backend::Probe { filtering: true },
            Backend::Gecko { inspector: false },
            Backend::Chromium {
                filtering: true,
                inspector: false,
                linked: false,
            },
        ] {
            assert!(!backend.inspectable());
        }
        assert!(
            Backend::Chromium {
                filtering: true,
                inspector: true,
                linked: false,
            }
            .inspectable()
        );
        assert!(Backend::Gecko { inspector: true }.inspectable());
        let dir = tempfile::tempdir().unwrap();
        for probe in [None, Some("http://127.0.0.1:1234/case/index")] {
            let cmd = command(
                &dir.path().join("mellowcef"),
                dir.path(),
                probe,
                true,
                probe.is_some(),
            );
            for (name, value) in cmd.get_envs() {
                if name == "MELLOW_INSPECTABLE"
                    || name == "WAYLAND_DISPLAY"
                    || name == "DISPLAY"
                    || name == "DBUS_SESSION_BUS_ADDRESS"
                {
                    assert!(value.is_none());
                }
            }
            assert!(cmd.get_args().any(|arg| arg == "--disable-gpu"));
            assert!(
                !cmd.get_args()
                    .any(|arg| arg.to_string_lossy().contains("remote-debugging"))
            );
        }
    }
}
