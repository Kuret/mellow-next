//! Browser-only 1Password controls. Neither rows nor search text are part of
//! the tab, sync, history, general command palette or page input.
use super::*;
use mellow_model::Id;

mod fields;
mod find;
mod list;
mod offers;
mod operation;
mod panel;
mod settings;
#[cfg(test)]
mod tests;

use fields::{Focused, Mode};
use list::{Identity, List, Read};
use mellow_desktop::page::LoginTarget;
use mellow_host::forms::{self, Command, Event};
#[cfg(not(test))]
use mellow_passwords::worker::Worker;
use mellow_passwords::worker::{Reply, Request};
use mellow_passwords::{connector, policy};
use mellow_session::PasswordSettings;
pub(super) use offers::Answer;
use operation::{Effect, Intent, Operation};
pub(super) use settings::{Screen, Setting};
#[cfg(test)]
use tests::Worker;

fn label(value: &str) -> String {
    let clean: String = value
        .chars()
        .filter(|c| !mellow_address::unsafe_text(*c))
        .take(512)
        .collect();
    format!("\u{2068}{clean}\u{2069}")
}

const CHANGED: &str = "The page changed. Choose the login again.";
const PARTIAL: &str =
    "The page changed before all the fields were filled. Check the form before you continue.";
const UNFILLED: &str = "The page changed, so the password wasn’t filled in.";
const UNCONFIRMED: &str =
    "Some or all of the fields may not have been filled. Check the form before you continue.";
const UNKNOWN: &str =
    "Couldn’t confirm the save. Check the vault in 1Password before trying again.";
const BUSY: &str = "Mellow Next is still waiting for 1Password to finish an earlier request, so this one wasn’t sent. Answer or close the 1Password prompt if one is open, then try again.";
const NO_FIELD: &str = "Select a sign-in field and try again. You can also use sign-in mode.";

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Action {
    Connect(Id),
    QuickFill(Id, Option<usize>),
    Refresh,
    More(Id, u64),
    Search,
    Matches,
    Select(u64),
    Once(u64),
    Back,
    Selected,
    Suggest,
    Capture,
    Vault(Id, usize),
    Save,
    Cancel,
}

impl Action {
    /// Whether the row does the same whichever form has focus.
    fn formless(self) -> bool {
        matches!(
            self,
            Self::Cancel
                | Self::Search
                | Self::Matches
                | Self::Refresh
                | Self::Connect(_)
                | Self::More(..)
                | Self::Back
        )
    }
}

/// What a confirmed save says when the fill after it didn’t complete.
fn saved(vault: &str, fill: &str) -> String {
    format!("Saved in {}. {fill}", label(vault))
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum InputKind {
    Search,
    Username,
}

struct Scope {
    session: std::sync::Weak<Session>,
    space: String,
    revision: u64,
    settings: Option<PasswordSettings>,
}

struct Continuation {
    tab: String,
    site: String,
    login: Identity,
    until: Instant,
}

#[derive(Default)]
pub(super) struct Passwords {
    worker: Worker,
    scope: Option<Scope>,
    panel: Option<View>,
    continuation: Option<Continuation>,
    observation: Option<offers::Observation>,
    finder: find::Finder,
    serial: u64,
}

impl Passwords {
    pub(super) fn busy(&self) -> bool {
        self.panel
            .as_ref()
            .is_some_and(|p| p.list.busy() || matches!(p.stage, Stage::Running(_)))
    }
    fn next(&mut self) -> u64 {
        self.serial = self.serial.checked_add(1).expect("exhausted form tickets");
        self.serial
    }
    fn forget(&mut self) {
        self.worker.forget();
        self.panel = None;
        self.continuation = None;
        self.finder = Default::default();
        self.scope = None;
    }
}

enum Stage {
    Browse,
    Once(u64),
    Vaults,
    Review(Id, usize),
    Running(Operation),
    Result(String),
}

enum Approval {
    Initial,
    Away(Focused),
    Returned,
}

struct QuickFill {
    // At most one trip to the provider, before any credential request.
    approval: Approval,
    account: Id,
    username: Option<String>,
    target: forms::Target,
    until: Instant,
}

struct View {
    quick: Option<QuickFill>,
    generation: u64,
    screen: u64,
    tab: String,
    anchor: LoginTarget,
    dest: connector::Destination,
    at: Pos,
    hints: std::collections::BTreeMap<Id, Vec<String>>,
    caps: forms::Capabilities,
    watching: bool,
    focused: Option<Focused>,
    list: List,
    mode: Mode,
    stage: Stage,
    username: Option<String>,
    started: Instant,
    pending: Option<Effect>,
    offer: Option<offers::Offer>,
}

impl View {
    fn writing(&self) -> bool {
        matches!(&self.stage, Stage::Running(op) if op.writing())
    }

    fn target(&self, mode: Mode) -> Option<forms::Target> {
        if let Some(offer) = &self.offer {
            return (mode == Mode::Capture && Instant::now() < offer.until)
                .then(|| offer.source.clone());
        }
        let supported = match mode {
            Mode::Capture => self.caps.capture,
            _ => self.caps.fill,
        };
        if !supported {
            return None;
        }
        let target = self.focused.as_ref()?.project(mode)?;
        (target.document.generation == self.generation
            && target.document.origin == self.dest.origin
            && target.document.top_level())
        .then_some(target)
    }

    // The row and the operation must agree on what the user's click means.
    // A changed focus replaces the screen and invalidates the old click.
    fn fill_mode(&self) -> Mode {
        if self.mode == Mode::Login && self.target(Mode::Code).is_some() {
            Mode::Code
        } else {
            self.mode
        }
    }

    fn begin(&mut self, ticket: u64, intent: Intent) -> Effect {
        let mode = self.fill_mode();
        let Some(target) = self.target(mode) else {
            return Effect::Failed(NO_FIELD);
        };
        let mut op = Operation::new(ticket, target, mode, intent);
        let effect = if let Some(offer) = &self.offer {
            op.take(offer.ticket, offer.until)
        } else {
            op.start()
        };
        self.stage = Stage::Running(op);
        effect
    }

    fn select(&mut self, row: u64, confirmed: bool, ticket: u64) -> Effect {
        let Some(login) = self.list.rows.iter().find(|r| r.id == row) else {
            return Effect::Failed(CHANGED);
        };
        if self.target(self.fill_mode()).is_none() {
            return Effect::Failed(NO_FIELD);
        }
        if login.once.is_some() && !confirmed {
            self.stage = Stage::Once(row);
            return Effect::Wait;
        }
        if confirmed && !matches!(self.stage, Stage::Once(id) if id == row) {
            return Effect::Failed(CHANGED);
        }
        self.begin(
            ticket,
            Intent::Fill {
                row,
                once: login.once.clone(),
            },
        )
    }

    // A cached hint can start a refresh. Only the complete live list can
    // identify the login, and only for the field the owner clicked on.
    fn finish_quick_fill(&mut self, ticket: u64) -> Effect {
        let Some(choice) = self.quick.take() else {
            return Effect::Wait;
        };
        if !matches!(self.stage, Stage::Browse)
            || self.list.query.is_some()
            || Instant::now() >= choice.until
            || self.target(self.fill_mode()).as_ref() != Some(&choice.target)
        {
            return Effect::Wait;
        }
        let Some(row) = self
            .list
            .unique_match(choice.account, choice.username.as_deref())
        else {
            return Effect::Wait;
        };
        self.screen = ticket;
        self.select(row, false, ticket)
    }

    fn valid_operation(&self) -> bool {
        let Stage::Running(op) = &self.stage else {
            return false;
        };
        Instant::now() < op.until && self.target(op.mode).as_ref() == Some(&op.target)
    }

    fn receive_form(&mut self, event: Event) -> Effect {
        if !event.valid() {
            return Effect::Failed(CHANGED);
        }
        match event {
            Event::Capabilities(caps) => self.caps = caps,
            Event::Forms {
                document,
                revision,
                forms,
                overflow,
            } if document.generation == self.generation => {
                let focused = Focused::from_report(document, revision, forms, overflow);
                let changed = self.focused != focused;
                self.focused = focused;
                if let Some(mut choice) = self.quick.take() {
                    if let Approval::Away(before) = &choice.approval {
                        if self
                            .focused
                            .as_ref()
                            .is_some_and(|now| before.same_fields(now))
                            && let Some(target) = self.target(self.fill_mode())
                            && target.roles() == choice.target.roles()
                        {
                            choice.target = target;
                            choice.approval = Approval::Returned;
                            self.quick = Some(choice);
                        }
                    } else if !changed {
                        self.quick = Some(choice);
                    }
                }
                if changed {
                    if !matches!(self.stage, Stage::Browse | Stage::Result(_)) {
                        return Effect::Failed(CHANGED);
                    }
                }
            }
            event if self.valid_operation() => {
                if let Stage::Running(operation) = &mut self.stage {
                    return operation.engine(event, &self.list);
                }
            }
            _ => {}
        }
        Effect::Wait
    }
}

impl Browser {
    fn native_page(&self) -> Option<&Page> {
        if self.sidebar.locked
            || self.preview.is_some()
            || self.gate.is_some()
            || self.question.is_some()
            || self.picker.is_some()
            || self.importing
            || self.transfer.is_some()
            || self.linked.is_some()
            || self.switcher.is_some()
            || self.closing.is_some()
            || self.recovered_here(&self.active)
            || self.row(&self.active).is_none_or(|r| r.recovered)
        {
            return None;
        }
        self.page()
    }

    fn scope_current(&self) -> bool {
        self.passwords.scope.as_ref().is_some_and(|s| {
            s.session.ptr_eq(&Arc::downgrade(&self.core))
                && s.space == self.sidebar.space_id
                && s.revision == self.core.password_revision()
        })
    }

    pub(super) fn native_menu(&self) -> Option<Panel> {
        if !Worker::installed()
            || !self.scope_current()
            || self
                .passwords
                .scope
                .as_ref()?
                .settings
                .as_ref()?
                .allowed
                .is_empty()
        {
            return None;
        }
        let page = self.native_page()?;
        if !page.supports_login_panel() {
            return None;
        }
        let anchor = page.password_target()?;
        if policy::destination(&page.document.url)?.origin != anchor.origin {
            return None;
        }
        Some(Panel::Logins(anchor))
    }

    pub(super) fn dismiss_passwords(&mut self) {
        self.stop_offers();
        if let Some(view) = self.passwords.panel.take() {
            if view.writing() {
                self.tell(UNKNOWN)
            } else if let Stage::Running(op) = &view.stage
                && op.saved_vault().is_some()
            {
                // A notification can outlive the panel or move to another Space.
                self.tell(format!("Saved in 1Password. {UNCONFIRMED}"));
            }
            if let Some(page) = self.pages.get(&view.tab) {
                page.stop_forms(view.generation)
            }
            self.passwords.worker.dismiss();
        }
    }

    pub(super) fn forget_passwords(&mut self) {
        self.stop_offers();
        if self.passwords.panel.is_some()
            || matches!(self.menu, Some((Panel::PasswordSettings(_), _)))
            || matches!(self.editing, Some(Sheet::PasswordAccount(_)))
        {
            self.dismiss();
        }
        self.passwords.forget();
    }

    fn sync_password_scope(&mut self) -> bool {
        if self.scope_current() {
            return false;
        }
        let revision = self.core.password_revision();
        let space = self.sidebar.space_id.clone();
        let session = Arc::downgrade(&self.core);
        let settings = (!self.sidebar.locked)
            .then(|| self.core.password_settings(&space).ok())
            .flatten();
        let changed = self.passwords.scope.as_ref().is_none_or(|s| {
            !s.session.ptr_eq(&session) || s.space != space || s.settings != settings
        });
        if changed {
            self.stop_offers();
            if self.passwords.panel.is_some() {
                self.dismiss()
            }
            self.passwords.forget();
        }
        self.passwords.scope = Some(Scope {
            session,
            space,
            revision,
            settings,
        });
        changed
    }

    fn still_allowed(&self, account: Option<Id>) -> bool {
        let Some(scope) = self.passwords.scope.as_ref() else {
            return false;
        };
        let Ok(current) = self.core.password_settings(&self.sidebar.space_id) else {
            return false;
        };
        self.scope_current()
            && scope.settings.as_ref() == Some(&current)
            && !current.allowed.is_empty()
            && account.is_none_or(|id| {
                current.allowed.contains(&id)
                    && current.accounts.iter().any(|a| a.id == id && a.confirmed)
            })
    }

    fn password_page(&self) -> Option<&Page> {
        let view = self.passwords.panel.as_ref()?;
        let page = self.native_page()?;
        (view.tab == self.active
            && page.supports_login_panel()
            && page.accepts_passwords(&view.anchor))
        .then_some(page)
    }

    pub(super) fn open_logins(&mut self, anchor: LoginTarget, at: Pos, cx: &mut Cx) {
        self.dismiss();
        self.sync_password_scope();
        if !self.activated
            || self.native_menu().is_none()
            || !self.still_allowed(None)
            || !self.page().is_some_and(|p| p.accepts_passwords(&anchor))
        {
            self.tell(CHANGED);
            return;
        }
        let Some(dest) = policy::destination(&anchor.origin) else {
            return;
        };
        let generation = self.passwords.next();
        let Some(settings) = self
            .passwords
            .scope
            .as_ref()
            .and_then(|s| s.settings.as_ref())
        else {
            return;
        };
        let accounts: Vec<_> = settings
            .accounts
            .iter()
            .filter(|a| a.confirmed && settings.allowed.contains(&a.id))
            .map(|a| a.id)
            .collect();
        if !accounts.is_empty() && settings.cache != mellow_session::PasswordCache::Off {
            let session = Arc::downgrade(&self.core);
            let space = self.sidebar.space_id.clone();
            let origin = anchor.origin.clone();
            let task = cx.background_executor().spawn(async move {
                let mut hits = std::collections::BTreeMap::new();
                for id in accounts {
                    let Some(session) = session.upgrade() else {
                        break;
                    };
                    let (hit, names) = Worker::cached(&session, &space, id, &origin);
                    if hit {
                        hits.insert(id, names);
                    }
                }
                hits
            });
            cx.spawn(async move |this, cx| {
                let hits = task.await;
                if !hits.is_empty() {
                    let _ = this.update(cx, |this, cx| {
                        if this.scope_current()
                            && let Some(view) = &mut this.passwords.panel
                            && view.generation == generation
                            && matches!(view.stage, Stage::Browse)
                            && view.offer.is_none()
                        {
                            view.hints = hits;
                            cx.notify();
                        }
                    });
                }
            })
            .detach();
        }
        let preferred = self
            .passwords
            .continuation
            .as_ref()
            .filter(|c| c.tab == self.active && c.site == site(&dest) && Instant::now() < c.until)
            .map(|c| c.login.account);
        let list = List::new(settings, preferred);
        self.passwords.panel = Some(View {
            quick: None,
            generation,
            screen: generation,
            tab: self.active.clone(),
            anchor: anchor.clone(),
            dest,
            at,
            hints: Default::default(),
            caps: Default::default(),
            watching: false,
            focused: None,
            list,
            stage: Stage::Browse,
            mode: Mode::Login,
            username: None,
            started: Instant::now(),
            pending: None,
            offer: None,
        });
        self.menu = Some((Panel::Logins(anchor), at));
        self.reset_login_choice();
    }

    fn reset_login_choice(&mut self) {
        self.choice_scroll = ScrollHandle::new();
        self.pointer = Default::default();
        if let Some((Panel::Logins(_), _)) = &self.menu {
            let entries = self.login_items();
            self.pointer.pick(&entries, 0);
        }
    }

    /// A late form report cannot redirect a previously rendered click, so
    /// it replaces the screen. The highlight stays on a row that means the
    /// same for any form. From a row that fills or saves it returns to Cancel.
    fn replace_login_screen(&mut self) {
        let shown = matches!(self.menu, Some((Panel::Logins(_), _)));
        let before = self.login_items();
        let held = self
            .pointer
            .find(&before)
            .filter(|_| shown)
            .map(|index| before[index].op.clone());
        let screen = self.passwords.next();
        self.passwords.panel.as_mut().unwrap().screen = screen;
        match held {
            Some(Op::Password(_, action)) if action.formless() => {
                let entries = self.login_items();
                let same = |e: &Entry| matches!(e.op, Op::Password(_, a) if a == action);
                match entries.iter().position(same) {
                    Some(index) => self.pointer.land(&entries, index),
                    None => self.reset_login_choice(),
                }
            }
            // Sign-in mode and settings don’t carry the screen.
            Some(op) if !matches!(op, Op::Password(..)) => {}
            _ => self.reset_login_choice(),
        }
    }

    pub(super) fn pause_passwords(&mut self, allow_approval: bool) {
        self.stop_offers();
        if self
            .passwords
            .panel
            .as_ref()
            .is_some_and(|p| p.offer.is_some())
        {
            self.dismiss();
            return;
        }
        if let Some(view) = self.passwords.panel.as_ref() {
            if !matches!(view.stage, Stage::Browse) || self.editing.is_some() {
                self.dismiss();
            } else {
                if let Some(page) = self.page() {
                    page.stop_forms(view.generation)
                }
                let generation = self.passwords.next();
                let view = self.passwords.panel.as_mut().unwrap();
                // An account unlock can move focus to 1Password. Keep only the
                // choice, never the watch, a prepared ticket or secret values.
                if allow_approval
                    && let Some(choice) = &mut view.quick
                    && matches!(choice.approval, Approval::Initial)
                    && matches!(view.list.reading, Some((_, id, Read::Open)) if id == choice.account)
                    && let Some(field) = view.focused.take()
                {
                    choice.approval = Approval::Away(field);
                } else {
                    view.quick = None;
                }
                view.watching = false;
                view.generation = generation;
                view.focused = None;
                view.caps = Default::default();
                view.screen = generation;
                self.reset_login_choice();
            }
        }
    }

    fn login_result(&mut self, mut message: String) {
        let screen = self.passwords.next();
        let Some(view) = self.passwords.panel.as_mut() else {
            return;
        };
        if let Stage::Running(operation) = &view.stage {
            if operation.writing() {
                message = UNKNOWN.into();
            } else if let Some(vault) = operation.saved_vault() {
                // Whatever ended the operation, the login is in the vault
                // and the requested fill was never confirmed.
                message = saved(vault, UNCONFIRMED);
            }
            if let Some(page) = self.pages.get(&view.tab) {
                page.send_form(
                    &view.anchor,
                    Command::Drop {
                        ticket: operation.ticket,
                    },
                );
            }
        }
        if matches!(self.editing, Some(Sheet::LoginInput(_))) {
            self.editing = None;
            self.field = Default::default();
            self.menu = Some((Panel::Logins(view.anchor.clone()), view.at));
        }
        view.quick = None;
        view.stage = Stage::Result(message);
        view.offer = None;
        view.pending = None;
        view.screen = screen;
        view.list = List::default();
        view.username = None;
        self.passwords.worker.dismiss();
        self.reset_login_choice();
    }

    fn perform(&mut self, effect: Effect) {
        if matches!(effect, Effect::Wait) {
            return;
        }
        let Some(view) = self.passwords.panel.as_ref() else {
            return;
        };
        match effect {
            Effect::Engine(command) => {
                if !self.activated
                    || !view.valid_operation()
                    || !self.still_allowed(None)
                    || !self
                        .password_page()
                        .is_some_and(|p| p.send_form(&view.anchor, command))
                {
                    self.login_result(CHANGED.into());
                }
            }
            Effect::Helper(account, request) => {
                if !self.activated
                    || !view.valid_operation()
                    || self.password_page().is_none()
                    || !self.still_allowed(Some(account))
                {
                    self.login_result(CHANGED.into());
                    return;
                }
                if view.list.reading.is_some() {
                    self.passwords.panel.as_mut().unwrap().pending =
                        Some(Effect::Helper(account, request));
                    return;
                }
                match self.passwords.worker.send(
                    self.core.clone(),
                    &self.sidebar.space_id,
                    account,
                    request,
                ) {
                    Ok(id) => {
                        if let Stage::Running(op) =
                            &mut self.passwords.panel.as_mut().unwrap().stage
                        {
                            op.request = Some(id);
                        }
                    }
                    Err(error) => self.login_result(list::problem(error).into()),
                }
            }
            Effect::Failed(why) => self.login_result(why.into()),
            Effect::Finished(message) => {
                if let Stage::Running(op) = &view.stage
                    && let Intent::Fill { row, once: None } = &op.intent
                    && let Some(login) = view.list.rows.iter().find(|r| r.id == *row)
                {
                    self.passwords.continuation = if op.mode != Mode::Code {
                        Some(Continuation {
                            tab: self.active.clone(),
                            site: site(&view.dest),
                            login: login.identity(),
                            until: Instant::now() + Duration::from_secs(300),
                        })
                    } else {
                        None
                    };
                }
                if matches!(&view.stage, Stage::Running(op) if matches!(op.intent, Intent::Fill { .. }))
                {
                    self.dismiss();
                    self.tell(message);
                    return;
                }
                self.login_result(message);
            }
            Effect::Wait => {}
        }
    }

    fn account_reply(&mut self, id: u64, reply: Result<Reply, connector::Error>) {
        let Some(view) = self.passwords.panel.as_mut() else {
            return;
        };
        if let Stage::Running(op) = &mut view.stage
            && op.request == Some(id)
        {
            op.request = None;
            let effect = op.helper(reply);
            self.perform(effect);
        } else if view
            .list
            .reading
            .as_ref()
            .is_some_and(|(request, ..)| *request == id)
        {
            let (_, account, read) = view.list.reading.take().unwrap();
            view.list.receive(account, read, reply, &view.dest);
        }
    }

    pub(super) fn poll_passwords(&mut self) -> bool {
        self.passwords.worker.tick();
        let mut changed = self.sync_password_scope();
        changed |= self.poll_finder();
        if self.passwords.continuation.as_ref().is_some_and(|c| {
            Instant::now() >= c.until
                || self.pages.get(&c.tab).is_none_or(|p| {
                    p.crashed()
                        || policy::destination(&p.document.url).is_none_or(|d| site(&d) != c.site)
                })
        }) {
            self.passwords.continuation = None;
            changed = true;
        }
        let Some(view) = self.passwords.panel.as_ref() else {
            return self.poll_offers() || changed;
        };
        if view
            .offer
            .as_ref()
            .is_some_and(|offer| Instant::now() >= offer.until)
            || self.password_page().is_none()
            || view.started.elapsed() >= Duration::from_secs(600)
            || !(matches!(self.menu, Some((Panel::Logins(_), _)))
                || matches!(self.editing, Some(Sheet::LoginInput(_))))
        {
            self.dismiss();
            return true;
        }
        if matches!(view.stage, Stage::Running(_)) && (!self.activated || !view.valid_operation()) {
            self.login_result(CHANGED.into());
            return true;
        }
        if self.activated && !view.watching && self.page().is_some_and(|p| p.text_focus().is_some())
        {
            self.page().unwrap().send_form(
                &view.anchor,
                Command::Watch {
                    generation: view.generation,
                    forms: true,
                    submits: false,
                },
            );
            self.passwords.panel.as_mut().unwrap().watching = true;
        }
        for event in self.page().unwrap().form_events() {
            let view = self.passwords.panel.as_mut().unwrap();
            let old = view.focused.clone();
            let effect = view.receive_form(event);
            if view.focused != old && matches!(view.stage, Stage::Browse) {
                self.replace_login_screen();
            }
            self.perform(effect);
            if self.passwords.panel.is_none() {
                return true; // Successful fill dismissed the chooser.
            }
            changed = true;
        }
        if let Some((request, account, vault)) = self.passwords.worker.matching_vault()
            && self.still_allowed(Some(account))
            && let Some(view) = self.passwords.panel.as_mut()
            && view.offer.is_none()
            && matches!(view.stage, Stage::Browse)
            && view.list.query.is_none()
            && matches!(view.list.reading, Some((token, id, Read::Open)) if token == request && id == account)
        {
            view.list.matching_vault = Some(vault);
            changed = true;
        }
        if let Some((id, reply)) = self.passwords.worker.try_recv() {
            if !self.still_allowed(None) {
                self.forget_passwords();
                return true;
            }
            self.account_reply(id, reply);
            if let Some(view) = self.passwords.panel.as_mut()
                && view.list.reading.is_none()
                && let Some(pending) = view.pending.take()
            {
                self.perform(pending);
            }
            changed = true;
        }
        // A fresh form report and the live account list can arrive in either
        // order. Wait for both, then go through Prepare like an ordinary click.
        let view = self.passwords.panel.as_mut().unwrap();
        if view
            .quick
            .as_ref()
            .is_some_and(|choice| Instant::now() >= choice.until)
        {
            view.quick = None;
        }
        if self.activated
            && !view.list.busy()
            && let Some(choice) = &view.quick
            && !matches!(choice.approval, Approval::Away(_))
        {
            let ticket = self.passwords.next();
            let effect = self
                .passwords
                .panel
                .as_mut()
                .unwrap()
                .finish_quick_fill(ticket);
            self.perform(effect);
            return true;
        }
        let view = self.passwords.panel.as_mut().unwrap();
        if self.activated
            && view.list.reading.is_none()
            && matches!(view.stage, Stage::Browse)
            && let Some((account, read, request)) = view.list.next_read(&view.dest.origin)
        {
            if !self.still_allowed(Some(account)) {
                self.forget_passwords();
                return true;
            }
            let view = self.passwords.panel.as_mut().unwrap();
            match self.passwords.worker.send(
                self.core.clone(),
                &self.sidebar.space_id,
                account,
                request,
            ) {
                Ok(id) => view.list.reading = Some((id, account, read)),
                Err(error) => {
                    view.quick = None;
                    view.list.receive(account, read, Err(error), &view.dest);
                }
            }
            changed = true;
        }
        changed
    }

    fn connect_password_account(&mut self, id: Id) {
        let Some(scope) = self.passwords.scope.as_mut() else {
            return;
        };
        let Some(settings) = scope.settings.as_mut() else {
            return;
        };
        let Some(account) = settings
            .accounts
            .iter_mut()
            .find(|a| a.id == id && settings.allowed.contains(&id))
        else {
            return;
        };
        if !account.confirmed {
            if self
                .core
                .confirm_password_account(id, account.revision)
                .is_err()
            {
                self.login_result(
                    "Couldn’t confirm this account. Check the name in Settings.".into(),
                );
                return;
            }
            scope.revision = self.core.password_revision();
            let Ok(updated) = self.core.password_settings(&scope.space) else {
                self.forget_passwords();
                return;
            };
            account.confirmed = true;
            if settings.accounts != updated.accounts
                || settings.revision != updated.revision
                || settings.allowed != updated.allowed
            {
                self.forget_passwords();
                return;
            }
            // Confirming a new binding revokes the previous generation for
            // every account. Never keep rows from those helper snapshots.
            let view = self.passwords.panel.as_mut().unwrap();
            let query = view.list.query.take();
            let mut list = List::new(&updated, None);
            // A new approval must never re-open any other account.
            list.queue.clear();
            view.list = list;
            view.list.query = query;
            self.passwords.worker.forget();
            scope.settings = Some(updated);
        }
        if !self.still_allowed(Some(id)) {
            self.forget_passwords();
            return;
        }
        self.passwords
            .panel
            .as_mut()
            .unwrap()
            .list
            .queue
            .push_front((id, Read::Open));
    }

    pub(super) fn login_action(
        &mut self,
        screen: u64,
        action: Action,
        w: &mut Window,
        cx: &mut Cx,
    ) {
        if !w.is_window_active()
            || !matches!(self.menu, Some((Panel::Logins(_), _)))
            || !self
                .login_items()
                .iter()
                .any(|entry| matches!(entry.op, Op::Password(s, a) if s == screen && a == action))
        {
            return;
        }
        if action == Action::Cancel {
            self.dismiss();
            return;
        }
        if self.password_page().is_none() || !self.still_allowed(None) {
            self.dismiss();
            return;
        }
        let ticket = self.passwords.next();
        let view = self.passwords.panel.as_mut().unwrap();
        view.screen = ticket;
        view.quick = None;
        match action {
            Action::Refresh => {
                let (anchor, at) = (view.anchor.clone(), view.at);
                let mut opened = view.list.accounts.iter().filter(|a| a.opened);
                let only = opened
                    .next()
                    .map(|a| a.id)
                    .filter(|_| opened.next().is_none());
                self.open_logins(anchor, at, cx);
                if let Some(id) = only
                    && let Some(view) = &mut self.passwords.panel
                    && view.list.accounts.iter().any(|a| a.id == id)
                {
                    view.list.queue.clear();
                    view.list.queue.push_back((id, Read::Open));
                }
                return;
            }
            Action::Connect(id) => self.connect_password_account(id),
            Action::QuickFill(id, index) => {
                let Some(target) = view.target(view.fill_mode()) else {
                    return;
                };
                let Some(names) = view.hints.get(&id) else {
                    return;
                };
                let username = match index {
                    Some(index) => {
                        let Some(name) = names.get(index) else { return };
                        view.list.preferred = Some((id, name.clone()));
                        Some(name.clone())
                    }
                    None if names.is_empty() => None,
                    _ => return,
                };
                view.quick = Some(QuickFill {
                    approval: Approval::Initial,
                    account: id,
                    username,
                    target,
                    until: Instant::now() + Duration::from_secs(60),
                });
                self.connect_password_account(id);
            }
            Action::Search | Action::Suggest => {
                if action == Action::Suggest {
                    view.mode = Mode::Suggest;
                    view.stage = Stage::Vaults;
                }
                self.menu = None;
                self.field = Default::default();
                self.editing = Some(Sheet::LoginInput(if action == Action::Search {
                    InputKind::Search
                } else {
                    InputKind::Username
                }));
                self.focus.focus(w, cx);
                self.changed(w, cx);
                return;
            }
            Action::Matches => view.list.search(None),
            Action::More(id, cursor) => view.list.queue.push_front((id, Read::More(cursor))),
            Action::Selected => view.mode = Mode::Selected,
            Action::Back => {
                view.stage = Stage::Browse;
                view.mode = Mode::Login;
                view.username = None;
            }
            Action::Select(row) | Action::Once(row) => {
                let effect = view.select(row, matches!(action, Action::Once(_)), ticket);
                self.perform(effect);
            }
            Action::Capture => {
                view.mode = Mode::Capture;
                view.stage = Stage::Vaults;
            }
            Action::Vault(id, index) => view.stage = Stage::Review(id, index),
            Action::Save => {
                let Stage::Review(account, index) = view.stage else {
                    return;
                };
                let Some(vault) = view.list.account(account).vaults.get(index).cloned() else {
                    return;
                };
                let username = view.username.take();
                let effect = view.begin(
                    ticket,
                    Intent::Save {
                        account,
                        vault,
                        username,
                    },
                );
                self.perform(effect);
            }
            Action::Cancel => unreachable!(),
        }
        self.reset_login_choice();
    }

    pub(super) fn submit_login_input(&mut self, kind: InputKind, text: String, w: &Window) {
        if self.password_page().is_none() || !w.is_window_active() || !self.still_allowed(None) {
            self.dismiss();
            return;
        }
        if text.len() > 512 || text.chars().any(mellow_address::unsafe_text) {
            self.tell("Use up to 512 bytes of plain text.");
            return;
        }
        let screen = self.passwords.next();
        let view = self.passwords.panel.as_mut().unwrap();
        view.screen = screen;
        match kind {
            InputKind::Search => view.list.search(Some(text)),
            InputKind::Username => {
                view.mode = Mode::Suggest;
                view.stage = Stage::Vaults;
                view.username = Some(text);
            }
        }
        self.editing = None;
        self.field = Default::default();
        self.menu = Some((Panel::Logins(view.anchor.clone()), view.at));
        self.reset_login_choice();
    }
}

fn site(dest: &connector::Destination) -> String {
    dest.domain.clone().unwrap_or_else(|| dest.origin.clone())
}
