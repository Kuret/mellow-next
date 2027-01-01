//! Made-up accounts only. The stand-in below replaces the thread that would
//! start 1Password CLI, so no test build can reach it from the window.
use super::super::{Screen, Setting, find::Finder};
use super::*;
use crate::browser::{Entry, Op};
use mellow_passwords::accounts::{Account, Accounts, Problem};
use std::cell::RefCell;

const FIRST: &str = "AAAAAAAAAAAAAAAAAAAAAAAAA2";
const SECOND: &str = "BBBBBBBBBBBBBBBBBBBBBBBBB3";

thread_local! {
    static STARTED: Cell<u32> = const { Cell::new(0) };
    static STOPPED: Cell<u32> = const { Cell::new(0) };
    static ANSWER: RefCell<Option<Result<Accounts, Problem>>> = const { RefCell::new(None) };
}

pub(in super::super) struct Search;
impl Search {
    pub fn start() -> Result<Self, Problem> {
        STARTED.set(STARTED.get() + 1);
        Ok(Self)
    }
    pub fn try_recv(&self) -> Option<Result<Accounts, Problem>> {
        ANSWER.take()
    }
}
impl Drop for Search {
    fn drop(&mut self) {
        STOPPED.set(STOPPED.get() + 1)
    }
}

fn answer(ids: &[&str]) {
    let list = ids
        .iter()
        .map(|id| Account {
            id: (*id).into(),
            address: "team.example.test".into(),
            email: format!("{}@example.test", &id[..1]),
        })
        .collect();
    ANSWER.set(Some(Ok(Accounts {
        list,
        skipped: false,
    })));
}

impl WindowTest {
    fn choose(&mut self, op: Op) {
        self.edit(move |this, w, cx| this.run(op, w, cx));
        self.settle();
    }
    fn rows(&mut self) -> Vec<Entry> {
        self.edit(|this, _, _| match &this.menu {
            Some((Panel::PasswordSettings(screen), _)) => this.password_settings_items(screen),
            _ => panic!("expected 1Password settings"),
        })
    }
    fn text(&mut self) -> String {
        self.edit(|this, _, _| match &this.menu {
            Some((Panel::PasswordSettings(screen), _)) => this.password_settings_header(screen).1,
            _ => panic!("expected 1Password settings"),
        })
    }
    fn press(&mut self, label: &str) {
        let op = self
            .rows()
            .into_iter()
            .find(|e| e.label.contains(label))
            .unwrap_or_else(|| panic!("no row {label}"))
            .op;
        self.choose(op);
    }
    fn settings(&mut self) {
        self.choose(Op::Menu(Panel::PasswordSettings(Screen::Settings)));
    }
    /// The selectors that are stored, and whether this device may use them.
    fn stored(&mut self) -> Vec<(String, bool)> {
        self.edit(|this, _, _| {
            this.core
                .password_settings(&this.sidebar.space_id)
                .unwrap()
                .accounts
                .into_iter()
                .map(|a| (a.name.unwrap(), a.confirmed))
                .collect()
        })
    }
}

#[test]
fn only_the_confirmed_account_id_is_stored() {
    let mut app = WindowTest::new();
    app.settings();
    assert_eq!(STARTED.get(), 0);
    app.press("Find accounts…");
    assert_eq!(STARTED.get(), 1);
    // While it waits there is nothing to choose.
    assert_eq!(app.rows().len(), 1);
    answer(&[FIRST, SECOND]);
    app.settle();
    assert!(app.stored().is_empty());
    app.press("B@example.test");
    assert!(app.text().contains(SECOND) && !app.text().contains(FIRST));
    assert!(app.stored().is_empty());
    app.press("Use this account on this device");
    assert_eq!(app.stored(), [(SECOND.to_owned(), true)]);
    assert!(app.edit(|this, _, _| matches!(this.passwords.finder, Finder::Idle)));
    // Adding an account doesn't connect to it.
    assert!(app.calls().is_empty());
    assert_eq!(STARTED.get(), 1);
}

#[test]
fn an_account_that_was_added_opens_its_settings_instead() {
    let mut app = WindowTest::new();
    app.edit(|this, _, _| this.core.add_password_account(Some(FIRST.into())).unwrap());
    app.settings();
    app.press("Find accounts…");
    answer(&[FIRST]);
    app.settle();
    app.press("A@example.test");
    assert!(app.edit(|this, _, _| matches!(
        this.menu,
        Some((Panel::PasswordSettings(Screen::Account(..)), _))
    )));
    assert_eq!(app.stored(), [(FIRST.to_owned(), false)]);
}

#[test]
fn leaving_the_list_stops_the_search_and_clears_it() {
    let mut app = WindowTest::new();
    app.settings();
    app.press("Find accounts…");
    app.press("Back to 1Password");
    assert_eq!(STOPPED.get(), 1);
    app.press("Find accounts…");
    answer(&[FIRST]);
    app.settle();
    let review = app.rows()[1].op.clone();
    let Op::Menu(Panel::PasswordSettings(Screen::Review(ticket, 0))) = review else {
        panic!("expected a review")
    };
    app.edit(|this, _, _| this.dismiss());
    app.settle();
    assert!(app.edit(|this, _, _| matches!(this.passwords.finder, Finder::Idle)));
    // A late click finds nothing, also after a new search.
    app.choose(Op::ConfigurePasswords(Setting::AddFound(ticket, 0)));
    assert!(app.stored().is_empty());
    app.choose(Op::ConfigurePasswords(Setting::Find));
    answer(&[SECOND]);
    app.settle();
    app.choose(Op::ConfigurePasswords(Setting::AddFound(ticket, 0)));
    assert!(app.stored().is_empty());
}

#[test]
fn locking_clears_the_list() {
    let mut app = WindowTest::new();
    app.settings();
    app.press("Find accounts…");
    answer(&[FIRST]);
    app.settle();
    app.edit(|this, _, _| {
        this.forget_passwords();
        assert!(matches!(this.passwords.finder, Finder::Idle));
        assert!(this.menu.is_none());
    });
}

#[test]
fn a_name_can_be_typed_after_every_failure() {
    let mut app = WindowTest::new();
    for problem in [
        Problem::Missing,
        Problem::Busy,
        Problem::Timeout,
        Problem::Failed,
    ] {
        app.settings();
        app.press("Find accounts…");
        ANSWER.set(Some(Err(problem)));
        app.settle();
        assert!(app.rows().iter().any(|e| e.label == "Find again"));
        app.press("Add account by name…");
        assert!(app.edit(|this, _, _| matches!(this.editing, Some(Sheet::PasswordAccount(None)))));
    }
    app.view().simulate_input("Synthetic");
    app.keys("enter");
    assert_eq!(app.stored(), [("Synthetic".to_owned(), false)]);
}

#[test]
fn finding_accounts_needs_the_helper_and_room_for_another() {
    let mut app = WindowTest::new();
    app.settings();
    {
        let _missing = NoHelper::new();
        assert!(!app.rows().iter().any(|e| e.label == "Find accounts…"));
        app.choose(Op::ConfigurePasswords(Setting::Find));
        assert_eq!(STARTED.get(), 0);
    }
    app.edit(|this, _, _| {
        for i in 0..8 {
            this.core
                .add_password_account(Some(format!("Synthetic {i}")))
                .unwrap();
        }
    });
    app.settings();
    app.press("Find accounts…");
    answer(&[FIRST]);
    app.settle();
    app.press("A@example.test");
    assert_eq!(app.rows().len(), 1);
    assert!(app.text().contains("up to 8"));
}
