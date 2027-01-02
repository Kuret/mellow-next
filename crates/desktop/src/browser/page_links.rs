//! Links that a page opens in a new tab, on an in-memory engine. There is
//! no helper process and no page behind any of them.
// A glob would bring in gpui's own `test` attribute.
use super::{Arc, Browser, Cx, Duration, Edit, Inbox, Op, Page, Panel, Session};
use gpui::{TestAppContext, Window, WindowHandle, px, size};
use mellow_host::{Host, Input, WebAction, WebEvent};
use std::sync::Mutex;

const HOME: &str = "https://walks.test/";

struct Memory;
impl mellow_session::DeviceStorage for Memory {
    fn protect(&self, _: String, key: Vec<u8>) -> Option<Vec<u8>> {
        Some(key)
    }
    fn recover(&self, _: String, key: Vec<u8>) -> Option<Vec<u8>> {
        Some(key)
    }
}

#[derive(Default, Clone)]
struct FakePage(Arc<Mutex<Vec<WebEvent>>>);
impl Host for FakePage {
    fn frozen(&self) -> bool {
        false
    }
    fn freeze(&self, _: bool) {}
    fn stop(&self) {}
    fn send(&mut self, _: Input) {}
    fn web(&self, _: WebAction) {}
    fn take_frame(&self) -> Option<mellow_host::Frame> {
        None
    }
    fn error(&self) -> Option<String> {
        None
    }
    fn events(&self) -> Vec<WebEvent> {
        std::mem::take(&mut *self.0.lock().unwrap())
    }
}

struct WindowTest {
    cx: TestAppContext,
    window: WindowHandle<Browser>,
    page: FakePage,
    _dir: tempfile::TempDir,
}

impl WindowTest {
    /// A window with one loaded tab. The tab asks for `engine` and runs in it.
    fn new(engine: &'static str) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().to_owned();
        let session = Arc::new(Session::managed(dir.path(), Arc::new(Memory)).unwrap());
        let mut cx = TestAppContext::single();
        let window = cx.open_window(size(px(1170.), px(772.)), move |w, cx| {
            Browser::new(session, Inbox::default(), None, data, w, cx)
        });
        let page = FakePage::default();
        let mut app = Self {
            cx,
            window,
            page: page.clone(),
            _dir: dir,
        };
        app.edit(move |this, w, cx| {
            w.activate_window();
            let id = this
                .core
                .open_url(this.sidebar.space_id.clone(), HOME.into())
                .unwrap()
                .id;
            if engine != "Inherit" {
                this.core
                    .perform(Edit::TabEngine, id.clone(), engine.into())
                    .unwrap();
            }
            this.update_side(cx);
            let running = if engine == "Inherit" {
                "Chromium"
            } else {
                engine
            };
            let attached = Page::attach(
                this.row(&id).unwrap(),
                running,
                this.content,
                1.,
                Ok(Box::new(page)),
            );
            this.pages.insert(id.clone(), attached);
            this.select(id, cx);
        });
        app.send([
            WebEvent::Loading {
                running: true,
                back: false,
                forward: false,
            },
            WebEvent::Address {
                url: HOME.into(),
                share: true,
                same_document: false,
            },
            WebEvent::Loading {
                running: false,
                back: false,
                forward: false,
            },
        ]);
        app
    }

    fn edit<T>(&mut self, f: impl FnOnce(&mut Browser, &mut Window, &mut Cx) -> T) -> T {
        let value = self.window.update(&mut self.cx, f).unwrap();
        self.cx.run_until_parked();
        value
    }

    fn send(&mut self, events: impl IntoIterator<Item = WebEvent>) {
        self.page.0.lock().unwrap().extend(events);
        for _ in 0..5 {
            self.cx.executor().advance_clock(Duration::from_millis(55));
            self.cx.run_until_parked()
        }
    }

    /// A middle click, a link for a new window and `window.open` all
    /// arrive as this one event.
    fn page_opens(&mut self, url: &str) {
        self.send([WebEvent::Open {
            url: url.into(),
            background: true,
        }]);
    }

    /// Choose “Open in background” from the menu of a link.
    fn menu_opens(&mut self, url: &str) {
        self.send([WebEvent::Context {
            link: url.into(),
            x: 40,
            y: 40,
            editable: false,
            selection: false,
        }]);
        self.edit(|this, w, cx| {
            let Some((Panel::Page(link, ..), _)) = &this.menu else {
                panic!("The link has no menu");
            };
            this.run(Op::OpenLink(link.clone(), "Inherit", true), w, cx);
        });
    }

    /// The engine override and the address of each tab, in sidebar order.
    fn tabs(&mut self) -> Vec<(String, String)> {
        self.edit(|this, _, _| {
            let rows = this.sidebar.rows.iter();
            rows.map(|r| (r.tab_engine.clone(), r.url.clone()))
                .collect()
        })
    }
}

fn tab(engine: &str, url: &str) -> (String, String) {
    (engine.into(), url.into())
}

#[test]
fn a_link_opens_in_the_engine_of_its_tab() {
    let mut app = WindowTest::new("Gecko");
    app.page_opens("https://lake.test/");
    app.menu_opens("https://ridge.test/");
    // Each link opens right after its page, so the latest comes first.
    assert_eq!(
        app.tabs(),
        [
            tab("Gecko", HOME),
            tab("Gecko", "https://ridge.test/"),
            tab("Gecko", "https://lake.test/"),
        ]
    );
    // A new tab from the sidebar still follows the defaults.
    app.edit(|this, _, cx| this.open("https://fresh.test/".into(), true, cx));
    assert_eq!(app.tabs()[3], tab("Inherit", "https://fresh.test/"));
}

#[test]
fn a_link_from_a_tab_on_the_defaults_pins_no_engine() {
    let mut app = WindowTest::new("Inherit");
    app.page_opens("https://lake.test/");
    app.menu_opens("https://ridge.test/");
    assert_eq!(
        app.tabs(),
        [
            tab("Inherit", HOME),
            tab("Inherit", "https://ridge.test/"),
            tab("Inherit", "https://lake.test/"),
        ]
    );
}

#[test]
#[cfg(debug_assertions)]
fn each_cell_in_the_sidebar_split_selects_its_own_page() {
    let mut app = WindowTest::new("Inherit");
    let tabs = app.edit(|this, _, cx| {
        let a = this.active.clone();
        let mut add = |name: &str| {
            let id = this
                .core
                .open_url(this.sidebar.space_id.clone(), format!("{HOME}{name}"))
                .unwrap()
                .id;
            this.update_side(cx);
            let attached = Page::attach(
                this.row(&id).unwrap(),
                "Chromium",
                this.content,
                1.,
                Ok(Box::new(FakePage::default())),
            );
            this.pages.insert(id.clone(), attached);
            id
        };
        let b = add("above");
        let c = add("below");
        this.core.split_tabs(a.clone(), b.clone(), false).unwrap();
        this.core.split_tabs(b.clone(), c.clone(), true).unwrap();
        this.update_side(cx);
        cx.notify();
        [b, c, a]
    });
    app.send([]);
    let mut view = gpui::VisualTestContext::from_window(app.window.into(), &app.cx);
    for id in tabs {
        let p = app.edit(|this, _, _| this.tab_list.anchor(&this.sidebar, &id).unwrap());
        view.simulate_click(p - gpui::point(px(0.), px(10.)), Default::default());
        app.send([]);
        app.edit(|this, _, _| assert_eq!(this.active, id));
    }
}

#[test]
fn the_running_engine_wins_over_a_preference_that_arrived_later() {
    let mut app = WindowTest::new("Gecko");
    app.edit(|this, _, cx| {
        this.core
            .perform(Edit::TabEngine, this.active.clone(), "Chromium".into())
            .unwrap();
        this.update_side(cx);
        assert_eq!(this.page().unwrap().engine, "Gecko");
    });
    app.page_opens("https://lake.test/");
    assert_eq!(app.tabs()[1], tab("Gecko", "https://lake.test/"));
}

#[test]
#[cfg(debug_assertions)]
fn reorder_relative_to_a_split_uses_the_whole_map() {
    use gpui::{MouseButton::Left, point};
    let mut app = WindowTest::new("Inherit");
    let [a, b, c, other] = app.edit(|this, _, cx| {
        let a = this.active.clone();
        let add = |name: &str| {
            this.core
                .open_url(this.sidebar.space_id.clone(), format!("{HOME}{name}"))
                .unwrap()
                .id
        };
        let b = add("above");
        let c = add("below");
        let other = add("single");
        this.core.split_tabs(a.clone(), b.clone(), false).unwrap();
        this.core.split_tabs(b.clone(), c.clone(), true).unwrap();
        this.update_side(cx);
        cx.notify();
        [a, b, c, other]
    });
    app.send([]);
    let mut drag = |from: &str, to: &str, y: f32, first: &str| {
        let (start, end) = app.edit(|this, _, _| {
            let anchor = |id| this.tab_list.anchor(&this.sidebar, id).unwrap();
            (
                anchor(from) - point(px(0.), px(10.)),
                anchor(to) - point(px(0.), px(y)),
            )
        });
        let mut view = gpui::VisualTestContext::from_window(app.window.into(), &app.cx);
        view.simulate_mouse_move(start, None, Default::default());
        view.simulate_mouse_down(start, Left, Default::default());
        for pos in [start + point(px(7.), px(0.)), end, end] {
            view.simulate_mouse_move(pos, Left, Default::default());
        }
        view.simulate_mouse_up(end, Left, Default::default());
        app.send([]);
        app.edit(|this, _, _| {
            assert_eq!(this.sidebar.rows[0].id, first);
            assert_eq!(this.core.layout(a.clone()).unwrap().panes.len(), 3);
        });
    };
    drag(&other, &b, 23., &other);
    drag(&other, &c, 4., &a);
    drag(&b, &other, 4., &other);
}
