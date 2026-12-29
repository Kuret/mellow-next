//! The inspected browser owns its DevTools window. A separate client prevents
//! tool navigation and UI events from becoming page or sync events.
use super::*;
use mellow_surface::{InspectorCommand as Command, InspectorEvent as Event};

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
        return entry(url);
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

pub(super) struct Instance {
    id: u32,
    ready: AtomicBool,
}

impl Instance {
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
}
impl Live {
    fn tools(&self) -> &Instance {
        self.state.tools.as_ref().unwrap()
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
#[derive(Default)]
pub(super) struct Dock {
    pending: Option<Request>,
    live: Option<Live>,
    frozen: bool,
}

impl Dock {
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
            view.closing = true;
            owner.close_dev_tools();
        }
    }

    pub fn tick(&mut self, owner: &BrowserHost, page: &State) {
        if let Some(view) = &self.live {
            if view.state.closed.load(Ordering::Acquire) {
                page.bootstrap.clear();
                self.live = None;
            } else if !view.tools().ready.load(Ordering::Acquire)
                && view.opening.elapsed() > Duration::from_secs(8)
            {
                page.emit(WebEvent::Inspector(view.tools().id, Event::Unavailable));
                page.bootstrap.clear();
                owner.close_dev_tools();
                self.live = None;
            } else if view.closing && owner.has_dev_tools() != 0 {
                // A close can race initial window creation.
                owner.close_dev_tools();
            }
        }
        if self.live.is_none()
            && let Some(request) = self.pending.take()
        {
            let size = *page.size.lock().unwrap();
            let mut state = State::new(size, page.output.clone(), page.origin.clone(), true, false);
            state.tools = Some(Instance {
                id: request.id,
                ready: AtomicBool::new(false),
            });
            let state = Arc::new(state);
            let mut client = Page::new(state.clone());
            self.live = Some(Live {
                state,
                opening: Instant::now(),
                closing: false,
            });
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
        }
    }

    pub fn command(&mut self, id: u32, action: Command, owner: &BrowserHost, page: &State) {
        match action {
            Command::Open { at } => {
                if self.frozen
                    || at.is_some_and(|(x, y)| {
                        let size = page.size.lock().unwrap();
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
                    owner.show_dev_tools(None, None, None, request.point().as_ref());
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
}
