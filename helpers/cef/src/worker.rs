//! CEF owns the UI thread in this process. Only this process links the runtime.
//! Probe sessions are origin-pinned. A web session has a separate launch path.
use anyhow::{Context, Result, ensure};
use cef::*;
use mellow_surface::Incoming::{self, Ordinary};
use mellow_surface::{
    Control, Frame as Pixels, Input, Size as Viewport, WebAction, WebEvent, web_resource, web_url,
};
use std::{
    env, io,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicI32, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};
use url::Url;

#[path = "accessibility.rs"]
mod accessibility;
#[path = "bridge.rs"]
mod bridge;
#[path = "capture.rs"]
mod capture;
#[path = "compare.rs"]
mod compare;
#[path = "composition.rs"]
mod composition;
#[path = "devtools.rs"]
mod devtools;
#[path = "dialog.rs"]
mod dialog;
#[path = "display.rs"]
mod display;
#[path = "documents.rs"]
mod documents;
#[path = "download.rs"]
mod download;
#[path = "edits.rs"]
mod edits;
#[path = "files.rs"]
mod files;
#[path = "filter.rs"]
mod filter;
#[path = "forms.rs"]
mod forms;
#[cfg(target_os = "linux")]
#[path = "graphics.rs"]
mod graphics;
#[cfg(target_os = "windows")]
#[path = "direct3d.rs"]
mod graphics;
#[path = "input.rs"]
mod input;
#[path = "inspector.rs"]
mod inspector;
#[path = "navigation.rs"]
mod navigation;
#[path = "output.rs"]
mod output;
#[path = "popup.rs"]
mod popup;
#[path = "profile.rs"]
mod profile;
#[path = "pump.rs"]
mod pump;
#[path = "rules.rs"]
mod rules;
#[path = "save.rs"]
mod save;
#[path = "saved.rs"]
mod saved;
#[path = "scheme.rs"]
mod scheme;
#[path = "sign_in.rs"]
mod sign_in;
#[path = "view.rs"]
mod view;

struct State {
    size: Mutex<Viewport>,
    popup: Mutex<popup::Popup>,
    dialogs: Mutex<dialog::Inbox>,
    files: Mutex<files::Inbox>,
    capture: Mutex<capture::Inbox>,
    downloads: Mutex<download::Inbox>,
    output: Arc<output::Output>,
    closed: AtomicBool,
    failed: AtomicBool,
    origin: url::Origin,
    filtering: AtomicBool,
    once: bool,
    started: AtomicBool,
    filters: Mutex<filter::Filtering>,
    web: bool,
    ime: Mutex<composition::Ime>,
    field: Mutex<sign_in::Field>,
    forms: Mutex<forms::Session>,
    // OSR selection notifications carry no document or field identity.
    // Once a private fill or a watch for submissions starts, even a later history restore or a focus
    // change cannot make these unlabelled notifications safe to forward.
    private_selection: AtomicBool,
    selection_revision: AtomicI32,
    reader: Mutex<accessibility::Tree>,
    navigation: Mutex<navigation::Navigation>,
    tools: Option<inspector::Instance>,
    /// Shared with the tools that are docked below this page.
    dock: Arc<inspector::Joined>,
    bootstrap: inspector::Bootstrap,
    favicon: Mutex<Option<(String, String)>>,
}

impl State {
    fn new(
        size: Viewport,
        output: Arc<output::Output>,
        origin: url::Origin,
        web: bool,
        filtering: bool,
    ) -> Self {
        Self {
            size: Mutex::new(size),
            popup: Mutex::default(),
            dialogs: Mutex::default(),
            files: Mutex::default(),
            capture: Mutex::default(),
            downloads: Mutex::default(),
            output,
            web,
            ime: Mutex::default(),
            field: Mutex::default(),
            forms: Mutex::default(),
            private_selection: AtomicBool::new(false),
            selection_revision: AtomicI32::new(0),
            reader: Mutex::default(),
            navigation: Mutex::default(),
            tools: None,
            dock: Arc::default(),
            bootstrap: Default::default(),
            favicon: Mutex::new(None),
            closed: AtomicBool::new(false),
            failed: AtomicBool::new(false),
            origin,
            filtering: AtomicBool::new(filtering),
            once: web && env::var("MELLOW_UNFILTERED_ONCE").as_deref() == Ok("1"),
            started: AtomicBool::new(false),
            filters: Mutex::default(),
        }
    }

    fn resize(&self, host: &BrowserHost, size: Viewport) {
        *self.popup.lock().unwrap() = Default::default();
        let previous = std::mem::replace(&mut *self.size.lock().unwrap(), size);
        if previous.factor() != size.factor() {
            host.notify_screen_info_changed();
        }
        host.was_resized();
    }

    fn install(&self, policy: rules::Snapshot) {
        let generation = policy.generation;
        self.filters.lock().unwrap().install(policy);
        self.emit(WebEvent::RulesApplied(generation));
    }

    fn filtering(&self) -> bool {
        self.filtering.load(Ordering::Acquire)
    }
    fn emit(&self, event: WebEvent) {
        if self.tools.is_none() && self.web && !self.output.event(event) {
            self.failed.store(true, Ordering::Release);
        }
    }
    fn open(&self, target: Option<&CefString>, disposition: WindowOpenDisposition, gesture: i32) {
        if !self.once
            && gesture != 0
            && let Some(url) = target
            && self.popup(&url.to_string())
        {
            self.emit(WebEvent::Open {
                url: url.to_string(),
                background: disposition == WindowOpenDisposition::NEW_BACKGROUND_TAB,
            });
        }
    }
    fn allowed(&self, raw: &str, main: bool) -> bool {
        if self.tools.is_some() {
            return inspector::allowed(raw, main);
        }
        if self.web {
            return web_resource(raw, main, false);
        }
        Url::parse(raw).is_ok_and(|url| {
            url.origin() == self.origin && !(self.filtering() && url.path().starts_with("/ads/"))
        })
    }
}

impl State {
    /// The part of the view that this browser draws. Docked tools take
    /// their rows from the page.
    fn area(&self) -> Viewport {
        let size = *self.size.lock().unwrap();
        match self.tools {
            Some(_) => size,
            None => self.dock.page_size(size),
        }
    }

    fn accepts(&self, width: i32, height: i32) -> bool {
        let size = Viewport::new(width as u32, height as u32);
        size.pair() == (width, height) && self.area().accepts(size)
    }

    fn paint(
        &self,
        browser: Option<&mut Browser>,
        kind: PaintElementType,
        width: i32,
        height: i32,
        bytes: std::borrow::Cow<'_, [u8]>,
    ) {
        if kind == PaintElementType::POPUP {
            let changed = self.popup.lock().unwrap().update(width as usize, &bytes);
            if changed && let Some(host) = browser.and_then(|b| b.host()) {
                host.invalidate(PaintElementType::VIEW);
            }
        } else if kind == PaintElementType::VIEW && self.accepts(width, height) {
            let mut pixels = bytes.into_owned();
            self.popup.lock().unwrap().draw(width as usize, &mut pixels);
            let frame = Pixels {
                size: Viewport::new(width as u32, height as u32),
                pixels,
            };
            let frame = match &self.tools {
                Some(tools) => self.dock.tools(tools.id(), frame),
                None => Some(self.dock.page(frame)),
            };
            if let Some(frame) = frame {
                self.output.frame(frame);
            }
        }
    }

    #[cfg(any(target_os = "linux", target_os = "windows"))]
    fn accelerated(
        &self,
        browser: Option<&mut Browser>,
        kind: PaintElementType,
        info: &AcceleratedPaintInfo,
    ) {
        let size = &info.extra.coded_size;
        if kind == PaintElementType::VIEW && !self.accepts(size.width, size.height) {
            return;
        }
        // Select menus arrive as second surfaces. While one is visible
        // use the existing clipped, premultiplied software composition path.
        // Docked tools are joined to the page the same way.
        let export = kind == PaintElementType::VIEW
            && !self.popup.lock().unwrap().visible()
            && self.dock.extent() == 0;
        let extent = export.then(|| Viewport::new(size.width as u32, size.height as u32));
        #[cfg(target_os = "linux")]
        let frame = graphics::capture(info, extent);
        #[cfg(target_os = "windows")]
        let frame = self.output.graphics.capture(info, extent);
        match frame {
            Ok(graphics::Capture::Texture(frame)) => {
                self.output.present(mellow_surface::Surface::Texture(frame))
            }
            Ok(graphics::Capture::Bytes(bytes)) => self.paint(
                browser,
                kind,
                size.width,
                size.height,
                std::borrow::Cow::Owned(bytes),
            ),
            Err(e) => {
                eprintln!("Cannot import Chromium graphics. {e}");
                self.failed.store(true, Ordering::Release);
            }
        }
    }
}

wrap_render_handler! {
    struct Painter {
        state: Arc<State>,
    }
    impl RenderHandler {
        fn accessibility_handler(&self) -> Option<AccessibilityHandler> {
            (self.state.web && self.state.tools.is_none()).then(|| accessibility::handler(self.state.clone()))
        }
        fn view_rect(&self, _browser: Option<&mut Browser>, rect: Option<&mut Rect>) {
            if let Some(rect) = rect {
                let (width, height) = self.state.area().pair();
                *rect = Rect {
                    x: 0,
                    y: 0,
                    width,
                    height,
                };
            }
        }
        fn screen_info(&self,_browser:Option<&mut Browser>,screen_info:Option<&mut ScreenInfo>) -> i32 {
            let Some(info) = screen_info else { return 0 };
            let view=self.state.area();
            let (width,height)=view.pair();
            info.device_scale_factor=view.factor();
            info.depth=32;
            info.depth_per_component=8;
            info.rect=Rect { x:0, y:0, width, height };
            info.available_rect=info.rect.clone();
            1
        }
        fn on_ime_composition_range_changed(
            &self,
            _browser: Option<&mut Browser>,
            _range: Option<&Range>,
            bounds: Option<&[Rect]>,
        ) {
            self.state.composition_bounds(bounds);
        }
        fn on_text_selection_changed(
            &self,
            _browser: Option<&mut Browser>,
            text: Option<&CefString>,
            _range: Option<&Range>,
        ) {
            if self.state.private_selection.load(Ordering::Acquire) {
                self.state.emit(WebEvent::Selection(String::new()));
                let rev = self.state.selection_revision.fetch_add(1, Ordering::Relaxed).wrapping_add(1);
                if _range.is_some_and(|r| r.from != r.to)
                    && let Some(frame) = _browser.and_then(|b| b.focused_frame())
                    && let Some(mut request) = process_message_create(Some(&CefString::from(edits::focus::SELECTION)))
                    && let Some(args) = request.argument_list()
                    && args.set_int(0, rev) == 1
                {
                    frame.send_process_message(ProcessId::RENDERER, Some(&mut request));
                }
                return;
            }
            let text = text
                .map(ToString::to_string)
                .filter(|s| s.len() <= mellow_surface::MAX_TEXT)
                .unwrap_or_default();
            self.state.emit(WebEvent::Selection(text));
        }
        fn on_popup_show(&self, browser: Option<&mut Browser>, show:i32) {
            if show==0 {
                *self.state.popup.lock().unwrap()=Default::default();
                if let Some(host)=browser.and_then(|b|b.host()) {host.invalidate(PaintElementType::VIEW);}
            }
        }
        fn on_popup_size(&self,_browser:Option<&mut Browser>,rect:Option<&Rect>) {
            if let Some(rect)=rect {
                let scale=self.state.size.lock().unwrap().factor();
                self.state.popup.lock().unwrap().place(rect.x,rect.y,scale);
            }
        }
        fn on_accelerated_paint(
            &self,
            browser: Option<&mut Browser>,
            kind: PaintElementType,
            _dirty: Option<&[Rect]>,
            info: Option<&AcceleratedPaintInfo>,
        ) {
            #[cfg(any(target_os = "linux", target_os = "windows"))]
            if let Some(info) = info {
                self.state.accelerated(browser, kind, info);
            }
            #[cfg(not(any(target_os = "linux", target_os = "windows")))]
            let _ = (browser, kind, info);
        }
        fn on_paint(
            &self,
            browser: Option<&mut Browser>,
            kind: PaintElementType,
            _dirty: Option<&[Rect]>,
            buffer: *const u8,
            width: i32,
            height: i32,
        ) {
            if buffer.is_null() || !(1..=4096).contains(&width) || !(1..=2560).contains(&height) {
                return;
            }
            // SAFETY: CEF provides a full BGRA buffer valid for this callback
            // only. Both extents are bounded above before computing its length.
            let bytes=unsafe {std::slice::from_raw_parts(buffer,(width*height*4) as usize)};
            self.state.paint(browser, kind, width, height, std::borrow::Cow::Borrowed(bytes));
        }
    }
}

wrap_resource_request_handler! {
    struct Filter {
        state: Arc<State>,
        origin: String,
        replacement:filter::Replacement,
    }
    impl ResourceRequestHandler {
        fn on_before_resource_load(
            &self,
            _browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            request: Option<&mut Request>,
            _callback: Option<&mut Callback>,
        ) -> ReturnValue {
            use mellow_blocking::Verdict;
            let Some(request)=request else{return ReturnValue::CANCEL};
            let url=CefString::from(&request.url()).to_string();
            if _browser.is_none() && _frame.is_none() && request.resource_type()==ResourceType::MAIN_FRAME
                && request.post_data().is_none()
                && self.state.bootstrap.consume(&url, &self.origin, &CefString::from(&request.method()).to_string()) {
                return ReturnValue::CONTINUE;
            }
            match self.state.check(request,&url,&self.origin){
                Verdict::Allow=>{},
                // CANCEL returns ERR_ABORTED. Blink retries an aborted preload
                // when the parser reaches it, with a different request ID.
                // A local ERR_BLOCKED_BY_CLIENT completes the preload and
                // gives XHR a network error without merging distinct requests.
                Verdict::Block if matches!(request.resource_type(),
                    ResourceType::XHR | ResourceType::SCRIPT | ResourceType::IMAGE
                    | ResourceType::STYLESHEET | ResourceType::FONT_RESOURCE
                )=>{
                    *self.replacement.lock().unwrap()=Some((String::new(),Vec::new()));
                }
                Verdict::Block | Verdict::Stop=>return ReturnValue::CANCEL,
                Verdict::Rewrite(next)=>{
                    if !web_url(&next){return ReturnValue::CANCEL}
                    request.set_url(Some(&CefString::from(next.as_str())));
                }
                Verdict::Replace{mime,body}=>*self.replacement.lock().unwrap()=Some((mime,body)),
            }
            documents::hold(&self.state,_browser,_callback,request)
        }
        fn resource_handler(&self,_browser:Option<&mut Browser>,_frame:Option<&mut Frame>,_request:Option<&mut Request>)->Option<ResourceHandler>{
            filter::replacement(&self.replacement,_request.as_deref())
        }
        fn on_resource_response(&self,_browser:Option<&mut Browser>,_frame:Option<&mut Frame>,request:Option<&mut Request>,response:Option<&mut Response>)->i32{
            if let Some(request)=request && request.resource_type()==ResourceType::MAIN_FRAME
                && response.is_some_and(|r|!matches!(r.status(),204|205|301|302|303|307|308)){
                self.state.filters.lock().unwrap().response(request);
            }
            0
        }
        fn on_protocol_execution(
            &self,
            _browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            _request: Option<&mut Request>,
            allow: Option<&mut i32>,
        ) {
            if let Some(allow) = allow {
                *allow = 0;
            }
        }
        // CEF 158 re-enters on_before_resource_load for each redirect target.
        // Checking the Location here too would double count a blocked target.
    }
}

// Service workers can start requests without a Browser or Frame. CEF dispatches
// those through the request context, outside the per-browser handler.
wrap_request_context_handler! {
    struct ContextRequests {
        state: Arc<State>,
    }
    impl RequestContextHandler {
        fn resource_request_handler(
            &self,
            _browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            _request: Option<&mut Request>,
            _navigation: i32,
            _download: i32,
            origin: Option<&CefString>,
            _disable: Option<&mut i32>,
        ) -> Option<ResourceRequestHandler> {
            Some(Filter::new(self.state.clone(),origin.map(ToString::to_string).unwrap_or_default(),Arc::default()))
        }
    }
}

wrap_request_handler! {
    struct Requests {
        state: Arc<State>,
    }
    impl RequestHandler {
        fn on_before_browse(
            &self,
            _browser: Option<&mut Browser>,
            frame: Option<&mut Frame>,
            request: Option<&mut Request>,
            _gesture: i32,
            redirect: i32,
        ) -> i32 {
            let Some(request) = request else { return 1 };
            let main = frame.is_none_or(|f| f.is_main() != 0);
            let url = CefString::from(&request.url()).to_string();
            if main && self.state.once && self.state.started.swap(true,Ordering::AcqRel) {
                self.state.emit(WebEvent::Refused);
                return 1
            }
            if !self.state.allowed(&url, main) {
                if main {
                    self.state.emit(WebEvent::Refused);
                }
                return 1;
            }
            if main && self.state.web {
                self.state.reset_dialog();
                self.state.reset_files();
                self.state.cancel_capture();
                let get = CefString::from(&request.method()).to_string() == "GET"
                    && request.post_data().is_none();
                self.state.selection_revision.fetch_add(1, Ordering::Relaxed);
                self.state.forms.lock().unwrap().leaving();
                self.state.navigation.lock().unwrap().request(url, get, redirect != 0, request.transition_type());
            }
            0
        }
        fn on_open_urlfrom_tab(
            &self,
            _browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            url: Option<&CefString>,
            disposition: WindowOpenDisposition,
            gesture: i32,
        ) -> i32 {
            self.state.open(url, disposition, gesture);
            1
        }
        fn on_certificate_error(
            &self,
            _browser: Option<&mut Browser>,
            _error: Errorcode,
            _url: Option<&CefString>,
            _ssl: Option<&mut Sslinfo>,
            _callback: Option<&mut Callback>,
        ) -> i32 {
            0
        }
        fn on_render_process_terminated(
            &self,
            browser: Option<&mut Browser>,
            _status: TerminationStatus,
            _error_code: i32,
            _error: Option<&CefString>,
        ) {
            if let Some(host) = browser.and_then(|browser| browser.host()) {
                host.close_browser(1);
            }
        }
        fn resource_request_handler(
            &self,
            _browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            _request: Option<&mut Request>,
            _navigation: i32,
            _download: i32,
            origin: Option<&CefString>,
            _disable: Option<&mut i32>,
        ) -> Option<ResourceRequestHandler> {
            Some(Filter::new(self.state.clone(),origin.map(ToString::to_string).unwrap_or_default(),Arc::default()))
        }
    }
}

wrap_load_handler! {
    struct Loads {
        state: Arc<State>,
    }
    impl LoadHandler {
        fn on_load_start(
            &self,
            _browser: Option<&mut Browser>,
            frame: Option<&mut Frame>,
            transition_type: TransitionType,
        ) {
            // CEF calls this immediately before OnAddressChange only when a
            // different document commits. A cancelled request cannot change
            // the method inherited by a fragment or pushState on the old page.
            if frame.is_some_and(|f| f.is_main() == 1) {
                self.state.cancel_capture();
                self.state.ime.lock().unwrap().abandon();
                self.state.focus_field(false);
                self.state.selection_revision.fetch_add(1, Ordering::Relaxed);
                self.state.forms.lock().unwrap().committed();
                self.state.navigation.lock().unwrap().load_start(transition_type);
            }
        }
        fn on_loading_state_change(
            &self,
            _browser: Option<&mut Browser>,
            running: i32,
            back: i32,
            forward: i32,
        ) {
            self.state.emit(WebEvent::Loading {
                running: running != 0,
                back: back != 0,
                forward: forward != 0,
            });
            if running != 0 {
                self.state.forms.lock().unwrap().interrupted(&self.state);
            }
        }
        fn on_load_error(
            &self,
            _browser: Option<&mut Browser>,
            frame: Option<&mut Frame>,
            error: Errorcode,
            _message: Option<&CefString>,
            url: Option<&CefString>,
        ) {
            if error != Errorcode::ABORTED
                && frame.is_some_and(|f| f.is_main() == 1)
                && let Some(url) = url
            {
                self.state.emit(WebEvent::Failure {
                    url: url.to_string(),
                    code: *error.as_ref() as i32,
                });
            }
        }
        fn on_load_end(
            &self,
            _browser: Option<&mut Browser>,
            frame: Option<&mut Frame>,
            _status: i32,
        ) {
            if !self.state.web && self.state.filtering() && let Some(frame)=frame && frame.is_main()==1 {
                let source=CefString::from("document.querySelector('.ad-banner')?.style.setProperty('display','none','important')");
                frame.execute_java_script(Some(&source),None,0);
            }
        }
    }
}

wrap_life_span_handler! {
    struct Lifecycle {
        state: Arc<State>,
    }
    impl LifeSpanHandler {
        fn on_before_popup(
            &self,
            _browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            _id: i32,
            url: Option<&CefString>,
            _name: Option<&CefString>,
            disposition: WindowOpenDisposition,
            gesture: i32,
            _features: Option<&PopupFeatures>,
            _info: Option<&mut WindowInfo>,
            _client: Option<&mut Option<Client>>,
            _settings: Option<&mut BrowserSettings>,
            _extra: Option<&mut Option<DictionaryValue>>,
            _blocked: Option<&mut i32>,
        ) -> i32 {
            self.state.open(url, disposition, gesture);
            1
        }
        fn on_after_created(&self, _browser:Option<&mut Browser>) {
            if let Some(tools)=&self.state.tools {
                tools.attach(&self.state.output);
            }
        }
        fn on_before_close(&self, _browser: Option<&mut Browser>) {
            if let Some(tools)=&self.state.tools {
                tools.detach(&self.state.output);
            }
            self.state.closed.store(true, Ordering::Release);
        }
    }
}

fn pulse(frame: &Frame, id: std::num::NonZeroU32, renderer: bool) {
    let name = if renderer {
        edits::RENDERER
    } else {
        edits::PULSE
    };
    if let Some(mut message) = process_message_create(Some(&CefString::from(name)))
        && let Some(args) = message.argument_list()
        && args.set_int(0, id.get() as i32) == 1
    {
        frame.send_process_message(ProcessId::RENDERER, Some(&mut message));
    }
}

wrap_client! {
    struct Page {
        state: Arc<State>,
    }
    impl Client {
        fn on_process_message_received(
            &self,
            _browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            source: ProcessId,
            message: Option<&mut ProcessMessage>,
        ) -> i32 {
            if source == ProcessId::RENDERER &&
                message.as_deref().is_some_and(|m| self.state.field_message(_frame.as_deref(), m)) {
                return 1;
            }
            if source == ProcessId::RENDERER && self.state.tools.is_none() && self.state.web
                && let Some(message) = message.as_deref().and_then(|m| save::message(_frame.as_deref(), m))
            {
                self.state.forms.lock().unwrap().private(&self.state, message);
                return 1;
            }
            if source == ProcessId::RENDERER && self.state.tools.is_none()
                && _frame.as_deref().is_some_and(|frame|frame.is_main()==1)
                && let Some(pid) = message.as_deref().and_then(|m| edits::number(m, edits::RENDERER))
            {
                self.state.emit(WebEvent::RendererProcess(pid));
                return 1;
            }
            if source == ProcessId::RENDERER && self.state.tools.is_none()
                && self.state.private_selection.load(Ordering::Acquire)
                && _frame.as_deref().is_some_and(|frame| frame.is_focused()==1)
                && let Some(m) = message.as_deref()
                && CefString::from(&m.name()).to_string() == edits::focus::SELECTION
                && let Some(args) = m.argument_list()
                && args.size() == 2 && args.int(0) == self.state.selection_revision.load(Ordering::Relaxed)
            {
                let text = CefString::from(&args.string(1)).to_string();
                if text.len() <= mellow_surface::MAX_TEXT {
                    self.state.emit(WebEvent::Selection(text));
                }
                return 1;
            }
            if source == ProcessId::RENDERER && self.state.tools.is_none()
                && let Some(id) = message.as_deref().and_then(|m| edits::number(m, edits::PULSE))
                && _frame.is_some_and(|frame|frame.is_main()==1)
            {
                self.state.emit(WebEvent::Pulse(id));
                return 1;
            }
            if source == ProcessId::RENDERER && let Some(message) = message {
                match CefString::from(&message.name()).to_string().as_str() {
                    edits::EDITED => self.state.emit(WebEvent::Edited),
                    edits::IME_BLUR => self.state.ime.lock().unwrap().abandon(),
                    edits::IME_READY => self.state.ime.lock().unwrap().ready(),
                    _ => return 0,
                }
                return 1;
            }
            0
        }
        fn render_handler(&self) -> Option<RenderHandler> {
            self.state.tools.as_ref().is_none_or(|tools| tools.docked()).then(||Painter::new(self.state.clone()))
        }
        fn input_handler(&self) -> Option<InputHandler> {
            self.state.tools.is_some().then(inspector::Keys::new)
        }
        fn command_handler(&self) -> Option<CommandHandler> {
            self.state.tools.is_some().then(inspector::Commands::new)
        }
        fn request_handler(&self) -> Option<RequestHandler> {
            Some(Requests::new(self.state.clone()))
        }
        fn load_handler(&self) -> Option<LoadHandler> {
            self.state.tools.is_none().then(||Loads::new(self.state.clone()))
        }
        fn display_handler(&self) -> Option<DisplayHandler> {
            match &self.state.tools {
                Some(tools) => tools.docked().then(|| inspector::Pointers::new(self.state.clone())),
                None => self.state.web.then(|| display::Display::new(self.state.clone())),
            }
        }
        fn find_handler(&self) -> Option<FindHandler> {
            (self.state.web && self.state.tools.is_none()).then(|| display::Find::new(self.state.clone()))
        }
        fn context_menu_handler(&self) -> Option<ContextMenuHandler> {
            match &self.state.tools {
                Some(tools) => tools.docked().then(inspector::Menus::new),
                None => self.state.web.then(|| display::Menus::new(self.state.clone())),
            }
        }
        fn download_handler(&self) -> Option<DownloadHandler> {
            Some(download::Downloads::new(self.state.clone()))
        }
        fn permission_handler(&self) -> Option<PermissionHandler> {
            Some(capture::Permissions::new(self.state.clone()))
        }
        fn dialog_handler(&self) -> Option<DialogHandler> {
            Some(files::Files::new(self.state.clone()))
        }
        fn jsdialog_handler(&self) -> Option<JsdialogHandler> {
            Some(dialog::Dialogs::new(self.state.clone()))
        }
        fn life_span_handler(&self) -> Option<LifeSpanHandler> {
            Some(Lifecycle::new(self.state.clone()))
        }
    }
}

fn chromium_version() -> String {
    #[cfg(not(target_os = "macos"))]
    let [major, minor, build, patch] = {
        unsafe extern "C" {
            fn cef_version_info(entry: std::ffi::c_int) -> std::ffi::c_int;
        }
        // SAFETY: libcef is loaded and execute_process has returned. This
        // exported version query needs no browser context. Indices 4 to 7
        // are the runtime Chromium version in cef_version_info.h.
        [4, 5, 6, 7].map(|index| unsafe { cef_version_info(index) })
    };
    // The macOS library loader binds the API table dynamically. Its bundle
    // ships with the matching framework from the pinned SDK.
    #[cfg(target_os = "macos")]
    let [major, minor, build, patch] = [
        sys::CHROME_VERSION_MAJOR,
        sys::CHROME_VERSION_MINOR,
        sys::CHROME_VERSION_BUILD,
        sys::CHROME_VERSION_PATCH,
    ];
    format!("{major}.{minor}.{build}.{patch}")
}

fn run(probe: Option<String>, pump: pump::Pump) -> Result<()> {
    let (post, commands) = pump.channel();
    let output = output::Writer::start().open(None);
    thread::spawn(move || {
        let mut reader = mellow_surface::forms::Reader::new(io::stdin().lock());
        while let Ok(message) = Incoming::read(&mut reader, Control::read) {
            let done = matches!(message, Ordinary(Control::Close));
            if !post(message) || done {
                break;
            }
        }
    });
    let Ordinary(Control::Input(Input::Resize(size))) =
        commands.recv_timeout(Duration::from_secs(8))?
    else {
        anyhow::bail!("The first command must set the viewport.")
    };
    let web = probe.is_none();
    let mut gate = rules::Gate::default();
    let once = web && env::var("MELLOW_UNFILTERED_ONCE").as_deref() == Ok("1");
    let policy = if web && !once {
        let Ok(Ordinary(Control::Rules(update))) = commands.recv_timeout(Duration::from_secs(8))
        else {
            return Err(rules::Unusable.into());
        };
        Some(gate.update(update)?)
    } else {
        None
    };
    let page = if let Some(page) = probe {
        page
    } else {
        let Ordinary(Control::Web(WebAction::Load(url))) =
            commands.recv_timeout(Duration::from_secs(8))?
        else {
            anyhow::bail!("The web session needs a starting address.")
        };
        ensure!(web_url(&url), "This web address cannot open here.");
        url
    };
    let filtering = !once && env::var("MELLOW_FILTER").as_deref() == Ok("1");
    let linked = !once && env::var("MELLOW_LINKED").as_deref() == Ok("1");
    let mut view = view::View::new(size, page, output, web, filtering, None, linked, policy)?;
    while !view.closed() {
        let turn = pump.begin();
        if !pump::run() {
            break;
        }
        view.tick();
        match pump.wait(&commands, turn) {
            Ok(Ordinary(Control::Close)) | Err(mpsc::RecvTimeoutError::Disconnected) => break,
            Ok(Ordinary(Control::Rules(update))) if web && !once => {
                view.state.install(gate.update(update)?)
            }
            Ok(Ordinary(command)) => view.dispatch(command),
            Ok(Incoming::Forms(None, command)) => view.form(command),
            Ok(Incoming::Forms(Some(_), _)) => break,
            Err(mpsc::RecvTimeoutError::Timeout) => {}
        }
    }
    view.close();
    let deadline = Instant::now() + Duration::from_secs(2);
    while !view.closed() && Instant::now() < deadline {
        pump::run();
        thread::sleep(Duration::from_millis(2));
    }
    Ok(())
}

pub fn start(args: &MainArgs, sandbox: *mut u8) -> Result<i32> {
    let _ = api_hash(sys::CEF_API_VERSION_LAST, 0);
    let mut observer = edits::Observer::new(None);
    let code = execute_process(Some(args), Some(&mut observer), sandbox);
    if code >= 0 {
        return Ok(code);
    }
    let probe = if env::var("MELLOW_MODE").as_deref()
        == Ok(std::hint::black_box(mellow_surface::WEB_PROTOCOL))
    {
        None
    } else {
        let page = env::var("MELLOW_PROBE")?;
        mellow_surface::validate(&page)?;
        Some(page)
    };
    let dir = env::var("MELLOW_HOST_HOME")?;
    let profiled = probe.is_none() && env::var("MELLOW_PROFILE").as_deref() == Ok("1");
    if env::var_os("MELLOW_UNFILTERED_ONCE").is_some() {
        ensure!(
            !profiled
                && ["MELLOW_INSPECTABLE", "MELLOW_SITES", "MELLOW_LINKED"]
                    .iter()
                    .all(|key| env::var_os(key).is_none()),
            rules::Unusable
        );
    }
    let store = if profiled {
        env::var_os("MELLOW_SITES")
            .map(|path| {
                let path = std::path::PathBuf::from(path);
                ensure!(
                    path.is_absolute() && path.is_dir(),
                    "Site data folder is unavailable."
                );
                path.into_os_string()
                    .into_string()
                    .map_err(|_| anyhow::anyhow!("Invalid site data path."))
            })
            .transpose()?
    } else {
        None
    };
    let transient = store.is_none();
    let root = store.as_deref().unwrap_or(&dir);
    profile::check_path(root)?;
    if !transient {
        match saved::admit(std::path::Path::new(root), &chromium_version()) {
            Ok(true) => {}
            Ok(false) => return Ok(mellow_surface::CHROMIUM_PROFILE_NEWER),
            Err(_) => return Ok(mellow_surface::CHROMIUM_PROFILE_UNVERIFIED),
        }
    }
    // Never leave a debug log next to the executable. Chromium's fatal
    // diagnostics and any probe messages belong to this temporary profile.
    let log_file = std::path::Path::new(&dir).join("chromium.log");
    let pump = pump::Pump::new();
    observer = edits::Observer::new(Some(pump.callback()));
    let settings = Settings {
        external_message_pump: 1,
        log_file: CefString::from(log_file.to_string_lossy().as_ref()),
        root_cache_path: CefString::from(root),
        // Use the default profile in this exclusive root. Keep cookies
        // without an expiry time session-only on both storage modes.
        cache_path: CefString::from(store.as_deref().unwrap_or_default()),
        windowless_rendering_enabled: 1,
        #[cfg(target_os = "macos")]
        main_bundle_path: CefString::from(crate::mac::bundle()?.as_str()),
        log_severity: if probe.is_some() {
            LogSeverity::ERROR
        } else {
            LogSeverity::DISABLE
        },
        ..Default::default()
    };
    ensure!(
        initialize(Some(args), Some(&settings), Some(&mut observer), sandbox) == 1,
        "CEF initialization failed."
    );
    // The external pump never enters NSApplication::run, which does this.
    #[cfg(target_os = "macos")]
    crate::mac::launched();
    let result = (|| {
        profile::check_root(root)?;
        if transient {
            profile::temporary_settings()?;
        }
        if profiled {
            profile::run(store.is_some(), pump)
        } else {
            run(probe, pump)
        }
    })();
    shutdown();
    match result {
        Err(e) if e.is::<rules::Unusable>() => Ok(mellow_surface::RULES_UNUSABLE),
        other => other.map(|_| 0),
    }
}
