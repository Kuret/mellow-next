//! Chromium's own DevTools for one page. They are drawn off screen and
//! joined below the page in the frame that the shell shows, so they dock
//! like the tools of the other engines. They get a window of their own only
//! in a helper that was started to open one. A separate client prevents
//! tool navigation and UI events from becoming page or sync events.
use super::*;
use mellow_surface::{InspectorCommand as Command, InspectorEvent as Event};

/// The least that is left for the page, and the least that the tools take.
const LEAST: u32 = 120;
/// BGRA, until the tools have drawn.
const EMPTY: [u8; 4] = [0xf4, 0xf3, 0xf1, 0xff];
const LINE: [u8; 4] = [0xd1, 0xcd, 0xca, 0xff];

/// How many rows the tools get in a view of this height.
fn split(height: u32, wanted: Option<u32>) -> Option<u32> {
    (height >= 2 * LEAST).then(|| {
        wanted
            .unwrap_or(height * 2 / 5)
            .clamp(LEAST, height - LEAST)
    })
}

fn part(full: Viewport, rows: u32) -> Viewport {
    Viewport::new(full.width(), rows).scaled(full.factor())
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
    fn draw(&self, width: usize, top: usize, rows: usize, target: &mut [u8]) {
        let copy = self.width.min(width) * 4;
        let from = self.pixels.chunks_exact(self.width * 4);
        let to = target.chunks_exact_mut(width * 4).skip(top).take(rows);
        for (from, to) in from.zip(to) {
            to[..copy].copy_from_slice(&from[..copy]);
        }
    }
}

#[derive(Default)]
struct Layout {
    /// The tools that may draw here.
    id: u32,
    full: Option<Viewport>,
    rows: u32,
    /// A full-screen page hides the tools but keeps them.
    covered: bool,
    page: Option<Picture>,
    tools: Option<Picture>,
}
impl Layout {
    fn join(&self, full: Viewport) -> Pixels {
        let size = full.pixels();
        let (width, height) = (size.width() as usize, size.height() as usize);
        let wanted = part(full, self.rows).pixels().height() as usize;
        // CEF rounds a fractional height either way.
        let tools = self
            .tools
            .as_ref()
            .filter(|tools| tools.rows().abs_diff(wanted) <= 1);
        let below = tools.map_or(wanted, Picture::rows).min(height);
        let top = height - below;
        let mut pixels = EMPTY.repeat(width * height);
        if let Some(page) = &self.page {
            page.draw(width, 0, top, &mut pixels);
        }
        if let Some(tools) = tools {
            tools.draw(width, top, below, &mut pixels);
        }
        let line = (full.factor().ceil() as usize).min(below);
        pixels[top * width * 4..(top + line) * width * 4]
            .as_chunks_mut::<4>()
            .0
            .fill(LINE);
        Pixels { size, pixels }
    }
}

/// The page and its docked tools share this: where the split is, and what
/// each drew last.
#[derive(Default)]
pub(super) struct Joined(Mutex<Layout>);
impl Joined {
    /// The rows that the tools take from the page now.
    pub fn rows(&self) -> u32 {
        let layout = self.0.lock().unwrap();
        if layout.covered { 0 } else { layout.rows }
    }
    /// What is left for the page.
    pub fn above(&self, full: Viewport) -> Viewport {
        match self.rows() {
            0 => full,
            rows => part(full, full.height().saturating_sub(rows)),
        }
    }
    pub fn cover(&self, covered: bool) {
        self.0.lock().unwrap().covered = covered;
    }
    fn covered(&self) -> bool {
        self.0.lock().unwrap().covered
    }
    fn place(&self, id: u32, full: Viewport, rows: u32) {
        let mut layout = self.0.lock().unwrap();
        layout.id = id;
        layout.full = Some(full);
        layout.rows = rows;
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
            Some(full) if layout.rows > 0 && !layout.covered => {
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
        output.event(WebEvent::Inspector(self.id, Event::Closed));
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
    below: bool,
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
    /// The height that the user dragged the tools to.
    rows: Option<u32>,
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

    /// The tools are gone. The page gets its rows and the keyboard back.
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
        self.cover(owner, page);
        if self.live.is_none()
            && let Some(request) = self.pending.take()
        {
            self.show(request, owner, page);
        }
    }

    // Only the document owns the display in full screen. The tools keep
    // running below it, so the debugger, console and divider all survive.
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

    fn show(&mut self, request: Request, owner: &BrowserHost, page: &State) {
        let full = *page.size.lock().unwrap();
        let docked = !self.window;
        let size = if docked {
            let Some(rows) = split(full.height(), self.rows) else {
                page.emit(WebEvent::Inspector(request.id, Event::Unavailable));
                return;
            };
            page.dock.place(request.id, full, rows);
            owner.was_resized();
            part(full, rows)
        } else {
            full
        };
        let mut state = State::new(size, page.output.clone(), page.origin.clone(), true, false);
        state.tools = Some(Instance {
            id: request.id,
            ready: AtomicBool::new(false),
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

    /// Give the tools this many rows, or as near as the view allows.
    fn lay(&mut self, wanted: u32, owner: &BrowserHost, page: &State) {
        let Some(view) = self.live.as_mut().filter(|view| view.docked) else {
            return;
        };
        let full = *page.size.lock().unwrap();
        let Some(rows) = split(full.height(), Some(wanted)) else {
            // Too small for both. The page keeps what there is.
            view.docked = false;
            page.dock.clear();
            owner.was_resized();
            self.pointer = Pointer::default();
            self.close(owner, page);
            return;
        };
        page.dock.place(view.tools().id, full, rows);
        let size = part(full, rows);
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
        let rows = page.dock.0.lock().unwrap().rows;
        self.lay(rows, owner, page);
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
        below: bool,
        id: u32,
        owner: &BrowserHost,
        tools: Option<&BrowserHost>,
        page: &State,
    ) {
        if std::mem::replace(&mut self.pointer.focused, below) == below {
            return;
        }
        if below {
            page.cancel_composition(owner);
        }
        owner.set_focus(i32::from(!below));
        if let Some(tools) = tools {
            tools.set_focus(i32::from(below));
        }
        page.output
            .event(WebEvent::Inspector(id, Event::Focused(below)));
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
        let rows = page.dock.rows();
        if rows == 0 {
            return Some(command);
        }
        let height = page.size.lock().unwrap().height();
        let top = f64::from(height.saturating_sub(rows));
        let id = view.tools().id;
        let browser = view.bridge.as_ref().map(|bridge| bridge.browser.clone());
        let host = view.host().cloned();
        let tools = browser.as_ref().zip(host.as_ref());
        match command {
            Control::Input(Input::Motion(_, y)) if self.pointer.dragging => {
                let wanted = (f64::from(height) - y).round().clamp(0., 4096.) as u32;
                self.rows = Some(wanted);
                self.lay(wanted, owner, page);
                None
            }
            Control::Input(Input::Motion(x, y)) => {
                let over = self.pointer.held.is_none() && (y - top).abs() <= 3.;
                if std::mem::replace(&mut self.pointer.handle, over) != over {
                    page.output.event(WebEvent::Cursor(if over {
                        mellow_surface::Pointer::Vertical
                    } else {
                        mellow_surface::Pointer::Default
                    }));
                }
                if over {
                    return None;
                }
                let below = self.pointer.held.unwrap_or(y >= top);
                if std::mem::replace(&mut self.pointer.below, below) != below {
                    if below {
                        let edge = MouseEvent {
                            x: x.round() as i32,
                            y: top as i32 - 1,
                            modifiers: 0,
                        };
                        owner.send_mouse_move_event(Some(&edge), 1);
                    } else if let Some((browser, host)) = tools {
                        self.pointer.seat.web(Leave, browser, host);
                    }
                }
                if !below {
                    return Some(command);
                }
                if let Some((_, host)) = tools {
                    self.pointer.seat.apply(Input::Motion(x, y - top), host);
                }
                None
            }
            Control::Input(input @ (Input::Scroll(..) | Input::Wheel(..)))
                if self.pointer.below =>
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
                let below = self.pointer.held.unwrap_or(self.pointer.below);
                if down {
                    self.pointer.held.get_or_insert(below);
                    self.focus(below, id, owner, host.as_ref(), page);
                } else {
                    self.pointer.held = None;
                }
                if !below {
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
                if self.frozen
                    || at.is_some_and(|(x, y)| {
                        let size = page.area();
                        x >= size.width() || y >= size.height()
                    })
                {
                    page.emit(WebEvent::Inspector(id, Event::Unavailable));
                    return;
                }
                let request = Request { id, at };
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
        assert_eq!(dock.above(full), full);
        dock.place(3, full, 210);
        assert_eq!(dock.rows(), 210);
        assert_eq!(dock.above(full), Viewport::new(900, 450).scaled(1.5));
        // A page in full screen has the whole view. The tools wait below it.
        dock.cover(true);
        assert_eq!((dock.rows(), dock.above(full)), (0, full));
        dock.cover(false);
        assert_eq!(dock.rows(), 210);
        dock.clear();
        assert_eq!((dock.rows(), dock.above(full)), (0, full));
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
        dock.place(7, full, 200);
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
        dock.place(7, full, 150);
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
