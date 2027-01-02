//! Chromium's own DevTools for one page. They are drawn off screen and
//! joined with the page in the frame that the shell shows, so they dock
//! like the tools of the other engines. They get a window of their own only
//! in a helper that was started to open one. A separate client prevents
//! tool navigation and UI events from becoming page or sync events.
use super::*;
use mellow_surface::{InspectorCommand as Command, InspectorEvent as Event};

#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub(super) enum Side {
    #[default]
    Bottom,
    Left,
    Right,
}

/// The least that is left for the page, and the least that the tools take.
const LEAST: u32 = 120;
/// BGRA, until the tools have drawn.
const EMPTY: [u8; 4] = [0xf4, 0xf3, 0xf1, 0xff];
const LINE: [u8; 4] = [0xd1, 0xcd, 0xca, 0xff];

fn split(span: u32, wanted: Option<u32>) -> Option<u32> {
    (span >= 2 * LEAST).then(|| wanted.unwrap_or(span * 2 / 5).clamp(LEAST, span - LEAST))
}

impl Side {
    fn span(self, full: Viewport) -> u32 {
        if self == Self::Bottom {
            full.height()
        } else {
            full.width()
        }
    }

    fn part(self, full: Viewport, extent: u32) -> Viewport {
        match self {
            Self::Bottom => Viewport::new(full.width(), extent),
            Self::Left | Self::Right => Viewport::new(extent, full.height()),
        }
        .scaled(full.factor())
    }

    fn axis(self, x: f64, y: f64) -> f64 {
        if self == Self::Bottom { y } else { x }
    }
}

struct Picture {
    width: usize,
    pixels: Vec<u8>,
}
impl Picture {
    fn new(frame: Pixels) -> Self {
        Self {
            width: frame.size.width() as usize,
            pixels: frame.pixels,
        }
    }
    fn rows(&self) -> usize {
        self.pixels.len() / (self.width * 4)
    }
    fn draw(&self, stride: usize, rect: [usize; 4], target: &mut [u8]) {
        let [left, top, width, height] = rect;
        let copy = self.width.min(width) * 4;
        let from = self.pixels.chunks_exact(self.width * 4);
        let to = target.chunks_exact_mut(stride * 4).skip(top).take(height);
        for (from, to) in from.zip(to) {
            to[left * 4..left * 4 + copy].copy_from_slice(&from[..copy]);
        }
    }
}

#[derive(Default)]
struct Layout {
    /// The tools that may draw here.
    id: u32,
    full: Option<Viewport>,
    extent: u32,
    side: Side,
    /// A full-screen page hides the tools but keeps them.
    covered: bool,
    page: Option<Picture>,
    tools: Option<Picture>,
}
impl Layout {
    fn join(&self, full: Viewport) -> Pixels {
        let size = full.pixels();
        let (width, height) = (size.width() as usize, size.height() as usize);
        let wanted = self.side.span(self.side.part(full, self.extent).pixels()) as usize;
        // CEF rounds a fractional dimension either way.
        let span = |picture: &Picture| {
            if self.side == Side::Bottom {
                picture.rows()
            } else {
                picture.width
            }
        };
        let tools = self
            .tools
            .as_ref()
            .filter(|picture| span(picture).abs_diff(wanted) <= 1);
        let n = tools
            .map_or(wanted, span)
            .min(self.side.span(size) as usize);
        let line = (full.factor().ceil() as usize).min(n);
        let (page_rect, tools_rect, divider) = match self.side {
            Side::Bottom => (
                [0, 0, width, height - n],
                [0, height - n, width, n],
                [0, height - n, width, line],
            ),
            Side::Left => (
                [n, 0, width - n, height],
                [0, 0, n, height],
                [n - line, 0, line, height],
            ),
            Side::Right => (
                [0, 0, width - n, height],
                [width - n, 0, n, height],
                [width - n, 0, line, height],
            ),
        };
        let mut pixels = EMPTY.repeat(width * height);
        if let Some(page) = &self.page {
            page.draw(width, page_rect, &mut pixels);
        }
        if let Some(tools) = tools {
            tools.draw(width, tools_rect, &mut pixels);
        }
        let [x, y, w, h] = divider;
        for row in pixels
            .as_chunks_mut::<4>()
            .0
            .chunks_exact_mut(width)
            .skip(y)
            .take(h)
        {
            row[x..x + w].fill(LINE);
        }
        Pixels { size, pixels }
    }
}

/// The page and its docked tools share this: where the split is, and what
/// each drew last.
#[derive(Default)]
pub(super) struct Joined(Mutex<Layout>);
impl Joined {
    /// The width or height occupied by the tools.
    pub fn extent(&self) -> u32 {
        let layout = self.0.lock().unwrap();
        if layout.covered { 0 } else { layout.extent }
    }
    /// What is left for the page.
    pub fn page_size(&self, full: Viewport) -> Viewport {
        let layout = self.0.lock().unwrap();
        if layout.extent == 0 || layout.covered {
            return full;
        }
        let side = layout.side;
        side.part(full, side.span(full).saturating_sub(layout.extent))
    }
    pub fn cover(&self, covered: bool) {
        self.0.lock().unwrap().covered = covered;
    }
    fn covered(&self) -> bool {
        self.0.lock().unwrap().covered
    }
    fn place(&self, id: u32, full: Viewport, side: Side, extent: u32) {
        let mut layout = self.0.lock().unwrap();
        layout.id = id;
        layout.full = Some(full);
        if layout.side != side {
            layout.tools = None;
            layout.page = None;
        }
        layout.side = side;
        layout.extent = extent;
    }
    fn clear(&self) {
        let mut layout = self.0.lock().unwrap();
        *layout = Layout {
            covered: layout.covered,
            ..Default::default()
        };
    }
    /// A frame of the page becomes the frame for the shell.
    pub fn page(&self, frame: Pixels) -> Pixels {
        let mut layout = self.0.lock().unwrap();
        match layout.full {
            Some(full) if layout.extent > 0 && !layout.covered => {
                layout.page = Some(Picture::new(frame));
                layout.join(full)
            }
            _ => frame,
        }
    }
    /// A frame of the tools, unless they left or the page has to draw first.
    pub fn tools(&self, id: u32, frame: Pixels) -> Option<Pixels> {
        let mut layout = self.0.lock().unwrap();
        if layout.id != id {
            return None;
        }
        layout.tools = Some(Picture::new(frame));
        let full = layout.full?;
        (!layout.covered && layout.page.is_some()).then(|| layout.join(full))
    }
}

const BUNDLE: &str = "devtools://devtools/bundled/";
const START: &str = "devtools://devtools/bundled/devtools_app.html?remoteBase=https://chrome-devtools-frontend.appspot.com/serve_file/@";

fn entry(url: &str) -> bool {
    let Some((revision, target)) = url
        .strip_prefix(START)
        .and_then(|s| s.split_once("/&targetType="))
    else {
        return false;
    };
    revision.len() == 40
        && revision.bytes().all(|b| b.is_ascii_hexdigit())
        && matches!(target, "tab" | "tab&panel=elements")
}

pub(super) fn allowed(url: &str, main: bool) -> bool {
    if main {
        return entry(url) || url == bridge::FRONTEND;
    }
    url.starts_with(BUNDLE) || url.starts_with("data:")
}

// In CEF 158 the first DevTools document arrives at RequestContext with
// neither browser nor frame. Only the exact built-in entry point may consume
// the single permit issued just before show_dev_tools. Page policy is unchanged.
#[derive(Default)]
pub(super) struct Bootstrap(AtomicBool);
impl Bootstrap {
    fn arm(&self) {
        self.0.store(true, Ordering::Release);
    }
    fn clear(&self) {
        self.0.store(false, Ordering::Release);
    }
    pub fn consume(&self, url: &str, origin: &str, method: &str) -> bool {
        origin == "null" && method == "GET" && entry(url) && self.0.swap(false, Ordering::AcqRel)
    }
}

wrap_input_handler! {
    pub(super) struct Keys;
    impl InputHandler {
        fn on_pre_keyboard_event(&self, _browser:Option<&mut Browser>, event:Option<&KeyboardInputEvent>,
            _context:Option<&InputEventContext>, _shortcut:Option<&mut i32>)->i32 {
            // Reserve browser-wide shortcuts. Let the frontend handle editing,
            // search and debugging shortcuts, including AltGr input.
            event.is_some_and(|key| {
                key.modifiers & (4 | 128) != 0 && key.modifiers & 8 == 0
                    && matches!(key.windows_key_code, 0x4e|0x54|0x4f|0x4c)
            }) as i32
        }
        fn on_keyboard_event(&self, _browser:Option<&mut Browser>,event:Option<&KeyboardInputEvent>,
            _context:Option<&InputEventContext>)->i32 {
            event.is_some_and(|key| key.modifiers & (4|128)!=0 && key.windows_key_code!=0x57) as i32
        }
    }
}

wrap_command_handler! {
    pub(super) struct Commands {}
    impl CommandHandler {
        fn on_chrome_command(&self, _browser:Option<&mut Browser>, command:i32, _where:WindowOpenDisposition)->i32 {
            // The pinned CEF runtime maps these Chrome command IDs. Do not
            // open independent Chrome windows, tabs, files or settings.
            (!matches!(command,
                sys::IDC_CLOSE_TAB | sys::IDC_CLOSE_WINDOW | sys::IDC_CUT | sys::IDC_COPY |
                sys::IDC_PASTE | sys::IDC_ZOOM_NORMAL | sys::IDC_ZOOM_PLUS | sys::IDC_ZOOM_MINUS
            )) as i32
        }
    }
}

impl State {
    /// A place in the view, in the pixels of a zoomed page.
    fn pixel(&self, host: &BrowserHost, place: u32) -> i32 {
        (f64::from(place) / 1.2f64.powf(host.zoom_level())).round() as i32
    }
}

wrap_display_handler! {
    pub(super) struct Pointers {
        state: Arc<State>,
    }
    impl DisplayHandler {
        fn on_cursor_change(
            &self,
            _browser: Option<&mut Browser>,
            _cursor: display::CursorHandle,
            kind: CursorType,
            _custom: Option<&CursorInfo>,
        ) -> i32 {
            self.state.output.event(WebEvent::Cursor(display::pointer(kind)));
            1
        }
    }
}

wrap_context_menu_handler! {
    pub(super) struct Menus {}
    impl ContextMenuHandler {
        fn on_before_context_menu(
            &self,
            _browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            _params: Option<&mut ContextMenuParams>,
            model: Option<&mut MenuModel>,
        ) {
            // A view without a window has nowhere to show a native menu.
            if let Some(menu) = model {
                menu.clear();
            }
        }
    }
}

pub(super) struct Instance {
    id: u32,
    ready: AtomicBool,
    replacing: AtomicBool,
    docked: bool,
}

impl Instance {
    pub fn id(&self) -> u32 {
        self.id
    }
    pub fn docked(&self) -> bool {
        self.docked
    }
    pub fn attach(&self, output: &Arc<output::Output>) {
        self.ready.store(true, Ordering::Release);
        output.event(WebEvent::Inspector(self.id, Event::Ready));
    }
    pub fn detach(&self, output: &Arc<output::Output>) {
        if !self.replacing.load(Ordering::Acquire) {
            output.event(WebEvent::Inspector(self.id, Event::Closed));
        }
    }
}

struct Live {
    state: Arc<State>,
    opening: Instant,
    closing: bool,
    docked: bool,
    /// The browser of docked tools. Chromium keeps the one of a window.
    bridge: Option<bridge::Bridge>,
}
impl Live {
    fn tools(&self) -> &Instance {
        self.state.tools.as_ref().unwrap()
    }
    fn host(&self) -> Option<&BrowserHost> {
        self.bridge.as_ref().map(|bridge| &bridge.host)
    }
    fn close(&mut self, owner: &BrowserHost) {
        self.closing = true;
        match &self.bridge {
            Some(bridge) => bridge.host.close_browser(1),
            None => owner.close_dev_tools(),
        }
    }
}

struct Request {
    id: u32,
    window: bool,
    at: Option<(u32, u32)>,
}
impl Request {
    fn point(&self) -> Option<Point> {
        self.at.map(|(x, y)| Point {
            x: x as i32,
            y: y as i32,
        })
    }
}

/// Where the pointer and the keyboard of a docked view go.
#[derive(Default)]
struct Pointer {
    seat: input::Seat,
    /// Over the tools.
    over_tools: bool,
    /// The side that a pressed button started on.
    held: Option<bool>,
    /// Over the divider.
    handle: bool,
    dragging: bool,
    /// The tools have the keyboard.
    focused: bool,
}

#[derive(Default)]
pub(super) struct Dock {
    pending: Option<Request>,
    live: Option<Live>,
    frozen: bool,
    /// Only on request: Chromium's own window instead of the dock.
    window: bool,
    side: Side,
    /// Preserve the divider positions independently on the two axes.
    height: Option<u32>,
    width: Option<u32>,
    covered: bool,
    pointer: Pointer,
}

impl Dock {
    pub fn new(window: bool) -> Self {
        Self {
            window,
            ..Default::default()
        }
    }

    pub fn active(&self) -> bool {
        self.pending.is_some() || self.live.is_some()
    }

    pub fn freeze(&mut self, frozen: bool, owner: &BrowserHost, page: &State) {
        self.frozen = frozen;
        if frozen {
            self.close(owner, page);
        }
    }

    pub fn close(&mut self, owner: &BrowserHost, page: &State) {
        page.bootstrap.clear();
        self.pending = None;
        if let Some(view) = &mut self.live
            && !view.closing
        {
            view.close(owner);
        }
    }

    /// The tools are gone. The page gets its space and the keyboard back.
    fn retire(&mut self, owner: &BrowserHost, page: &State) {
        page.bootstrap.clear();
        if self.live.take().is_some_and(|view| view.docked) {
            page.dock.clear();
            owner.was_resized();
            if self.pointer.focused {
                owner.set_focus(1);
            }
        }
        self.pointer = Pointer::default();
    }

    pub fn tick(&mut self, owner: &BrowserHost, page: &State) {
        if let Some(view) = &mut self.live {
            let lost = view.bridge.as_mut().is_some_and(|bridge| !bridge.tick());
            if view.state.closed.load(Ordering::Acquire) {
                self.retire(owner, page);
            } else if lost
                || !view.tools().ready.load(Ordering::Acquire)
                    && view.opening.elapsed() > Duration::from_secs(8)
            {
                page.emit(WebEvent::Inspector(view.tools().id, Event::Unavailable));
                view.close(owner);
                self.retire(owner, page);
            } else if view.closing && view.bridge.is_none() && owner.has_dev_tools() != 0 {
                // A close can race initial window creation.
                owner.close_dev_tools();
            }
        }
        if let Some(command) = self
            .live
            .as_ref()
            .filter(|v| !v.closing)
            .and_then(|v| v.bridge.as_ref())
            .and_then(bridge::Bridge::take_command)
        {
            match command {
                bridge::Command::Close => self.close(owner, page),
                bridge::Command::Undock => {
                    // Headless Chromium has no native windows. Reopen docked
                    // there so the close button and keyboard remain available.
                    let window =
                        !cfg!(target_os = "linux") || env::var_os("WAYLAND_DISPLAY").is_some();
                    let view = self.live.as_ref().unwrap();
                    let id = view.tools().id;
                    view.tools().replacing.store(true, Ordering::Release);
                    page.emit(WebEvent::Inspector(id, Event::Focused(false)));
                    self.close(owner, page);
                    self.pending = Some(Request {
                        id,
                        window,
                        at: None,
                    });
                }
                bridge::Command::Side(side) if side != self.side => {
                    self.leave(page);
                    self.side = side;
                    let full = *page.size.lock().unwrap();
                    self.lay(
                        self.wanted().unwrap_or(side.span(full) * 2 / 5),
                        owner,
                        page,
                    );
                    // Moving between left and right can keep both sizes
                    // unchanged, so CEF need not paint either view on resize.
                    owner.invalidate(PaintElementType::VIEW);
                    if let Some(host) = self.live.as_ref().and_then(Live::host) {
                        host.invalidate(PaintElementType::VIEW);
                    }
                }
                bridge::Command::Side(_) => (),
            }
        }
        self.cover(owner, page);
        if self.live.is_none()
            && let Some(request) = self.pending.take()
        {
            self.show(request, owner, page);
        }
    }

    // Only the document owns the display in full screen. The tools keep
    // running behind it, so the debugger, console and divider all survive.
    fn cover(&mut self, owner: &BrowserHost, page: &State) {
        let covered = page.dock.covered();
        if std::mem::replace(&mut self.covered, covered) == covered {
            return;
        }
        let Some(view) = self.live.as_ref().filter(|view| view.docked) else {
            return;
        };
        owner.was_resized();
        if covered {
            let id = view.tools().id;
            let tools = view.host().cloned();
            self.leave(page);
            self.focus(false, id, owner, tools.as_ref(), page);
        }
    }

    fn wanted(&self) -> Option<u32> {
        if self.side == Side::Bottom {
            self.height
        } else {
            self.width
        }
    }

    fn show(&mut self, request: Request, owner: &BrowserHost, page: &State) {
        let full = *page.size.lock().unwrap();
        let docked = !request.window;
        let size = if docked {
            let Some(extent) = split(self.side.span(full), self.wanted()) else {
                page.emit(WebEvent::Inspector(request.id, Event::Unavailable));
                return;
            };
            page.dock.place(request.id, full, self.side, extent);
            owner.was_resized();
            self.side.part(full, extent)
        } else {
            full
        };
        let mut state = State::new(size, page.output.clone(), page.origin.clone(), true, false);
        state.tools = Some(Instance {
            id: request.id,
            ready: AtomicBool::new(false),
            replacing: AtomicBool::new(false),
            docked,
        });
        if docked {
            state.dock = page.dock.clone();
        }
        let state = Arc::new(state);
        let mut client = Page::new(state.clone());
        let mut live = Live {
            state,
            opening: Instant::now(),
            closing: false,
            docked,
            bridge: None,
        };
        if !docked {
            self.live = Some(live);
            page.bootstrap.arm();
            owner.show_dev_tools(
                Some(&WindowInfo {
                    runtime_style: RuntimeStyle::CHROME,
                    ..Default::default()
                }),
                Some(&mut client),
                Some(&BrowserSettings::default()),
                request.point().as_ref(),
            );
            return;
        }
        let info = WindowInfo {
            windowless_rendering_enabled: 1,
            runtime_style: RuntimeStyle::ALLOY,
            ..Default::default()
        };
        let settings = BrowserSettings {
            windowless_frame_rate: 60,
            background_color: 0xffff_ffff,
            ..Default::default()
        };
        // The same profile as the page, and so the same DevTools settings.
        live.bridge = browser_host_create_browser_sync(
            Some(&info),
            Some(&mut client),
            Some(&CefString::from(bridge::BLANK)),
            Some(&settings),
            None,
            owner.request_context().as_mut(),
        )
        .and_then(|browser| bridge::Bridge::new(owner, browser));
        let Some(bridge) = &live.bridge else {
            page.emit(WebEvent::Inspector(request.id, Event::Unavailable));
            page.dock.clear();
            owner.was_resized();
            return;
        };
        if let Some((x, y)) = request.at {
            bridge.inspect(page.pixel(owner, x), page.pixel(owner, y));
        }
        self.live = Some(live);
    }

    /// Fit the requested dock width or height within the view.
    fn lay(&mut self, wanted: u32, owner: &BrowserHost, page: &State) {
        let Some(view) = self.live.as_mut().filter(|view| view.docked) else {
            return;
        };
        let full = *page.size.lock().unwrap();
        let Some(extent) = split(self.side.span(full), Some(wanted)) else {
            // Too small for both. The page keeps what there is.
            view.docked = false;
            page.dock.clear();
            owner.was_resized();
            self.pointer = Pointer::default();
            self.close(owner, page);
            return;
        };
        page.dock.place(view.tools().id, full, self.side, extent);
        let size = self.side.part(full, extent);
        let before = std::mem::replace(&mut *view.state.size.lock().unwrap(), size);
        owner.was_resized();
        if let Some(tools) = view.host() {
            if before.factor() != size.factor() {
                tools.notify_screen_info_changed();
            }
            tools.was_resized();
        }
    }

    /// The view has a new size.
    pub fn resize(&mut self, owner: &BrowserHost, page: &State) {
        let extent = page.dock.0.lock().unwrap().extent;
        self.lay(extent, owner, page);
    }

    fn leave(&mut self, page: &State) {
        if std::mem::take(&mut self.pointer.handle) {
            page.output
                .event(WebEvent::Cursor(mellow_surface::Pointer::Default));
        }
        self.pointer.dragging = false;
        self.pointer.held = None;
    }

    fn focus(
        &mut self,
        over_tools: bool,
        id: u32,
        owner: &BrowserHost,
        tools: Option<&BrowserHost>,
        page: &State,
    ) {
        if std::mem::replace(&mut self.pointer.focused, over_tools) == over_tools {
            return;
        }
        if over_tools {
            page.cancel_composition(owner);
        }
        owner.set_focus(i32::from(!over_tools));
        if let Some(tools) = tools {
            tools.set_focus(i32::from(over_tools));
        }
        page.output
            .event(WebEvent::Inspector(id, Event::Focused(over_tools)));
    }

    /// Take what is meant for the docked tools or for the divider. The rest
    /// comes back for the page.
    pub fn route(
        &mut self,
        command: Control,
        owner: &BrowserHost,
        page: &State,
    ) -> Option<Control> {
        use WebAction::*;
        let Some(view) = self
            .live
            .as_ref()
            .filter(|view| view.docked && !view.closing)
        else {
            return Some(command);
        };
        let extent = page.dock.extent();
        if extent == 0 {
            return Some(command);
        }
        let full = *page.size.lock().unwrap();
        let boundary = f64::from(if self.side == Side::Left {
            extent
        } else {
            self.side.span(full).saturating_sub(extent)
        });
        let id = view.tools().id;
        let browser = view.bridge.as_ref().map(|bridge| bridge.browser.clone());
        let host = view.host().cloned();
        let tools = browser.as_ref().zip(host.as_ref());
        match command {
            Control::Input(Input::Motion(x, y)) if self.pointer.dragging => {
                let along = self.side.axis(x, y);
                let wanted = if self.side == Side::Left {
                    along
                } else {
                    f64::from(self.side.span(full)) - along
                };
                let wanted = wanted.round().clamp(0., 4096.) as u32;
                if self.side == Side::Bottom {
                    self.height = Some(wanted);
                } else {
                    self.width = Some(wanted);
                }
                self.lay(wanted, owner, page);
                None
            }
            Control::Input(Input::Motion(x, y)) => {
                let along = self.side.axis(x, y);
                let over = self.pointer.held.is_none() && (along - boundary).abs() <= 3.;
                if std::mem::replace(&mut self.pointer.handle, over) != over {
                    page.output.event(WebEvent::Cursor(if over {
                        if self.side == Side::Bottom {
                            mellow_surface::Pointer::Vertical
                        } else {
                            mellow_surface::Pointer::Horizontal
                        }
                    } else {
                        mellow_surface::Pointer::Default
                    }));
                }
                if over {
                    return None;
                }
                let over_tools = self.pointer.held.unwrap_or(if self.side == Side::Left {
                    along < boundary
                } else {
                    along >= boundary
                });
                if std::mem::replace(&mut self.pointer.over_tools, over_tools) != over_tools {
                    if over_tools {
                        let edge = MouseEvent {
                            x: -1,
                            y: -1,
                            modifiers: 0,
                        };
                        owner.send_mouse_move_event(Some(&edge), 1);
                    } else if let Some((browser, host)) = tools {
                        self.pointer.seat.web(Leave, browser, host);
                    }
                }
                if !over_tools {
                    let x = if self.side == Side::Left {
                        x - boundary
                    } else {
                        x
                    };
                    return Some(Control::Input(Input::Motion(x, y)));
                }
                if let Some((_, host)) = tools {
                    let movement = match self.side {
                        Side::Left => Input::Motion(x, y),
                        Side::Right => Input::Motion(x - boundary, y),
                        Side::Bottom => Input::Motion(x, y - boundary),
                    };
                    self.pointer.seat.apply(movement, host);
                }
                None
            }
            Control::Input(input @ (Input::Scroll(..) | Input::Wheel(..)))
                if self.pointer.over_tools =>
            {
                if let (Some((_, host)), Input::Scroll(x, y) | Input::Wheel(x, y)) = (tools, input)
                {
                    self.pointer.seat.apply(Input::Scroll(x, y), host);
                }
                None
            }
            Control::Web(Click {
                button: mellow_surface::Button::Left,
                down,
                ..
            }) if self.pointer.dragging || down && self.pointer.handle => {
                self.pointer.dragging = down;
                None
            }
            Control::Web(action @ Click { down, .. }) => {
                let over_tools = self.pointer.held.unwrap_or(self.pointer.over_tools);
                if down {
                    self.pointer.held.get_or_insert(over_tools);
                    self.focus(over_tools, id, owner, host.as_ref(), page);
                } else {
                    self.pointer.held = None;
                }
                if !over_tools {
                    return Some(Control::Web(action));
                }
                if let Some((browser, host)) = tools {
                    self.pointer.seat.web(action, browser, host);
                }
                None
            }
            Control::Web(Leave) => {
                self.leave(page);
                if let Some((browser, host)) = tools {
                    self.pointer.seat.web(Leave, browser, host);
                }
                Some(Control::Web(Leave))
            }
            Control::Web(Focus(focused)) if self.pointer.focused => {
                if let Some(host) = &host {
                    host.set_focus(i32::from(focused));
                }
                None
            }
            Control::Web(action @ (Key { .. } | Text(_))) if self.pointer.focused => {
                if let Some((browser, host)) = tools {
                    self.pointer.seat.web(action, browser, host);
                }
                None
            }
            // Neither the clipboard nor a preedit of the page reaches the tools.
            Control::Web(action) if self.pointer.focused && action.keyboard_input() => None,
            command => Some(command),
        }
    }

    pub fn command(&mut self, id: u32, action: Command, owner: &BrowserHost, page: &State) {
        match action {
            Command::Open { at } => {
                let at = match at {
                    Some((x, y)) if self.side == Side::Left => {
                        let Some(x) = x.checked_sub(page.dock.extent()) else {
                            page.emit(WebEvent::Inspector(id, Event::Unavailable));
                            return;
                        };
                        Some((x, y))
                    }
                    point => point,
                };
                if self.frozen
                    || at.is_some_and(|(x, y)| {
                        let size = page.area();
                        x >= size.width() || y >= size.height()
                    })
                {
                    page.emit(WebEvent::Inspector(id, Event::Unavailable));
                    return;
                }
                let request = Request {
                    id,
                    at,
                    window: self.window,
                };
                if let Some(live) = &self.live
                    && !live.closing
                    && live.tools().id == id
                {
                    match (&live.bridge, at) {
                        (Some(bridge), Some((x, y))) => {
                            bridge.inspect(page.pixel(owner, x), page.pixel(owner, y))
                        }
                        (Some(_), None) => {}
                        (None, _) => {
                            owner.show_dev_tools(None, None, None, request.point().as_ref())
                        }
                    }
                    return;
                }
                self.close(owner, page);
                self.pending = Some(request);
                self.tick(owner, page);
            }
            Command::Close => {
                if self.pending.as_ref().is_some_and(|r| r.id == id) {
                    self.pending = None;
                    page.emit(WebEvent::Inspector(id, Event::Closed));
                } else if self.live.as_ref().is_some_and(|live| live.tools().id == id) {
                    self.close(owner, page);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_a_local_devtools_frontend_and_its_bundle_are_allowed() {
        let start = format!("{START}{}/&targetType=tab", "f".repeat(40));
        let inspect = format!("{start}&panel=elements");
        assert!(allowed(&start, true) && allowed(&inspect, true));
        // The docked frontend, without a word more.
        assert!(allowed(bridge::FRONTEND, true));
        assert!(!allowed(
            &format!("{}?ws=127.0.0.1:9222/x", bridge::FRONTEND),
            true
        ));
        assert!(!allowed(bridge::BLANK, true));
        assert!(allowed(
            "devtools://devtools/bundled/entrypoints/devtools_app/devtools_app.js",
            false
        ));
        for url in [
            "devtools://other/bundled/inspector.html",
            "devtools://devtools/remote/serve_file/",
            "https://example.test/",
            "file:///test",
        ] {
            assert!(!allowed(url, true) && !allowed(url, false));
        }
        for url in [
            "data:text/html,test",
            "devtools://devtools/bundled/other.html",
            &format!("{start}&extra=1"),
        ] {
            assert!(!allowed(url, true));
        }
        let permit = Bootstrap::default();
        assert!(!permit.consume(&inspect, "null", "GET"));
        permit.arm();
        assert!(!permit.consume(&start, "https://example.test/", "GET"));
        assert!(!permit.consume(&start, "null", "POST"));
        assert!(!permit.consume("devtools://devtools/bundled/", "null", "GET"));
        assert!(permit.consume(&inspect, "null", "GET"));
        assert!(!permit.consume(&inspect, "null", "GET"));
        permit.arm();
        permit.clear();
        assert!(!permit.consume(&inspect, "null", "GET"));
    }

    #[test]
    fn the_tools_take_their_rows_from_a_view_that_has_enough() {
        assert_eq!(split(660, None), Some(264));
        assert_eq!(split(660, Some(210)), Some(210));
        // The page and the tools both keep the least.
        assert_eq!(split(660, Some(0)), Some(LEAST));
        assert_eq!(split(660, Some(4096)), Some(660 - LEAST));
        assert_eq!(split(2 * LEAST, None), Some(LEAST));
        assert_eq!(split(2 * LEAST - 1, Some(LEAST)), None);
        let full = Viewport::new(900, 660).scaled(1.5);
        let dock = Joined::default();
        assert_eq!(dock.page_size(full), full);
        dock.place(3, full, Side::Bottom, 210);
        assert_eq!(dock.extent(), 210);
        assert_eq!(dock.page_size(full), Viewport::new(900, 450).scaled(1.5));
        // A page in full screen has the whole view. The tools wait below it.
        dock.cover(true);
        assert_eq!((dock.extent(), dock.page_size(full)), (0, full));
        dock.cover(false);
        assert_eq!(dock.extent(), 210);
        dock.clear();
        assert_eq!((dock.extent(), dock.page_size(full)), (0, full));
    }

    #[test]
    fn side_docks_translate_the_page_and_the_divider_at_fractional_scale() {
        let dock = Joined::default();
        let full = Viewport::new(500, 300).scaled(1.5);
        let frame = |width: u32, color: [u8; 4]| Pixels {
            size: Viewport::new(width, 450),
            pixels: color.repeat(width as usize * 450),
        };
        let (page, tools) = ([1, 2, 3, 255], [4, 5, 6, 255]);
        for side in [Side::Left, Side::Right] {
            dock.place(1, full, side, 200);
            assert_eq!(dock.page_size(full), Viewport::new(300, 300).scaled(1.5));
            assert!(dock.tools(1, frame(300, tools)).is_none());
            let joined = dock.page(frame(450, page));
            for row in joined.pixels.as_chunks::<4>().0.chunks_exact(750) {
                if side == Side::Left {
                    assert_eq!(
                        [row[0], row[297], row[298], row[299], row[300], row[749]],
                        [tools, tools, LINE, LINE, page, page]
                    );
                } else {
                    assert_eq!(
                        [row[0], row[449], row[450], row[451], row[452], row[749]],
                        [page, page, LINE, LINE, tools, tools]
                    );
                }
            }
        }
    }

    #[test]
    fn the_page_and_its_tools_are_one_frame() {
        let full = Viewport::new(160, 400);
        let frame = |rows: u32, color: [u8; 4]| Pixels {
            size: Viewport::new(160, rows),
            pixels: color.repeat(160 * rows as usize),
        };
        let (page, tools) = ([1, 2, 3, 255], [4, 5, 6, 255]);
        let dock = Joined::default();
        // Without tools a frame of the page is the frame.
        assert_eq!(dock.page(frame(400, page)).pixels.len(), 160 * 400 * 4);
        assert!(dock.tools(7, frame(200, tools)).is_none());
        dock.place(7, full, Side::Bottom, 200);
        let row = |frame: &Pixels, row: usize| -> [u8; 4] {
            frame.pixels[row * 160 * 4..][..4].try_into().unwrap()
        };
        // Until the tools have drawn, their rows are empty, not the page's.
        let joined = dock.page(frame(200, page));
        assert_eq!(joined.size, full);
        assert_eq!(
            [0, 199, 200, 201, 399].map(|at| row(&joined, at)),
            [page, page, LINE, EMPTY, EMPTY]
        );
        // Tools that were replaced can't draw here.
        assert!(dock.tools(6, frame(200, tools)).is_none());
        let joined = dock.tools(7, frame(200, tools)).unwrap();
        assert_eq!(
            [199, 200, 201, 399].map(|at| row(&joined, at)),
            [page, LINE, tools, tools]
        );
        // A picture from before a resize is never stretched or cut.
        dock.place(7, full, Side::Bottom, 150);
        let joined = dock.page(frame(250, page));
        assert_eq!(
            [249, 250, 251, 399].map(|at| row(&joined, at)),
            [page, LINE, EMPTY, EMPTY]
        );
        let joined = dock.tools(7, frame(150, tools)).unwrap();
        assert_eq!(
            [249, 250, 251, 399].map(|at| row(&joined, at)),
            [page, LINE, tools, tools]
        );
        // Full screen shows only the page, and keeps what the tools drew.
        dock.cover(true);
        assert!(dock.tools(7, frame(150, tools)).is_none());
        assert_eq!(row(&dock.page(frame(400, page)), 399), page);
        dock.cover(false);
        assert_eq!(row(&dock.page(frame(250, page)), 399), tools);
        dock.clear();
        assert_eq!(row(&dock.page(frame(400, page)), 399), page);
    }
}
