//! Synthetic reports on an in-memory engine. There is no helper process,
//! no account and no page behind any of them.
// A glob would bring in gpui's own `test` attribute.
use super::{
    Arc, Browser, Cx, Document, Duration, Event, FieldBox, Form, Inbox, Instant, Page, Panel, Rect,
    Session, place, rect,
};
use gpui::{TestAppContext, VisualTestContext, Window, WindowHandle, point, px, size};
use mellow_host::forms::{Capabilities, Field, Purpose, Role as FieldRole};
use mellow_host::{Host, Input, WebAction, WebEvent};
use mellow_session::PasswordAccess;
use std::sync::Mutex;

const ORIGIN: &str = "https://shop.test:8443";
const WATCH: u64 = 900;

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
struct FakePage {
    events: Arc<Mutex<Vec<WebEvent>>>,
    clicks: Arc<Mutex<u32>>,
    commands: Arc<Mutex<u32>>,
}
impl Host for FakePage {
    fn frozen(&self) -> bool {
        false
    }
    fn freeze(&self, _: bool) {}
    fn stop(&self) {}
    fn send(&mut self, _: Input) {}
    fn web(&self, action: WebAction) {
        if matches!(action, WebAction::Click { .. }) {
            *self.clicks.lock().unwrap() += 1;
        }
    }
    fn take_frame(&self) -> Option<mellow_host::Frame> {
        None
    }
    fn error(&self) -> Option<String> {
        None
    }
    fn events(&self) -> Vec<WebEvent> {
        std::mem::take(&mut *self.events.lock().unwrap())
    }
    fn forms(&self, _: mellow_host::forms::Command) -> bool {
        *self.commands.lock().unwrap() += 1;
        true
    }
}

fn document(generation: u64) -> Document {
    Document {
        generation,
        top: 1,
        frame: 1,
        frame_id: 0,
        top_origin: ORIGIN.into(),
        origin: ORIGIN.into(),
    }
}

fn form(id: u64, focused: Option<u64>) -> Form {
    Form {
        id,
        purpose: Purpose::SignIn,
        fields: [FieldRole::Username, FieldRole::CurrentPassword]
            .into_iter()
            .enumerate()
            .map(|(i, role)| Field {
                id: id * 10 + i as u64,
                role,
                min: None,
                max: None,
                patterned: false,
            })
            .collect(),
        focused,
    }
}

/// The username field of form 2 has the focus.
fn report() -> Event {
    Event::Forms {
        document: document(WATCH),
        revision: 1,
        forms: vec![form(2, Some(20))],
        overflow: false,
    }
}

fn able() -> Event {
    Event::Capabilities(Capabilities {
        fill: true,
        ..Default::default()
    })
}

struct WindowTest {
    cx: TestAppContext,
    window: WindowHandle<Browser>,
    page: FakePage,
    _dir: tempfile::TempDir,
}

impl WindowTest {
    fn new() -> Self {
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
                .open_url(this.sidebar.space_id.clone(), format!("{ORIGIN}/"))
                .unwrap()
                .id;
            this.update_side(cx);
            let attached = Page::attach(
                this.row(&id).unwrap(),
                "Chromium",
                this.content,
                1.,
                Ok(Box::new(page)),
            );
            this.pages.insert(id.clone(), attached);
            this.select(id, cx);
        });
        app.page.events.lock().unwrap().extend([
            WebEvent::Loading {
                running: true,
                back: false,
                forward: false,
            },
            WebEvent::Address {
                url: format!("{ORIGIN}/"),
                share: true,
                same_document: false,
            },
            WebEvent::Loading {
                running: false,
                back: false,
                forward: false,
            },
        ]);
        app.settle();
        app
    }

    /// A window whose Space may use one account.
    fn allowed() -> Self {
        let mut app = Self::new();
        app.edit(|this, _, _| {
            this.core
                .add_password_account(Some("Synthetic".into()))
                .unwrap()
        });
        app.settle();
        app
    }

    fn edit<T>(&mut self, f: impl FnOnce(&mut Browser, &mut Window, &mut Cx) -> T) -> T {
        let value = self.window.update(&mut self.cx, f).unwrap();
        self.cx.run_until_parked();
        value
    }

    fn settle(&mut self) {
        for _ in 0..5 {
            self.cx.executor().advance_clock(Duration::from_millis(55));
            self.cx.run_until_parked()
        }
    }

    fn view(&self) -> VisualTestContext {
        VisualTestContext::from_window(self.window.into(), &self.cx)
    }

    fn pane(&mut self) -> Rect {
        self.edit(|this, _, _| this.rectangles().remove(0).1)
    }

    /// A field of 300 by 36 at (100, 200) in a view as large as the pane.
    fn found(&mut self, field: u64) -> FieldBox {
        let pane = self.pane();
        FieldBox {
            document: document(WATCH),
            revision: 1,
            field,
            x: 100,
            y: 200,
            width: 300,
            height: 36,
            view_width: f32::from(pane.size.width) as u32,
            view_height: f32::from(pane.size.height) as u32,
        }
    }

    /// Reports the focused field, at a place it has held for a second.
    fn feed(&mut self, events: Vec<Event>, found: FieldBox) {
        self.edit(move |this, _, cx| {
            for event in &events {
                this.field_button_event(WATCH, event);
            }
            this.place_field_button(WATCH, found, Instant::now() - Duration::from_secs(1));
            cx.notify();
        });
        self.settle();
    }

    fn show(&mut self) {
        let found = self.found(20);
        self.feed(vec![able(), report()], found);
    }

    fn shown(&mut self) -> Option<(u64, Rect)> {
        self.edit(|this, _, _| {
            this.shown_field_button()
                .map(|(serial, at, _)| (serial, at))
        })
    }

    fn panel_open(&mut self) -> bool {
        self.edit(|this, _, _| {
            matches!(this.menu, Some((Panel::Logins(_), _))) && !this.login_items().is_empty()
        })
    }
}

#[test]
fn the_button_sits_at_the_end_of_the_focused_field() {
    let mut app = WindowTest::allowed();
    assert!(app.shown().is_none());
    app.show();
    let pane = app.pane();
    let (_, at) = app.shown().expect("a button");
    let end = f32::from(pane.left()) + 400.;
    assert!(f32::from(at.right()) < end && f32::from(at.left()) > end - 40.);
    let middle = f32::from(pane.top()) + 218.;
    assert!((f32::from(at.center().y) - middle).abs() <= 1.);
    #[cfg(debug_assertions)]
    assert_eq!(app.view().debug_bounds("field-logins"), Some(at));
    // One background watch. Drawing the button needs no further command.
    assert_eq!(*app.page.commands.lock().unwrap(), 1);
    assert!(app.edit(|this, _, _| this.menu.is_none() && this.login_items().is_empty()));
}

#[test]
fn a_space_without_an_account_gets_no_button() {
    let mut app = WindowTest::new();
    app.show();
    assert!(app.shown().is_none());
    let id = app.edit(|this, _, _| {
        this.core
            .add_password_account(Some("Synthetic".into()))
            .unwrap()
    });
    app.settle();
    // A report from before the grant is discarded. Only the new watch
    // can bring the button back.
    assert!(app.shown().is_none());
    app.show();
    assert!(app.shown().is_some());
    app.edit(|this, _, _| {
        let space = this.sidebar.space_id.clone();
        let prior = this.core.password_settings(&space).unwrap().revision;
        this.core
            .set_password_access(&space, prior, PasswordAccess::Only(Default::default()))
            .unwrap();
        assert!(
            !this
                .core
                .password_settings(&space)
                .unwrap()
                .allowed
                .contains(&id)
        );
    });
    app.settle();
    assert!(app.shown().is_none());
    #[cfg(debug_assertions)]
    assert!(app.view().debug_bounds("field-logins").is_none());
}

#[test]
fn the_button_follows_the_gates_of_the_login_panel() {
    let mut app = WindowTest::allowed();
    app.show();
    assert!(app.shown().is_some());
    let gates: [(fn(&mut Browser), fn(&mut Browser)); 4] = [
        (|b| b.sidebar.locked = true, |b| b.sidebar.locked = false),
        (|b| b.activated = false, |b| b.activated = true),
        (|b| b.importing = true, |b| b.importing = false),
        (
            |b| b.menu = Some((Panel::Protection, Default::default())),
            |b| b.menu = None,
        ),
    ];
    for (close, open) in gates {
        app.edit(move |this, _, _| close(this));
        assert!(app.shown().is_none());
        app.edit(move |this, _, _| open(this));
        assert!(app.shown().is_some());
    }
    // Another tab of the same site is another document.
    app.edit(|this, _, _| this.active.push('x'));
    assert!(app.shown().is_none());
}

#[test]
fn a_report_the_shell_cannot_trust_shows_nothing() {
    let mut app = WindowTest::allowed();
    let good = app.found(20);
    let forms = |edit: fn(&mut Document, &mut Vec<Form>, &mut bool)| {
        let (mut document, mut forms, mut overflow) =
            (document(WATCH), vec![form(2, Some(20))], false);
        edit(&mut document, &mut forms, &mut overflow);
        Event::Forms {
            document,
            revision: 1,
            forms,
            overflow,
        }
    };
    let boxed = |edit: fn(&mut FieldBox)| {
        let mut found = good.clone();
        edit(&mut found);
        found
    };
    let cases = [
        (vec![report()], good.clone()),
        (
            vec![Event::Capabilities(Default::default()), report()],
            good.clone(),
        ),
        (vec![able(), forms(|_, _, o| *o = true)], good.clone()),
        (
            vec![able(), forms(|_, f, _| f[0].focused = None)],
            good.clone(),
        ),
        (
            vec![able(), forms(|_, f, _| f.push(form(3, Some(31))))],
            good.clone(),
        ),
        (
            vec![able(), forms(|d, _, _| (d.frame, d.frame_id) = (2, 1))],
            boxed(|b| (b.document.frame, b.document.frame_id) = (2, 1)),
        ),
        (
            vec![able(), forms(|d, _, _| d.generation = WATCH + 1)],
            good.clone(),
        ),
        (
            vec![able(), forms(|_, f, _| f[0].fields.clear())],
            good.clone(),
        ),
        (vec![able(), report()], boxed(|b| b.field = 21)),
        (vec![able(), report()], boxed(|b| b.revision = 2)),
        (vec![able(), report()], boxed(|b| b.document.top = 7)),
        (
            vec![able(), report()],
            boxed(|b| b.document.generation += 1),
        ),
        (vec![able(), report()], boxed(|b| b.width = 0)),
        (
            vec![able(), report()],
            boxed(|b| {
                b.document.origin = "https://other.test".into();
                b.document.top_origin = "https://other.test".into();
            }),
        ),
        // Off the pane, and a view of another shape than the pane.
        (vec![able(), report()], boxed(|b| b.x = -400)),
        (vec![able(), report()], boxed(|b| b.y = 40000)),
        (vec![able(), report()], boxed(|b| b.view_width /= 2)),
    ];
    for (i, (events, found)) in cases.into_iter().enumerate() {
        app.edit(|this, _, _| this.stop_field_button());
        app.feed(events, found);
        assert!(app.shown().is_none(), "case {i}");
    }
    app.edit(|this, _, _| this.stop_field_button());
    app.show();
    assert!(app.shown().is_some());
}

#[test]
fn a_press_opens_the_login_panel_only_once_the_button_has_settled() {
    let mut app = WindowTest::allowed();
    app.show();
    let (first, _) = app.shown().unwrap();
    // The field just moved.
    let mut moved = app.found(20);
    moved.y += 50;
    app.edit(move |this, _, _| assert!(this.field_button_box(WATCH, moved)));
    let (second, _) = app.shown().unwrap();
    assert_ne!(first, second);
    app.edit(move |this, w, cx| this.press_field_button(second, w, cx));
    app.settle();
    assert!(!app.panel_open());
    // It has rested, but this press was aimed at the earlier place.
    app.show();
    let (third, _) = app.shown().unwrap();
    for stale in [first, second] {
        app.edit(move |this, w, cx| this.press_field_button(stale, w, cx));
        app.settle();
        assert!(!app.panel_open());
    }
    app.edit(move |this, w, cx| this.press_field_button(third, w, cx));
    app.settle();
    assert!(app.panel_open());
    // The panel takes over. The button returns with a later watch.
    assert!(app.shown().is_none());
}

#[test]
#[cfg(debug_assertions)]
fn a_click_on_the_button_reaches_the_browser_and_not_the_page() {
    let mut app = WindowTest::allowed();
    app.show();
    let (_, at) = app.shown().unwrap();
    let mut view = app.view();
    // The same field, left of the button.
    view.simulate_click(at.center() - point(px(60.), px(0.)), Default::default());
    app.settle();
    assert!(*app.page.clicks.lock().unwrap() > 0 && !app.panel_open());
    *app.page.clicks.lock().unwrap() = 0;
    view.simulate_click(at.center(), Default::default());
    app.settle();
    assert_eq!(*app.page.clicks.lock().unwrap(), 0);
    assert!(app.panel_open());
}

#[test]
fn a_later_watch_replaces_what_an_earlier_one_reported() {
    let mut app = WindowTest::allowed();
    app.show();
    assert!(app.shown().is_some());
    let old = app.found(20);
    app.edit(move |this, _, _| {
        assert!(this.field_button_event(WATCH + 1, &able()));
        assert!(this.shown_field_button().is_none());
        // Late events of the earlier watch change nothing.
        assert!(!this.field_button_event(WATCH, &report()));
        assert!(!this.field_button_box(WATCH, old));
        assert!(!this.field_button_event(0, &able()));
        assert!(this.shown_field_button().is_none());
        assert!(this.stop_field_button());
        assert!(!this.stop_field_button());
    });
}

mod placing {
    use super::{FieldBox, Rect, document, place, px, rect};

    fn pane() -> Rect {
        rect(300., 50., 800., 600.)
    }

    fn field(x: i32, y: i32, width: u32, height: u32) -> FieldBox {
        FieldBox {
            document: document(1),
            revision: 1,
            field: 1,
            x,
            y,
            width,
            height,
            view_width: 800,
            view_height: 600,
        }
    }

    #[test]
    fn a_wide_field_holds_the_button_and_a_narrow_one_gets_it_alongside() {
        let wide = place::button(pane(), &field(100, 100, 300, 40)).unwrap();
        assert_eq!(wide, rect(300. + 400. - 24. - 8., 50. + 108., 24., 24.));
        let narrow = place::button(pane(), &field(100, 100, 48, 40)).unwrap();
        assert_eq!(narrow.left(), px(300. + 148. + 4.));
        let low = place::button(pane(), &field(100, 100, 300, 20)).unwrap();
        assert_eq!(low, rect(300. + 400. - 16. - 2., 50. + 102., 16., 16.));
        assert!(place::button(pane(), &field(100, 100, 300, 12)).is_none());
    }

    #[test]
    fn the_button_never_leaves_the_pane() {
        for clipped in [
            field(600, 100, 300, 40),
            field(-400, 100, 300, 40),
            field(100, -20, 300, 40),
            field(100, 580, 300, 40),
            field(760, 100, 40, 40),
            field(100, 100, 300, 0),
        ] {
            assert!(place::button(pane(), &clipped).is_none());
        }
        // Scrolled so that only the end of the field is left.
        assert!(place::button(pane(), &field(-200, 100, 300, 40)).is_some());
    }

    #[test]
    fn a_box_scales_with_the_view_it_was_measured_in() {
        let mut zoomed = field(50, 50, 150, 20);
        (zoomed.view_width, zoomed.view_height) = (400, 300);
        assert_eq!(
            place::button(pane(), &zoomed),
            place::button(pane(), &field(100, 100, 300, 40))
        );
        zoomed.view_height = 400;
        assert!(place::button(pane(), &zoomed).is_none());
    }
}
