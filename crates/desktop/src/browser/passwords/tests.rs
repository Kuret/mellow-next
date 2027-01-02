//! Test builds have no route from the window to a password process. The
//! fixture sends only synthetic events through an in-memory engine.
use super::{
    Action, Arc, BUSY, Browser, Command, Cx, Duration, Effect, Event, Id, Inbox, InputKind, Intent,
    List, Mode, Operation, PARTIAL, Page, Panel, Read, Reply, Request, Session, Sheet, Stage,
    UNCONFIRMED, UNFILLED, UNKNOWN, connector, forms, label, policy,
};
use gpui::{TestAppContext, VisualTestContext, Window, WindowHandle, px, size};
use mellow_host::{Host, Input, WebAction, WebEvent};
use std::cell::Cell;
use std::sync::Mutex;

pub(super) mod find;

const ORIGIN: &str = "https://shop.test:8443";
const OTHER: &str = "https://accounts.example:9443";

thread_local! {
    static MISSING: Cell<bool> = const { Cell::new(false) };
}

/// Hides the helper from this test’s thread until dropped.
struct NoHelper;
impl NoHelper {
    fn new() -> Self {
        MISSING.set(true);
        Self
    }
}
impl Drop for NoHelper {
    fn drop(&mut self) {
        MISSING.set(false)
    }
}

#[derive(Default)]
pub(super) struct Worker {
    calls: Vec<&'static str>,
    requested: Vec<Id>,
    pending: Option<(u64, Result<Reply, connector::Error>)>,
    opened: bool,
    hold: bool,
    progress: Option<(u64, Id, String)>,
    matched: bool,
    duplicate: bool,
    no_code: bool,
    /// Another window holds the place for a prompt.
    busy: bool,
    refused: u32,
    /// The password to save was generated here.
    suggested: bool,
}

impl Worker {
    pub fn installed() -> bool {
        !MISSING.get()
    }
    pub fn cached(session: &Session, space: &str, _: Id, _: &str) -> (bool, Vec<String>) {
        if session
            .password_settings(space)
            .is_ok_and(|s| s.cache == mellow_session::PasswordCache::Usernames)
        {
            (true, vec!["old name".into()])
        } else {
            (false, vec![])
        }
    }
    pub fn dismiss(&mut self) {
        self.pending = None;
        self.opened = false
    }
    pub fn forget(&mut self) {
        self.dismiss()
    }
    pub fn tick(&mut self) {}
    pub fn matching_vault(&mut self) -> Option<(u64, Id, String)> {
        self.progress.take()
    }
    pub fn try_recv(&mut self) -> Option<(u64, Result<Reply, connector::Error>)> {
        if self.hold { None } else { self.pending.take() }
    }
    pub fn send(
        &mut self,
        _: Arc<Session>,
        _: &str,
        account: Id,
        request: Request,
    ) -> Result<u64, connector::Error> {
        assert!(self.pending.is_none());
        if self.busy {
            self.refused += 1;
            return Err(connector::Error::Busy);
        }
        let reply = match request {
            Request::Open { url } => {
                assert_eq!(url, ORIGIN);
                self.calls.push("open");
                self.requested.push(account);
                self.opened = true;
                Reply::Opened {
                    load: connector::Load {
                        vaults: vec![vault()],
                        partial: false,
                    },
                    page: results(if self.matched {
                        let mut matches = vec![candidate(ORIGIN, connector::Behavior::Exact)];
                        if self.duplicate {
                            let mut other = candidate(ORIGIN, connector::Behavior::Exact);
                            other.reference.item = "another".into();
                            matches.push(other);
                        }
                        matches
                    } else {
                        vec![]
                    }),
                }
            }
            Request::Search { query, cursor } => {
                assert!(self.opened && cursor == 0 && query == "Example");
                self.calls.push("search");
                Reply::Page(results(vec![candidate(
                    OTHER,
                    connector::Behavior::Anywhere,
                )]))
            }
            Request::Names(items) => {
                assert!(self.opened && items.len() == if self.duplicate { 2 } else { 1 });
                self.calls.push("name");
                Reply::Names(vec![Some("synthetic user".into()); items.len()])
            }
            Request::Get {
                url,
                roles,
                fill_once,
                ..
            } => {
                assert!(
                    self.opened
                        && url == ORIGIN
                        && fill_once.as_deref() == (!self.matched).then_some(OTHER)
                );
                self.calls.push("get");
                if self.no_code {
                    assert_eq!(roles, [connector::Role::Otp]);
                    let id = self.calls.len() as u64;
                    self.pending = Some((id, Err(connector::Error::Unavailable)));
                    return Ok(id);
                }
                Reply::Values(
                    roles
                        .into_iter()
                        .map(|r| (r, connector::Secret::new(b"synthetic".to_vec()).unwrap()))
                        .collect(),
                )
            }
            Request::Save {
                vault,
                url,
                title,
                username,
                password,
            } => {
                assert!(
                    self.opened && url == ORIGIN && vault == "fixture" && title == "shop.test:8443"
                );
                assert_eq!(username, "fixture");
                if self.suggested {
                    assert_eq!(password.expose().len(), 20);
                } else {
                    assert!(password.expose() == b"synthetic");
                }
                self.calls.push("save");
                Reply::Saved(reference())
            }
            _ => panic!("unexpected connector action"),
        };
        let id = self.calls.len() as u64;
        self.pending = Some((id, Ok(reply)));
        Ok(id)
    }
}

fn vault() -> connector::Vault {
    connector::Vault {
        id: "fixture".into(),
        label: "Example vault".into(),
    }
}
fn reference() -> connector::ItemRef {
    connector::ItemRef {
        vault: "fixture".into(),
        item: "item".into(),
        snapshot: 1,
    }
}
fn candidate(origin: &str, behavior: connector::Behavior) -> connector::Candidate {
    connector::Candidate {
        reference: reference(),
        title: "Example login".into(),
        vault_label: vault().label,
        sites: vec![connector::Site {
            origin: origin.into(),
            behavior,
        }],
    }
}
fn results(items: Vec<connector::Candidate>) -> connector::Page {
    connector::Page { items, next: None }
}
fn target(generation: u64, signup: bool) -> forms::Target {
    use forms::Role::*;
    let roles = if signup {
        [NewPassword, Confirmation]
    } else {
        [Username, CurrentPassword]
    };
    forms::Target {
        document: forms::Document {
            generation,
            top: 2,
            frame: 2,
            frame_id: 0,
            top_origin: ORIGIN.into(),
            origin: ORIGIN.into(),
        },
        revision: 1,
        id: 2,
        purpose: if signup {
            forms::Purpose::NewAccount
        } else {
            forms::Purpose::SignIn
        },
        fields: roles
            .into_iter()
            .enumerate()
            .map(|(i, role)| forms::Field {
                id: i as u64 + 1,
                role,
                min: None,
                max: None,
                patterned: false,
            })
            .collect(),
    }
}

#[test]
fn confirmation_saves_before_filling_and_never_retries_an_unknown_write() {
    for confirmed in [false, true] {
        let target = target(3, true);
        let mut op = Operation::new(
            4,
            target.clone(),
            Mode::Suggest,
            Intent::Save {
                account: Id::from_u128(1),
                vault: vault(),
                username: Some("fixture".into()),
            },
        );
        assert!(matches!(
            op.start(),
            Effect::Engine(Command::Prepare { .. })
        ));
        let prepared = || Event::Prepared {
            ticket: 4,
            target: target.clone(),
        };
        let Effect::Helper(_, Request::Save { password, url, .. }) =
            op.engine(prepared(), &List::default())
        else {
            panic!("expected save")
        };
        assert_eq!(url, ORIGIN);
        assert!(matches!(
            op.engine(prepared(), &List::default()),
            Effect::Wait
        ));
        if confirmed {
            let Effect::Engine(Command::Fill {
                ticket: 4, values, ..
            }) = op.helper(Ok(Reply::Saved(reference())))
            else {
                panic!("expected fill")
            };
            assert!(
                values.len() == 2 && values.iter().all(|(_, v)| v.expose() == password.expose())
            );
        } else {
            assert!(matches!(
                op.helper(Err(connector::Error::Timeout)),
                Effect::Failed(UNKNOWN)
            ));
        }
        assert!(matches!(
            op.helper(Ok(Reply::Saved(reference()))),
            Effect::Failed(_)
        ));
    }
}

#[test]
fn capture_requires_the_same_ticket_and_uses_only_the_intended_password() {
    let source = target(1, false);
    let mut op = Operation::new(
        3,
        source.clone(),
        Mode::Capture,
        Intent::Save {
            account: Id::from_u128(2),
            vault: vault(),
            username: None,
        },
    );
    assert!(matches!(
        op.start(),
        Effect::Engine(Command::Capture { .. })
    ));
    let list = List::default();
    let submitted = |ticket| Event::Submitted {
        ticket,
        source: source.clone(),
    };
    assert!(matches!(op.engine(submitted(4), &list), Effect::Wait));
    assert!(matches!(
        op.engine(submitted(3), &list),
        Effect::Engine(Command::Take { ticket: 3 })
    ));
    assert!(matches!(op.engine(submitted(3), &list), Effect::Wait));
    let typed = || Event::Values {
        ticket: 3,
        values: vec![
            (
                forms::Role::Username,
                forms::Secret::new(b"fixture".to_vec()).unwrap(),
            ),
            (
                forms::Role::CurrentPassword,
                forms::Secret::new(b"synthetic".to_vec()).unwrap(),
            ),
        ],
    };
    assert!(matches!(
        op.engine(typed(), &list),
        Effect::Helper(_, Request::Save { .. })
    ));
    assert!(matches!(op.engine(typed(), &list), Effect::Wait));
    assert!(matches!(
        op.helper(Ok(Reply::Saved(reference()))),
        Effect::Finished(_)
    ));
}

struct Memory;
impl mellow_session::DeviceStorage for Memory {
    fn protect(&self, _: String, key: Vec<u8>) -> Option<Vec<u8>> {
        Some(key)
    }
    fn recover(&self, _: String, key: Vec<u8>) -> Option<Vec<u8>> {
        Some(key)
    }
}

/// How the page answers a fill.
#[derive(Default, Clone, Copy)]
enum Fill {
    #[default]
    All,
    Fewer,
    Refuse(forms::Reason),
    Silent,
}

#[derive(Default, Clone)]
struct FakePage {
    events: Arc<Mutex<Vec<WebEvent>>>,
    forms: Arc<Mutex<Vec<Event>>>,
    filled: Arc<Mutex<Vec<Vec<forms::Role>>>>,
    signup: Arc<Mutex<bool>>,
    code: Arc<Mutex<bool>>,
    viewport: Arc<Mutex<(u32, u32)>>,
    fill: Arc<Mutex<Fill>>,
    submit_watches: Arc<Mutex<u32>>,
    takes: Arc<Mutex<u32>>,
    bound_writes: Arc<Mutex<bool>>,
}
impl Host for FakePage {
    fn ladybird_fill(&self) -> bool {
        *self.bound_writes.lock().unwrap()
    }
    fn frozen(&self) -> bool {
        false
    }
    fn freeze(&self, _: bool) {}
    fn stop(&self) {}
    fn send(&mut self, _: Input) {}
    fn web(&self, action: WebAction) {
        assert!(!action.keyboard_input());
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
    fn form_events(&self) -> Vec<Event> {
        std::mem::take(&mut *self.forms.lock().unwrap())
    }
    fn forms(&self, command: Command) -> bool {
        let mut events = self.forms.lock().unwrap();
        match command {
            Command::Watch {
                generation,
                forms: true,
                submits,
            } => {
                let mut t = target(generation, *self.signup.lock().unwrap());
                if *self.code.lock().unwrap() {
                    t.purpose = forms::Purpose::Code;
                    t.fields.truncate(1);
                    t.fields[0].role = forms::Role::Code;
                }
                events.push(Event::Capabilities(forms::Capabilities {
                    fill: true,
                    submits,
                    ..Default::default()
                }));
                let doc = t.document.clone();
                events.push(Event::Forms {
                    document: t.document,
                    revision: t.revision,
                    forms: vec![forms::Form {
                        id: t.id,
                        purpose: t.purpose,
                        fields: t.fields,
                        focused: Some(1),
                    }],
                    overflow: false,
                });
                let (view_width, view_height) = *self.viewport.lock().unwrap();
                if view_width > 0 {
                    events.push(Event::Field(forms::FieldBox {
                        document: doc,
                        revision: 1,
                        field: 1,
                        x: 100,
                        y: 160,
                        width: 280,
                        height: 30,
                        view_width,
                        view_height,
                    }));
                }
                if submits {
                    *self.submit_watches.lock().unwrap() += 1;
                    events.push(Event::Submitted {
                        ticket: 77,
                        source: target(generation, false),
                    });
                }
            }
            Command::Watch {
                generation,
                submits: true,
                ..
            } => {
                *self.submit_watches.lock().unwrap() += 1;
                events.push(Event::Capabilities(forms::Capabilities {
                    submits: true,
                    ..Default::default()
                }));
                events.push(Event::Submitted {
                    ticket: 77,
                    source: target(generation, false),
                });
            }
            Command::Take { ticket } => {
                assert_eq!(ticket, 77);
                *self.takes.lock().unwrap() += 1;
                events.push(Event::Values {
                    ticket,
                    values: vec![
                        (
                            forms::Role::Username,
                            forms::Secret::new(b"fixture".to_vec()).unwrap(),
                        ),
                        (
                            forms::Role::CurrentPassword,
                            forms::Secret::new(b"synthetic".to_vec()).unwrap(),
                        ),
                    ],
                });
            }
            Command::Prepare { ticket, target } => events.push(Event::Prepared { ticket, target }),
            Command::Fill {
                ticket,
                target,
                values,
            } => {
                assert_eq!(target.document.origin, ORIGIN);
                if *self.code.lock().unwrap() {
                    assert_eq!(values.len(), 1);
                    assert_eq!(values[0].0, forms::Role::Code);
                } else {
                    assert_eq!(values.len(), 2);
                }
                let mut roles = target.roles();
                match *self.fill.lock().unwrap() {
                    Fill::All => {}
                    Fill::Fewer => roles.truncate(1),
                    Fill::Refuse(reason) => {
                        events.push(Event::Refused { ticket, reason });
                        return true;
                    }
                    Fill::Silent => return true,
                }
                self.filled.lock().unwrap().push(roles.clone());
                events.push(Event::Filled { ticket, roles });
            }
            Command::Drop { .. } | Command::Watch { .. } => events.clear(),
            _ => panic!("unexpected adapter command"),
        }
        true
    }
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
        app.reload();
        app
    }
    fn edit<T>(&mut self, f: impl FnOnce(&mut Browser, &mut Window, &mut Cx) -> T) -> T {
        let value = self.window.update(&mut self.cx, f).unwrap();
        self.cx.run_until_parked();
        value
    }
    fn reload(&mut self) {
        self.page.events.lock().unwrap().extend([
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
        self.settle();
    }
    fn view(&self) -> VisualTestContext {
        VisualTestContext::from_window(self.window.into(), &self.cx)
    }
    fn settle(&mut self) {
        for _ in 0..5 {
            self.cx.executor().advance_clock(Duration::from_millis(55));
            self.cx.run_until_parked()
        }
    }
    fn keys(&mut self, keys: &str) {
        self.view().simulate_keystrokes(keys);
        self.settle();
    }
    fn setup(&mut self) {
        assert!(self.edit(|this, _, _| matches!(this.password_menu(), Some(Panel::Passwords(_)))));
        self.edit(|this, _, _| {
            this.core
                .add_password_account(Some("Synthetic".into()))
                .unwrap()
        });
        self.settle();
        assert!(self.edit(
            |this, _, _| this.native_menu().is_some() && this.passwords.worker.calls.is_empty()
        ));
    }
    fn confirm(&mut self) {
        self.edit(|this, _, _| {
            let a = this
                .core
                .password_settings(&this.sidebar.space_id)
                .unwrap()
                .accounts
                .remove(0);
            this.core
                .confirm_password_account(a.id, a.revision)
                .unwrap();
        });
        self.settle();
    }
    /// Runs a row of the screen that is showing, as a click on it would.
    fn act(&mut self, action: Action) {
        self.edit(move |this, w, cx| {
            let screen = this.passwords.panel.as_ref().unwrap().screen;
            this.run(super::Op::Password(screen, action), w, cx)
        });
        self.settle();
    }
    fn highlighted(&mut self) -> String {
        self.edit(|this, _, _| {
            let items = this.login_items();
            this.pointer
                .find(&items)
                .map(|i| items[i].label.clone())
                .unwrap_or_default()
        })
    }
    fn calls(&mut self) -> Vec<&'static str> {
        self.edit(|this, _, _| this.passwords.worker.calls.clone())
    }
    /// The page reports its form again after a change.
    fn report(&mut self, revision: u64) {
        let (generation, signup) = (
            self.edit(|this, _, _| this.passwords.panel.as_ref().unwrap().generation),
            *self.page.signup.lock().unwrap(),
        );
        let t = target(generation, signup);
        self.page.forms.lock().unwrap().push(Event::Forms {
            document: t.document,
            revision,
            forms: vec![forms::Form {
                id: t.id,
                purpose: t.purpose,
                fields: t.fields,
                focused: Some(1),
            }],
            overflow: false,
        });
        self.settle();
    }
    /// From a sign-up form to the confirmation of “Save and fill”.
    fn suggest(&mut self) {
        *self.page.signup.lock().unwrap() = true;
        self.setup();
        self.confirm();
        self.edit(|this, _, _| this.passwords.worker.suggested = true);
        self.keys("ctrl-shift-p");
        self.act(Action::Suggest);
        self.view().simulate_input("fixture");
        self.keys("enter");
        let account = self.edit(|this, _, _| {
            let view = this.passwords.panel.as_ref().unwrap();
            assert!(matches!(view.stage, Stage::Vaults));
            view.list.accounts[0].id
        });
        self.act(Action::Vault(account, 0));
        assert_eq!(self.calls(), ["open"]);
    }
    fn search(&mut self) {
        self.keys("ctrl-shift-p");
        self.keys("down enter");
        self.keys("down enter");
        self.view().simulate_input("Example");
        self.keys("enter");
        assert!(self.edit(|this, _, _| {
            this.login_items()
                .iter()
                .any(|entry| entry.label.contains("Example login"))
        }));
        self.keys("down enter");
        assert!(self.edit(|this, _, _| matches!(
            this.passwords.panel.as_ref().unwrap().stage,
            Stage::Once(_)
        )));
    }
}

#[test]
#[cfg(debug_assertions)]
fn key_button_opens_without_a_match_and_cancel_is_the_default() {
    let mut app = WindowTest::new();
    app.setup();
    let mut view = app.view();
    let button = view.debug_bounds("logins").expect("key button");
    view.simulate_click(button.center(), Default::default());
    app.settle();
    assert!(app.edit(|this, _, _| {
        this.login_items()
            .iter()
            .any(|entry| entry.label == "Choose a login…")
    }));
    app.keys("enter");
    assert!(app.edit(
        |this, _, _| this.passwords.panel.is_none() && this.passwords.worker.calls.is_empty()
    ));
}

#[test]
fn manual_search_needs_a_separate_confirmation_naming_both_origins() {
    let mut app = WindowTest::new();
    app.setup();
    app.search();
    app.edit(|this, _, _| {
        let (_, detail) = this.login_header();
        assert!(detail.contains(ORIGIN) && detail.contains(OTHER));
        let items = this.login_items();
        assert_eq!(this.pointer.find(&items), Some(0));
        assert_eq!(items[0].label, "Cancel");
        assert_eq!(items[1].label, "Fill once");
        assert_eq!(this.passwords.worker.calls, ["open", "search", "name"]);
    });
    app.keys("down enter");
    assert_eq!(
        *app.page.filled.lock().unwrap(),
        [vec![forms::Role::Username, forms::Role::CurrentPassword]]
    );
    assert!(app.edit(|this, _, _| this.passwords.panel.is_none()));
}

#[test]
fn same_url_replacement_or_lock_revokes_a_pending_read() {
    for lock in [false, true] {
        let mut app = WindowTest::new();
        app.setup();
        app.search();
        app.edit(|this, _, _| this.passwords.worker.hold = true);
        app.keys("down enter");
        assert!(app.edit(|this, _, _| this.passwords.worker.pending.is_some()));
        if lock {
            app.edit(|this, _, cx| this.lock_session(cx));
        } else {
            app.reload()
        }
        app.edit(|this, _, _| {
            assert!(this.passwords.panel.is_none() && this.passwords.worker.pending.is_none());
            this.passwords.worker.hold = false;
        });
        app.settle();
        assert!(app.page.filled.lock().unwrap().is_empty());
    }
}

#[test]
fn sites_require_a_positive_match_or_an_explicitly_permitted_exception() {
    use connector::Behavior::*;
    let id = Id::from_u128(1);
    let dest = policy::destination(ORIGIN).unwrap();
    for (search, origin, rule, count, once) in [
        (false, OTHER, Anywhere, 0, false),
        (true, OTHER, Never, 0, false),
        (true, OTHER, Exact, 0, false),
        (true, OTHER, Anywhere, 1, true),
        (false, ORIGIN, Exact, 1, false),
        (true, ORIGIN, Exact, 1, false),
    ] {
        let mut list = List::default();
        list.accounts.push(super::list::Account {
            id,
            name: "Fixture".into(),
            opened: true,
            partial: false,
            next: None,
            problem: None,
            vaults: vec![vault()],
        });
        if search {
            list.query = Some("Example".into())
        }
        let page = results(vec![candidate(origin, rule), candidate(origin, rule)]);
        list.receive(id, super::Read::More(0), Ok(Reply::Page(page)), &dest);
        assert_eq!(list.rows.len(), count);
        assert_eq!(list.rows.first().is_some_and(|r| r.once.is_some()), once);
    }
}

#[test]
fn late_rows_follow_the_highlighted_identity_without_a_cached_title() {
    let entry = |id, label| {
        super::Entry::new(
            "key-round",
            label,
            super::Op::Password(2, Action::Select(id)),
        )
    };
    let before = [entry(1, "Same"), entry(2, "Same")];
    let mut choice = super::choice::Choice::default();
    choice.pick(&before, 1);
    let after = [entry(2, "Renamed"), entry(3, "Same"), entry(1, "Same")];
    assert_eq!(choice.find(&after), Some(0));
    assert!(matches!(
        choice.op(&after),
        super::Op::Password(2, Action::Select(2))
    ));
    assert!(choice.find(&after[1..]).is_none());
    assert!(
        choice
            .find(&[super::Entry::new(
                "key-round",
                "Same",
                super::Op::Password(3, Action::Select(2))
            )])
            .is_none()
    );
}

#[test]
fn a_new_invocation_refreshes_the_account_and_cannot_reuse_old_rows() {
    let mut app = WindowTest::new();
    app.setup();
    app.search();
    app.keys("enter");
    assert!(app.edit(|this, _, _| this.passwords.panel.is_none() && !this.passwords.worker.opened));
    app.keys("ctrl-shift-p");
    app.edit(|this, _, _| {
        assert_eq!(
            this.passwords.worker.calls,
            ["open", "search", "name", "open"]
        );
        assert!(this.passwords.panel.as_ref().unwrap().list.rows.is_empty());
        assert!(this.login_header().1.contains("No logins"));
        assert!(
            !this
                .login_items()
                .iter()
                .any(|e| e.name().contains("synthetic user"))
        );
    });
}

#[test]
fn revoke_during_search_clears_the_panel_without_contacting_another_account() {
    let mut app = WindowTest::new();
    app.setup();
    app.search();
    app.edit(|this, _, _| {
        let space = &this.sidebar.space_id;
        let settings = this.core.password_settings(space).unwrap();
        this.core
            .set_password_access(
                space,
                settings.revision,
                mellow_session::PasswordAccess::Off,
            )
            .unwrap();
    });
    app.settle();
    app.edit(|this, _, _| {
        assert!(this.passwords.panel.is_none() && this.native_menu().is_none());
        assert!(matches!(this.password_menu(), Some(Panel::Passwords(_))));
        assert_eq!(this.passwords.worker.calls, ["open", "search", "name"]);
    });
}

#[test]
fn opt_in_question_never_reads_or_saves_without_an_explicit_destination() {
    let mut app = WindowTest::new();
    app.setup();
    app.edit(|this, _, _| {
        assert!(this.passwords.worker.calls.is_empty());
        let a = this
            .core
            .password_settings(&this.sidebar.space_id)
            .unwrap()
            .accounts
            .remove(0);
        this.core
            .confirm_password_account(a.id, a.revision)
            .unwrap();
        this.core.set_password_suggestions(true).unwrap();
    });
    app.settle();
    app.edit(|this, w, cx| {
        assert!(this.save_question(cx).is_some());
        assert!(this.passwords.worker.calls.is_empty());
        this.run(
            super::Op::SaveOffer(this.passwords.serial, 77, super::Answer::Save),
            w,
            cx,
        );
    });
    app.settle();
    app.keys("down enter");
    assert!(app.edit(|this, _, _| matches!(
        this.passwords.panel.as_ref().map(|p| &p.stage),
        Some(Stage::Review(..))
    ) && this.passwords.worker.calls == ["open"]));
    assert_eq!(*app.page.takes.lock().unwrap(), 0);
    app.keys("down enter");
    assert_eq!(*app.page.takes.lock().unwrap(), 1);
    assert!(app.edit(|this, _, _| this.passwords.worker.calls == ["open", "save"]));
    assert!(app.page.filled.lock().unwrap().is_empty());
}

#[test]
fn declining_a_save_never_takes_the_login_or_opens_an_account() {
    for answer in [super::Answer::Skip, super::Answer::Never] {
        let mut app = WindowTest::new();
        app.setup();
        app.confirm();
        app.edit(|this, _, _| this.core.set_password_suggestions(true).unwrap());
        app.settle();
        let original = app.edit(|this, w, cx| {
            assert!(this.save_question(cx).is_some());
            let generation = this.passwords.serial;
            this.run(super::Op::SaveOffer(generation, 77, answer), w, cx);
            generation
        });
        app.settle();
        app.reload();
        app.edit(|this, w, cx| {
            // The test page emits a fresh offer on every new watch.
            assert_eq!(
                this.save_question(cx).is_some(),
                answer == super::Answer::Skip
            );
            this.run(
                super::Op::SaveOffer(original, 77, super::Answer::Save),
                w,
                cx,
            );
        });
        app.settle();
        app.edit(|this, _, _| {
            assert!(this.passwords.worker.calls.is_empty());
            assert!(this.passwords.panel.is_none());
        });
        assert_eq!(*app.page.takes.lock().unwrap(), 0);
    }
}

#[test]
fn same_document_history_keeps_the_offer_but_a_reload_replaces_the_watch() {
    let mut app = WindowTest::new();
    app.setup();
    app.confirm();
    app.edit(|this, _, _| this.core.set_password_suggestions(true).unwrap());
    app.settle();
    let first = app.edit(|this, _, cx| {
        assert!(this.save_question(cx).is_some());
        this.passwords.serial
    });
    let loading = |running| WebEvent::Loading {
        running,
        back: true,
        forward: false,
    };
    app.page.events.lock().unwrap().push(loading(true));
    app.settle();
    assert!(app.edit(|this, _, cx| this.save_question(cx).is_none()));
    app.page.events.lock().unwrap().extend([
        WebEvent::Address {
            url: format!("{ORIGIN}/welcome"),
            share: true,
            same_document: true,
        },
        loading(false),
    ]);
    app.settle();
    app.edit(|this, _, cx| {
        assert!(this.save_question(cx).is_some());
        assert_eq!(first, this.passwords.serial);
        assert!(this.passwords.worker.calls.is_empty());
    });
    assert_eq!(*app.page.submit_watches.lock().unwrap(), 1);
    app.reload();
    app.edit(|this, _, cx| {
        assert_ne!(first, this.passwords.serial);
        assert!(this.save_question(cx).is_some());
        assert!(this.passwords.worker.calls.is_empty());
    });
}

#[test]
fn focus_loss_discards_read_instead_of_filling_on_return() {
    let mut app = WindowTest::new();
    app.setup();
    app.search();
    app.edit(|this, _, _| this.passwords.worker.hold = true);
    app.keys("down enter");
    app.edit(|this, _, _| {
        assert!(this.passwords.worker.pending.is_some());
        this.pause_passwords(false);
        this.passwords.worker.hold = false;
        assert!(this.passwords.panel.is_none() && this.passwords.worker.pending.is_none());
    });
    app.settle();
    assert!(app.page.filled.lock().unwrap().is_empty());
}

#[test]
fn a_new_form_cannot_inherit_the_confirmation() {
    let mut app = WindowTest::new();
    app.setup();
    app.search();
    let (generation, screen) = app.edit(|this, _, _| {
        let view = this.passwords.panel.as_ref().unwrap();
        (view.generation, view.screen)
    });
    app.page.forms.lock().unwrap().push(Event::Forms {
        document: target(generation, false).document,
        revision: 2,
        forms: vec![],
        overflow: false,
    });
    app.settle();
    app.edit(|this, w, cx| {
        this.run(super::Op::Password(screen, Action::Once(1)), w, cx);
        assert!(matches!(
            this.passwords.panel.as_ref().unwrap().stage,
            Stage::Result(_)
        ));
        assert_eq!(this.passwords.worker.calls, ["open", "search", "name"]);
    });
    assert!(app.page.filled.lock().unwrap().is_empty());
}

#[test]
fn opening_refreshes_confirmed_accounts_but_only_a_selection_requests_values() {
    let mut app = WindowTest::new();
    app.setup();
    app.edit(|this, _, _| {
        let a = this
            .core
            .password_settings(&this.sidebar.space_id)
            .unwrap()
            .accounts
            .remove(0);
        this.core
            .confirm_password_account(a.id, a.revision)
            .unwrap();
        this.passwords.worker.matched = true;
    });
    app.settle();
    assert!(app.edit(|this, _, _| this.passwords.worker.calls.is_empty()));
    app.keys("ctrl-shift-p");
    assert!(app.edit(|this, _, _| this.passwords.worker.calls == ["open", "name"]));
    assert!(app.page.filled.lock().unwrap().is_empty());
    app.keys("down enter");
    assert!(app.edit(|this, _, _| this.passwords.worker.calls == ["open", "name", "get"]));
    assert_eq!(app.page.filled.lock().unwrap().len(), 1);
}

#[test]
fn duplicate_names_are_scoped_to_their_account_even_if_another_vault_failed() {
    let mut list = List::default();
    let dest = policy::destination(ORIGIN).unwrap();
    for n in 1..=2 {
        let id = Id::from_u128(n);
        list.accounts.push(super::list::Account {
            id,
            name: "Fixture".into(),
            opened: false,
            partial: false,
            next: None,
            problem: None,
            vaults: vec![],
        });
        list.receive(
            id,
            super::Read::Open,
            Ok(Reply::Opened {
                load: connector::Load {
                    vaults: vec![vault()],
                    partial: n == 2,
                },
                page: results(vec![candidate(ORIGIN, connector::Behavior::Exact)]),
            }),
            &dest,
        );
    }
    while let Some((id, read, _)) = list.next_read(ORIGIN) {
        list.receive(
            id,
            read,
            Ok(Reply::Names(vec![Some("fixture".into())])),
            &dest,
        );
    }
    assert_eq!(list.rows.len(), 2);
    assert!(!list.complete());
    assert!(list.rows[0].identity() != list.rows[1].identity());
}

#[test]
fn unavailable_engines_do_not_offer_an_account_prompt() {
    let mut app = WindowTest::new();
    app.setup();
    app.edit(|this, _, _| {
        this.page_mut().unwrap().engine = "Ladybird";
        assert!(this.native_menu().is_none());
        assert!(this.passwords.worker.calls.is_empty());
    });
}

#[test]
fn ladybird_requires_bound_writes_before_offering_logins() {
    let mut app = WindowTest::new();
    app.setup();
    app.confirm();
    app.edit(|this, _, _| {
        this.page_mut().unwrap().engine = "Ladybird";
        this.core.set_password_suggestions(true).unwrap();
    });
    app.settle();
    assert!(app.edit(|this, _, _| this.native_menu().is_none()));
    *app.page.bound_writes.lock().unwrap() = true;
    app.settle();
    app.edit(|this, _, _| {
        assert!(this.native_menu().is_some());
        assert!(this.passwords.worker.calls.is_empty());
    });
    assert_eq!(*app.page.submit_watches.lock().unwrap(), 0);
    *app.page.bound_writes.lock().unwrap() = false;
    assert!(app.edit(|this, _, _| this.native_menu().is_none()));
}

#[test]
fn the_save_switch_needs_a_helper_to_enable_but_not_to_disable() {
    let mut app = WindowTest::new();
    app.setup();
    let visible = |app: &mut WindowTest| {
        app.edit(|this, _, _| {
            this.password_settings_items(&super::Screen::Settings)
                .iter()
                .any(|entry| entry.label == "Ask to save logins after I sign in")
        })
    };
    assert!(visible(&mut app));
    let _missing = NoHelper::new();
    assert!(!visible(&mut app));
    app.edit(|this, _, _| this.core.set_password_suggestions(true).unwrap());
    app.settle();
    assert!(visible(&mut app));
}

fn suggestion() -> Operation {
    let mut op = Operation::new(
        4,
        target(3, true),
        Mode::Suggest,
        Intent::Save {
            account: Id::from_u128(1),
            vault: vault(),
            username: Some("fixture".into()),
        },
    );
    op.start();
    let prepared = Event::Prepared {
        ticket: 4,
        target: target(3, true),
    };
    assert!(matches!(
        op.engine(prepared, &List::default()),
        Effect::Helper(_, Request::Save { .. })
    ));
    assert!(op.saved_vault().is_none());
    assert!(matches!(
        op.helper(Ok(Reply::Saved(reference()))),
        Effect::Engine(Command::Fill { .. })
    ));
    op
}

#[test]
fn every_ending_after_a_confirmed_save_names_the_vault_and_saves_only_once() {
    use forms::Reason::*;
    let filled = |roles| Event::Filled { ticket: 4, roles };
    let refused = |reason| Event::Refused { ticket: 4, reason };
    let all = target(3, true).roles();
    for (ending, status) in [
        (filled(all[..1].to_vec()), PARTIAL),
        (refused(Partial), PARTIAL),
        (refused(Stale), UNFILLED),
        (refused(Unsafe), UNFILLED),
    ] {
        let mut op = suggestion();
        assert_eq!(op.saved_vault(), Some("Example vault"));
        let Effect::Finished(message) = op.engine(ending, &List::default()) else {
            panic!("expected the vault in the result")
        };
        assert!(message.starts_with("Saved in ") && message.contains("Example vault"));
        assert!(message.ends_with(status));
        // The operation is over. Nothing left in it can write or fill again.
        assert!(op.saved_vault().is_none() && !op.writing());
        for late in [
            Event::Prepared {
                ticket: 4,
                target: target(3, true),
            },
            filled(all.clone()),
            refused(Partial),
        ] {
            assert!(!matches!(
                op.engine(late, &List::default()),
                Effect::Helper(..) | Effect::Engine(_)
            ));
        }
        assert!(matches!(
            op.helper(Ok(Reply::Saved(reference()))),
            Effect::Failed(_)
        ));
    }
    let mut op = suggestion();
    let Effect::Finished(message) = op.engine(filled(all), &List::default()) else {
        panic!("expected a complete fill")
    };
    assert!(message.ends_with("and filled") && !message.contains(PARTIAL));
}

#[test]
fn a_partial_fill_of_a_saved_login_stays_a_plain_warning() {
    let id = Id::from_u128(1);
    let dest = policy::destination(ORIGIN).unwrap();
    let mut list = List::default();
    list.accounts.push(super::list::Account {
        id,
        name: "Fixture".into(),
        opened: true,
        partial: false,
        next: None,
        problem: None,
        vaults: vec![vault()],
    });
    let page = results(vec![candidate(ORIGIN, connector::Behavior::Exact)]);
    list.receive(id, Read::More(0), Ok(Reply::Page(page)), &dest);
    let form = target(3, false);
    for refused in [false, true] {
        let row = list.rows[0].id;
        let mut op = Operation::new(
            4,
            form.clone(),
            Mode::Login,
            Intent::Fill { row, once: None },
        );
        op.start();
        let prepared = Event::Prepared {
            ticket: 4,
            target: form.clone(),
        };
        let Effect::Helper(_, Request::Get { roles, .. }) = op.engine(prepared, &list) else {
            panic!("expected a read")
        };
        let values = roles
            .into_iter()
            .map(|r| (r, connector::Secret::new(b"synthetic".to_vec()).unwrap()))
            .collect();
        assert!(matches!(
            op.helper(Ok(Reply::Values(values))),
            Effect::Engine(Command::Fill { .. })
        ));
        assert!(op.saved_vault().is_none());
        let ending = if refused {
            Event::Refused {
                ticket: 4,
                reason: forms::Reason::Partial,
            }
        } else {
            Event::Filled {
                ticket: 4,
                roles: vec![forms::Role::Username],
            }
        };
        assert!(matches!(op.engine(ending, &list), Effect::Failed(PARTIAL)));
    }
}

#[test]
fn save_and_fill_shows_the_vault_with_the_state_of_the_form() {
    use forms::Reason;
    for (fill, status) in [
        (Fill::Fewer, PARTIAL),
        (Fill::Refuse(Reason::Partial), PARTIAL),
        (Fill::Refuse(Reason::Stale), UNFILLED),
        // No answer to the fill before the page reports a different form.
        (Fill::Silent, UNCONFIRMED),
    ] {
        let mut app = WindowTest::new();
        app.suggest();
        *app.page.fill.lock().unwrap() = fill;
        app.act(Action::Save);
        if matches!(fill, Fill::Silent) {
            assert!(app.edit(|this, _, _| {
                let view = this.passwords.panel.as_ref().unwrap();
                matches!(&view.stage, Stage::Running(op) if op.saved_vault().is_some())
            }));
            app.report(2);
        }
        app.edit(|this, _, _| {
            let view = this.passwords.panel.as_ref().unwrap();
            assert!(matches!(view.stage, Stage::Result(_)));
            let (_, detail) = this.login_header();
            assert!(detail.contains("Saved in") && detail.contains("Example vault"));
            assert!(detail.ends_with(status), "{detail}");
        });
        // Later reports and replies belong to nothing. Going back to the
        // list reads it again and writes nothing.
        app.report(3);
        app.act(Action::Refresh);
        assert_eq!(app.calls(), ["open", "save", "open"]);
    }
}

#[test]
fn closing_before_the_fill_is_confirmed_still_reports_the_save() {
    let mut app = WindowTest::new();
    app.suggest();
    *app.page.fill.lock().unwrap() = Fill::Silent;
    app.act(Action::Save);
    app.keys("escape");
    app.edit(|this, _, _| {
        assert!(this.passwords.panel.is_none());
        let (message, _) = this.message.as_ref().expect("a notification");
        assert!(message.starts_with("Saved in 1Password.") && message.ends_with(UNCONFIRMED));
        assert!(!message.contains("Example vault"));
    });
    app.settle();
    assert_eq!(app.calls(), ["open", "save"]);
}

#[test]
fn a_busy_helper_is_named_and_asked_again_only_on_request() {
    let mut app = WindowTest::new();
    app.setup();
    app.confirm();
    app.edit(|this, _, _| this.passwords.worker.busy = true);
    app.keys("ctrl-shift-p");
    app.settle();
    app.edit(|this, _, _| {
        assert_eq!(this.passwords.worker.refused, 1);
        assert!(this.login_header().1.contains(BUSY));
        let items = this.login_items();
        for label in [
            format!("Connect {}", label("Synthetic")),
            "Choose a login…".into(),
        ] {
            assert!(items.iter().any(|entry| entry.label == label), "{label}");
        }
        this.passwords.worker.busy = false;
    });
    app.settle();
    assert!(app.calls().is_empty());
    let account = app.edit(|this, _, _| this.passwords.panel.as_ref().unwrap().list.accounts[0].id);
    app.act(Action::Connect(account));
    app.edit(|this, _, _| {
        assert_eq!(this.passwords.worker.calls, ["open"]);
        assert!(!this.login_header().1.contains(BUSY));
    });
}

#[test]
fn a_busy_helper_saves_nothing_and_says_why() {
    let mut app = WindowTest::new();
    app.suggest();
    app.edit(|this, _, _| this.passwords.worker.busy = true);
    app.act(Action::Save);
    app.edit(|this, _, _| {
        assert_eq!(this.login_header().1, BUSY);
        assert_eq!(this.passwords.worker.refused, 1);
        this.passwords.worker.busy = false;
    });
    app.settle();
    assert_eq!(app.calls(), ["open"]);
    assert!(app.page.filled.lock().unwrap().is_empty());
    assert!(BUSY != super::list::problem(connector::Error::Unavailable));
}

#[test]
fn choose_a_login_is_there_while_accounts_load_and_keeps_the_highlight() {
    let mut app = WindowTest::new();
    app.setup();
    app.confirm();
    app.edit(|this, _, _| {
        this.passwords.worker.matched = true;
        this.passwords.worker.hold = true;
    });
    app.keys("ctrl-shift-p");
    app.edit(|this, _, _| {
        assert!(this.passwords.panel.as_ref().unwrap().list.busy());
        let labels: Vec<_> = this.login_items().into_iter().map(|e| e.label).collect();
        assert_eq!(labels[..2], ["Cancel", "Choose a login…"]);
        assert!(!labels.iter().any(|label| label == "Refresh"));
    });
    assert_eq!(app.highlighted(), "Cancel");
    app.keys("down");
    assert_eq!(app.highlighted(), "Choose a login…");
    // Rows and the other actions arrive around the highlighted row.
    app.edit(|this, _, _| this.passwords.worker.hold = false);
    app.settle();
    app.edit(|this, _, _| {
        let labels: Vec<_> = this.login_items().into_iter().map(|e| e.label).collect();
        assert!(labels[1].contains("Example login") && labels.iter().any(|l| l == "Refresh"));
    });
    assert_eq!(app.highlighted(), "Choose a login…");
    // A late form report replaces the screen under it.
    let screen = app.edit(|this, _, _| this.passwords.panel.as_ref().unwrap().screen);
    app.report(2);
    assert!(app.edit(|this, _, _| this.passwords.panel.as_ref().unwrap().screen != screen));
    assert_eq!(app.highlighted(), "Choose a login…");
    app.keys("enter");
    assert!(
        app.edit(|this, _, _| matches!(this.editing, Some(Sheet::LoginInput(InputKind::Search))))
    );
    assert_eq!(app.calls(), ["open", "name"]);
}

#[test]
fn a_late_form_report_takes_the_highlight_off_a_login() {
    let mut app = WindowTest::new();
    app.setup();
    app.confirm();
    app.edit(|this, _, _| this.passwords.worker.matched = true);
    app.keys("ctrl-shift-p");
    app.keys("down");
    assert!(app.highlighted().contains("Example login"));
    app.report(2);
    assert_eq!(app.highlighted(), "Cancel");
    app.keys("enter");
    assert!(app.edit(|this, _, _| this.passwords.panel.is_none()));
    assert_eq!(app.calls(), ["open", "name"]);
    assert!(app.page.filled.lock().unwrap().is_empty());
}

#[test]
fn a_search_started_while_an_account_connects_reads_only_the_search() {
    let mut app = WindowTest::new();
    app.setup();
    app.confirm();
    app.edit(|this, _, _| {
        // The account has a login for this site that the search doesn’t ask for.
        this.passwords.worker.matched = true;
        this.passwords.worker.hold = true;
    });
    app.keys("ctrl-shift-p");
    app.act(Action::Search);
    app.view().simulate_input("Example");
    app.keys("enter");
    app.edit(|this, _, _| {
        let list = &this.passwords.panel.as_ref().unwrap().list;
        assert!(list.busy() && list.rows.is_empty() && list.query.is_some());
        assert_eq!(this.passwords.worker.calls, ["open"]);
        this.passwords.worker.hold = false;
    });
    app.settle();
    app.edit(|this, _, _| {
        assert_eq!(this.passwords.worker.calls, ["open", "search", "name"]);
        let list = &this.passwords.panel.as_ref().unwrap().list;
        assert!(list.complete() && list.rows.len() == 1);
        assert_eq!(list.rows[0].once.as_deref(), Some(OTHER));
    });
}

#[test]
fn a_search_drops_the_page_in_flight_and_keeps_waiting_accounts_in_line() {
    let (first, second) = (Id::from_u128(1), Id::from_u128(2));
    let dest = policy::destination(ORIGIN).unwrap();
    let site_match = || {
        Ok(Reply::Page(results(vec![candidate(
            ORIGIN,
            connector::Behavior::Exact,
        )])))
    };
    for failed in [false, true] {
        let mut list = List::default();
        for (id, opened) in [(first, true), (second, false)] {
            list.accounts.push(super::list::Account {
                id,
                name: "Fixture".into(),
                opened,
                partial: false,
                next: None,
                problem: None,
                vaults: vec![],
            });
        }
        list.reading = Some((7, first, Read::More(0)));
        list.queue.push_back((second, Read::Open));
        list.search(Some("Example".into()));
        assert!(matches!(
            list.queue.make_contiguous(),
            [(a, Read::More(0)), (b, Read::Open)] if *a == first && *b == second
        ));
        let (_, account, read) = list.reading.take().unwrap();
        assert!(matches!(read, Read::Dropped));
        let reply = if failed {
            Err(connector::Error::Timeout)
        } else {
            site_match()
        };
        list.receive(account, read, reply, &dest);
        assert!(list.rows.is_empty() && list.account(first).next.is_none());
        // After a failure nothing else is read for that account unasked.
        assert_eq!(list.account(first).problem.is_some(), failed);
        assert_eq!(list.queue.len(), if failed { 1 } else { 2 });
        assert!(matches!(list.queue.back(), Some((id, Read::Open)) if *id == second));
        // The same page is welcome when it answers the current list.
        if !failed {
            list.search(None);
            list.receive(first, Read::More(0), site_match(), &dest);
            assert_eq!(list.rows.len(), 1);
        }
    }
}

#[test]
fn without_the_helper_no_page_is_watched_for_a_sign_in() {
    let mut app = WindowTest::new();
    app.setup();
    app.confirm();
    let missing = NoHelper::new();
    app.edit(|this, _, _| this.core.set_password_suggestions(true).unwrap());
    app.settle();
    app.edit(|this, _, cx| {
        assert!(this.native_menu().is_none());
        assert!(this.passwords.observation.is_none() && this.save_question(cx).is_none());
    });
    assert_eq!(*app.page.submit_watches.lock().unwrap(), 0);
    assert!(app.page.forms.lock().unwrap().is_empty());
    // The same page and settings are watched once the helper is there.
    drop(missing);
    app.settle();
    assert!(app.edit(|this, _, cx| this.save_question(cx).is_some()));
    assert_eq!(*app.page.submit_watches.lock().unwrap(), 1);
    assert!(app.calls().is_empty());
}

#[test]
fn vault_progress_is_bound_to_the_open_and_never_selects_a_login() {
    let mut app = WindowTest::new();
    app.setup();
    app.confirm();
    app.edit(|this, _, _| this.passwords.worker.hold = true);
    app.keys("ctrl-shift-p");
    app.edit(|this, _, _| {
        let list = &this.passwords.panel.as_ref().unwrap().list;
        let (seq, account, _) = *list.reading.as_ref().unwrap();
        for (request, source) in [(seq + 1, account), (seq, Id::new_v4())] {
            this.passwords.worker.progress = Some((request, source, "Wrong vault".into()));
            this.poll_passwords();
            assert!(!this.login_header().1.contains("Wrong vault"));
        }
        this.passwords.worker.progress = Some((seq, account, "First vault".into()));
        this.poll_passwords();
        assert!(this.login_header().1.contains("First vault"));
        assert!(this.passwords.panel.as_ref().unwrap().list.rows.is_empty());
    });
    assert_eq!(app.highlighted(), "Cancel");
    assert_eq!(app.calls(), ["open"]);
    app.edit(|this, _, _| this.passwords.worker.hold = false);
    app.settle();
    app.edit(|this, _, _| assert!(!this.login_header().1.contains("First vault")));
    assert!(app.page.filled.lock().unwrap().is_empty());
}

#[test]
fn selecting_a_login_on_a_code_field_requests_only_the_code() {
    let mut app = WindowTest::new();
    app.setup();
    app.confirm();
    *app.page.code.lock().unwrap() = true;
    // The verification page was reached via a private form POST and redirect.
    app.page.events.lock().unwrap().extend([
        WebEvent::Loading {
            running: true,
            back: true,
            forward: false,
        },
        WebEvent::Address {
            url: format!("{ORIGIN}/verify"),
            share: false,
            same_document: false,
        },
        WebEvent::Loading {
            running: false,
            back: true,
            forward: false,
        },
    ]);
    app.settle();
    app.edit(|this, _, _| this.passwords.worker.matched = true);
    app.keys("ctrl-shift-p");
    app.edit(|this, _, _| {
        assert_eq!(this.login_header().0, "Fill one-time code");
        assert!(
            this.login_items()[1]
                .label
                .starts_with("Fill one-time code · ")
        );
        assert_eq!(this.passwords.worker.calls, ["open", "name"]);
    });
    app.keys("down enter");
    assert_eq!(*app.page.filled.lock().unwrap(), [vec![forms::Role::Code]]);
    app.edit(|this, _, _| assert_eq!(this.passwords.worker.calls, ["open", "name", "get"]));
}

#[test]
fn two_confirmed_accounts_open_only_the_one_chosen_even_on_refresh() {
    let mut app = WindowTest::new();
    app.setup();
    let chosen = app.edit(|this, _, _| {
        let id = this.core.add_password_account(Some("Work".into())).unwrap();
        let settings = this.core.password_settings(&this.sidebar.space_id).unwrap();
        for a in settings.accounts {
            this.core
                .confirm_password_account(a.id, a.revision)
                .unwrap();
        }
        id
    });
    app.settle();
    app.keys("ctrl-shift-p");
    app.edit(|this, _, _| {
        assert!(this.passwords.worker.calls.is_empty());
        assert_eq!(
            this.login_items()
                .iter()
                .filter(|e| matches!(e.op, super::Op::Password(_, Action::Connect(_))))
                .count(),
            2
        );
    });
    app.act(Action::Connect(chosen));
    app.act(Action::Refresh);
    app.edit(move |this, _, _| {
        assert_eq!(this.passwords.worker.requested, [chosen, chosen]);
        assert!(this.passwords.worker.calls.iter().all(|c| *c != "get"));
    });
    assert!(app.page.filled.lock().unwrap().is_empty());
}

#[test]
fn the_cache_chooser_changes_the_device_preference_and_clears_the_worker() {
    use mellow_session::PasswordCache::*;
    let mut app = WindowTest::new();
    app.setup();
    app.confirm();
    app.keys("ctrl-shift-p");
    app.edit(|this, _, _| {
        let read = |b: &Browser| b.core.password_settings(&b.sidebar.space_id).unwrap().cache;
        assert_eq!(read(this), Websites);
        assert!(this.passwords.worker.opened);
        this.dismiss();
        for choice in [Usernames, Off, Websites] {
            let entries = this.password_settings_items(&super::Screen::Cache);
            assert!(entries.iter().any(|e| matches!(e.op, super::Op::ConfigurePasswords(super::Setting::Cache(c)) if c == choice)));
            this.configure_passwords(super::Setting::Cache(choice), Default::default());
            assert_eq!(read(this), choice);
            assert!(!this.passwords.worker.opened);
        }
    })
}

fn two_accounts(code: bool) -> (WindowTest, Id) {
    let mut app = WindowTest::new();
    app.setup();
    *app.page.code.lock().unwrap() = code;
    let chosen = app.edit(|this, _, _| {
        let id = this.core.add_password_account(Some("Work".into())).unwrap();
        let settings = this.core.password_settings(&this.sidebar.space_id).unwrap();
        for a in settings.accounts {
            this.core
                .confirm_password_account(a.id, a.revision)
                .unwrap();
        }
        this.core
            .set_password_cache(mellow_session::PasswordCache::Usernames)
            .unwrap();
        this.passwords.worker.matched = true;
        id
    });
    app.settle();
    app.keys("ctrl-shift-p");
    (app, chosen)
}

#[test]
fn a_remembered_name_can_only_open_its_own_account() {
    let (mut app, chosen) = two_accounts(false);
    app.edit(move |this, _, _| {
        assert!(this.passwords.worker.calls.is_empty());
        let rows = this.login_items();
        assert_eq!(
            rows.iter().filter(|e| e.label.contains("old name")).count(),
            2
        );
        assert!(rows.iter().any(
            |e| matches!(e.op,super::Op::Password(_, Action::QuickFill(id, Some(0))) if id == chosen)
        ));
    });
    app.act(Action::QuickFill(chosen, Some(0)));
    app.edit(move |this, _, _| {
        assert_eq!(this.passwords.worker.requested, [chosen]);
        assert_eq!(this.passwords.worker.calls, ["open", "name"]);
        assert!(
            this.login_items()
                .iter()
                .any(|e| e.note.contains("synthetic user"))
        );
    });
    assert!(app.page.filled.lock().unwrap().is_empty());
}

#[test]
#[cfg(debug_assertions)]
fn the_background_field_watch_shows_an_icon_without_an_account_request() {
    let mut app = WindowTest::new();
    let size = app.edit(|this, _, _| this.rectangles().remove(0).1.size);
    *app.page.viewport.lock().unwrap() =
        (f32::from(size.width) as u32, f32::from(size.height) as u32);
    app.setup();
    app.confirm();
    app.settle();
    assert!(app.view().debug_bounds("field-logins").is_some());
    assert_eq!(*app.page.submit_watches.lock().unwrap(), 0);
    app.edit(|this, _, _| assert!(this.passwords.worker.calls.is_empty()));
}

#[test]
fn one_click_fills_the_unique_live_match_in_only_the_chosen_account() {
    for code in [false, true] {
        for names in [false, true] {
            let (mut app, chosen) = two_accounts(code);
            app.edit(|this, _, _| {
                let hints = &mut this.passwords.panel.as_mut().unwrap().hints;
                hints.insert(
                    chosen,
                    if names {
                        vec!["synthetic user".into()]
                    } else {
                        vec![]
                    },
                );
            });
            app.act(Action::QuickFill(chosen, names.then_some(0)));
            app.settle();
            app.edit(|this, _, _| {
                assert_eq!(this.passwords.worker.requested, [chosen]);
                assert_eq!(this.passwords.worker.calls, ["open", "name", "get"]);
                assert!(this.passwords.panel.is_none());
                assert_eq!(this.passwords.continuation.is_some(), !code);
            });
            let expected = if code {
                vec![forms::Role::Code]
            } else {
                vec![forms::Role::Username, forms::Role::CurrentPassword]
            };
            assert_eq!(*app.page.filled.lock().unwrap(), [expected]);
        }
    }
}

#[test]
fn duplicate_names_and_lost_focus_never_trigger_a_quick_fill() {
    for duplicate in [true, false] {
        let (mut app, chosen) = two_accounts(true);
        app.edit(|this, _, _| {
            this.passwords
                .panel
                .as_mut()
                .unwrap()
                .hints
                .insert(chosen, vec!["synthetic user".into()]);
            this.passwords.worker.duplicate = duplicate;
            this.passwords.worker.hold = !duplicate;
        });
        app.act(Action::QuickFill(chosen, Some(0)));
        if !duplicate {
            app.edit(|this, _, _| {
                this.pause_passwords(false);
                this.passwords.worker.hold = false;
            });
        }
        app.settle();
        app.edit(|this, _, _| {
            assert_eq!(this.passwords.worker.calls, ["open", "name"]);
            assert!(matches!(
                this.passwords.panel.as_ref().unwrap().stage,
                Stage::Browse
            ));
        });
        assert!(app.page.filled.lock().unwrap().is_empty());
    }
}

#[test]
fn a_missing_code_is_reported_in_the_panel() {
    let (mut app, chosen) = two_accounts(true);
    app.edit(|this, _, _| {
        this.passwords
            .panel
            .as_mut()
            .unwrap()
            .hints
            .insert(chosen, vec![]);
        this.passwords.worker.no_code = true;
    });
    app.act(Action::QuickFill(chosen, None));
    app.settle();
    app.edit(|this, _, _| assert!(this.login_header().1.contains("one-time code")));
    assert!(app.page.filled.lock().unwrap().is_empty());
}

#[test]
#[cfg(debug_assertions)]
fn clicking_a_one_time_code_fills_and_closes_the_chooser() {
    for cached in [false, true] {
        let mut app = if cached {
            let (mut app, chosen) = two_accounts(true);
            app.edit(|this, _, cx| {
                let hints = &mut this.passwords.panel.as_mut().unwrap().hints;
                hints.clear();
                hints.insert(chosen, vec!["synthetic user".into()]);
                cx.notify();
            });
            app
        } else {
            let mut app = WindowTest::new();
            app.setup();
            app.confirm();
            *app.page.code.lock().unwrap() = true;
            app.edit(|this, _, _| this.passwords.worker.matched = true);
            let mut screen = app.view();
            let key = screen.debug_bounds("logins").unwrap();
            screen.simulate_click(key.center(), Default::default());
            app
        };
        app.settle();
        let mut screen = app.view();
        let row = screen
            .debug_bounds("fill-matching-login")
            .expect("visible match");
        screen.simulate_click(row.center(), Default::default());
        app.settle();
        assert_eq!(
            *app.page.filled.lock().unwrap(),
            [vec![forms::Role::Code]],
            "cached={cached}"
        );
        assert!(app.edit(|this, _, _| this.passwords.panel.is_none()));
    }
}

#[test]
fn first_unlock_rechecks_the_focused_form_before_filling() {
    for changed in [false, true] {
        let (mut app, chosen) = two_accounts(false);
        app.edit(|this, _, _| {
            this.passwords
                .panel
                .as_mut()
                .unwrap()
                .hints
                .insert(chosen, vec!["synthetic user".into()]);
            this.passwords.worker.hold = true;
        });
        app.act(Action::QuickFill(chosen, Some(0)));
        app.edit(|this, _, _| {
            assert_eq!(this.passwords.worker.calls, ["open"]);
            this.pause_passwords(true);
            this.activated = false;
            this.passwords.worker.hold = false;
        });
        app.settle();
        assert_eq!(app.calls(), ["open"]);
        assert!(app.page.filled.lock().unwrap().is_empty());
        *app.page.code.lock().unwrap() = changed;
        app.edit(|this, _, _| this.activated = true);
        app.settle();
        if changed {
            assert_eq!(app.calls(), ["open", "name"]);
            assert!(app.page.filled.lock().unwrap().is_empty());
        } else {
            assert_eq!(app.calls(), ["open", "name", "get"]);
            assert_eq!(app.page.filled.lock().unwrap().len(), 1);
            assert!(app.edit(|this, _, _| this.passwords.panel.is_none()));
        }
    }
}
