use super::*;
#[derive(Clone, Debug)]
pub(super) enum Sheet {
    New,
    Go,
    Rename(String),
    NewFolder,
    Subfolder(String),
    Group(Arc<selection::Batch>),
    NewSpace,
    NewIsolated,
    RenameSpace(String),
    Split(String, bool),
    History,
    Find,
    /// The address of a filter list.
    AddList,
    LoginInput(passwords::InputKind),
    PasswordAccount(Option<(mellow_model::Id, mellow_model::Id)>),
    /// The owner’s own filter rules, as text.
    Rules,
}
#[derive(Clone, Debug)]
pub(super) enum Panel {
    App,
    Settings,
    Logins(mellow_desktop::page::LoginTarget),
    PasswordSettings(passwords::Screen),
    #[cfg(any(windows, target_os = "linux"))]
    Acceleration(bool),
    #[cfg(target_os = "linux")]
    OptionalEngines(engine_options::Review),
    #[cfg(any(windows, target_os = "linux"))]
    WebLinks(web_links::Review),
    Appearance,
    Provider,
    Sync,
    SidebarTiming,
    SwitchProfile,
    CheckingDevices(Instant, &'static str),
    Devices(Arc<Vec<mellow_session::SyncDevice>>),
    RemoveDevice(Box<mellow_session::SyncDevice>),
    DevicesError(String),
    Spaces,
    History,
    SavedTabs(bool),
    ReviewEdits(Arc<Vec<mellow_session::EditReview>>),
    ChooseEdit(Arc<mellow_session::EditReview>),
    Downloads,
    File(u64),
    Tab(String),
    Selected(Arc<selection::Batch>),
    ConfirmClose(Arc<mellow_session::CloseReview>),
    Folders(Arc<selection::Batch>),
    Move(String),
    ConfirmMove(Box<mellow_session::AddressMove>),
    Interrupted,
    Space(String),
    Engine(Edit, String),
    Page(Arc<PageLink>, bool, bool, (u32, u32)),
    Protection,
    /// What was blocked on the page on screen.
    Blocked,
    Filters,
    FilterGroup(String),
    FilterList(String),
    FilterSites,
    SpaceFilter,
    CheckList(blocking::lists::Checking),
    NewList(Arc<blocking::lists::Offer>, bool),
    CookieLists,
    ConfirmStopped(String, String),
    ConfirmUnfiltered(String),
    Passwords(mellow_desktop::page::LoginTarget),
    Media(capture::PanelState),
    About,
    EngineChecks,
    Updates,
    ClearHistory,
    Sites,
    SiteInterval,
    ConfirmSites(site_data::Change),
    Hide,
    Discard(String),
    ConfirmRestart(String, Instant),
    ConfirmEngine(SwitchRequest),
    LinkedEngines(String, String),
    LinkedSetup(String, String, Adapters),
    DiscardComparison(bool),
    ReturnToStart(linked::ReturnStep),
    LeaveTestPage(linked::HistoryStep),
    ComparisonUnavailable,
    ComparisonModes,
    ConfirmMirror,
    Keep(String),
    Destination(Arc<keep::Offer>),
    CloseFolder(String),
}
#[derive(Clone, Debug)]
pub(super) enum Op {
    Menu(Panel),
    Update(updates::Action),
    StartChecks,
    CancelChecks,
    SignIn(mellow_desktop::page::LoginTarget),
    Password(u64, passwords::Action),
    SaveOffer(u64, u64, passwords::Answer),
    ConfigurePasswords(passwords::Setting),
    #[cfg(any(windows, target_os = "linux"))]
    ConfigureLinks(web_links::Action),
    Sheet(Sheet),
    Select(String),
    Switch(String, String),
    Close(String),
    Retry(String),
    Restart(String, Instant),
    Reopen,
    RestoreTab(String),
    ResolveEdit(Arc<mellow_session::EditReview>, bool),
    ReopenAddress(String, String),
    Visit(String, bool),
    /// The cursor of an older page, or back to the newer one.
    TurnVisits(Option<String>),
    OpenLink(Arc<PageLink>, &'static str, bool),
    Submit,
    NewHome,
    Copy(String),
    Paste,
    Web(Web),
    Filter(blocking::Action),
    Edit(Edit, String, String),
    SwitchEngine(SwitchRequest),
    Compare(String, String, String),
    StartComparison(String, String, Adapters, usize),
    Linked(linked::Control),
    KeepIsolated(String, String),
    KeepProtected(String, mellow_session::ProtectedEntry),
    Keep(Arc<keep::Offer>, String),
    Dock(Arc<drag::PaneDrop>),
    SwapPane {
        grid: String,
        expected: String,
        tab: String,
    },
    Unsplit {
        grid: String,
        expected: String,
        only: Option<String>,
    },
    ClearSelection,
    ReviewClose(Arc<selection::Batch>),
    CloseSelected(Arc<mellow_session::CloseReview>),
    PlaceSelected(Arc<selection::Batch>, DropTarget, String),
    SplitSelected(Arc<selection::Batch>, bool),
    Move(String, DropTarget, String),
    Relative(Edit, String, String, String),
    Place {
        seen: drag::Pickup,
        placement: DropTarget,
        anchor: String,
    },
    ReviewMove(String, String),
    MoveAddress(Box<mellow_session::AddressMove>),
    StopMove(String, String),
    Compact,
    Flip,
    Wallpaper,
    Theme(String),
    Search(String),
    Remember,
    Clear,
    #[cfg(any(windows, target_os = "linux"))]
    PageGraphics(Option<bool>),
    #[cfg(target_os = "linux")]
    ConfigureEngines(engine_options::Action),
    ChangeSites(site_data::Change),
    SetSiteInterval(mellow_model::Id, u16),
    Download(downloads::Action),
    Space(SpaceChoice),
    DeleteSpace(String),
    ToggleFolder(String),
    Pair,
    LinkDevice,
    ChangeServer,
    RecoveryCode,
    CopyLocal,
    ManageDevices(Option<Box<mellow_session::SyncDevice>>),
    ChangeProfile,
    Isolated(String),
    ReturnToSpaces,
    Protected(Option<mellow_session::ProtectedEntry>),
    ImportZen,
    BeforeImport,
    Online(bool),
    CheckSidebar(bool),
    CopySidebarReport,
    Lock,
    Fullscreen,
    Minimize,
    ZoomWindow,
    Exit,
    Split(String, mellow_session::TabPick, bool),
    FindNext(bool),
    Inspect(Option<(u32, u32)>),
    Media(capture::Action),
    Mute(String, bool),
    ResetZoom,
    Zoom(i16),
    Disabled,
}

/// What a row shows besides its label. Screen readers hear it as well.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum State {
    Switch(bool),
    Radio(bool),
}

#[derive(Clone)]
pub(super) struct Entry {
    pub glyph: &'static str,
    pub label: String,
    pub note: String,
    pub shortcut: String,
    pub op: Op,
    pub line: bool,
    pub danger: bool,
    pub state: Option<State>,
    /// The note belongs to the name of this row.
    pub spoken: bool,
}
impl Entry {
    pub fn new(glyph: &'static str, label: impl Into<String>, op: Op) -> Self {
        Self {
            glyph,
            label: label.into(),
            note: String::new(),
            shortcut: String::new(),
            op,
            line: false,
            danger: false,
            state: None,
            spoken: false,
        }
    }
    pub fn switch(mut self, on: bool) -> Self {
        self.state = Some(State::Switch(on));
        self.hint(if on { "On" } else { "Off" })
    }
    pub fn radio(mut self, on: bool) -> Self {
        self.glyph = if on { "circle-dot" } else { "circle" };
        self.state = Some(State::Radio(on));
        self
    }
    pub fn spoken(mut self) -> Self {
        self.spoken = true;
        self
    }
    /// What a screen reader says for this row.
    pub fn name(&self) -> String {
        let mut name = self.label.clone();
        let extra = match self.state {
            Some(State::Switch(_)) => "",
            _ if self.spoken => &self.shortcut,
            _ => "",
        };
        for part in [if self.spoken { &*self.note } else { "" }, extra] {
            let part = part.trim_end_matches('›').trim();
            if !part.is_empty() {
                name.push_str(", ");
                name.push_str(part);
            }
        }
        name
    }
    pub fn hint(mut self, k: impl Into<String>) -> Self {
        self.shortcut = k.into();
        if cfg!(target_os = "macos") && self.shortcut.starts_with("Ctrl ") {
            self.shortcut = self.shortcut.replacen("Ctrl ", "⌘ ", 1);
        }
        self
    }
    pub fn note(mut self, detail: impl Into<String>) -> Self {
        self.note = detail.into();
        self
    }
    pub fn gap(mut self) -> Self {
        self.line = true;
        self
    }
    pub fn danger(mut self) -> Self {
        self.danger = true;
        self
    }
}

/// A click flips a folder. Its menu can also reach one that a collapsed
/// parent hides. That one opens together with its parents and is never
/// folded out of sight. Returns whether its row has to scroll into view.
fn toggle_folder(rows: &[Row], id: &str, closed: &mut HashSet<String>) -> bool {
    let hidden = sidebar::expand_path(rows, id, closed);
    if !closed.remove(id) && !hidden {
        closed.insert(id.to_owned());
    }
    hidden
}

impl Browser {
    pub(super) fn has_local_edits(&self) -> bool {
        self.field.saving
            || self.files.pending()
            || self.parked.values().any(isolated::Partition::has_drafts)
            || self
                .pages
                .values()
                .any(|page| !page.can_evict() || page.document.detached())
    }

    pub(super) fn install_profile(&mut self, core: Arc<Session>, cx: &mut Cx) {
        // Every page, offer and draft of the old profile ends here. A link
        // that arrived during the change was never opened. It stays queued
        // and becomes a Preview once this profile is ready.
        self.drop_all(cx);
        let old = std::mem::replace(&mut self.core, core);
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        {
            // The listener must revoke grants on the current profile even
            // when the compositor has stopped asking for frames.
            self.login = vault::Watch::start(&self.core, cx.background_executor());
        }
        cx.background_executor()
            .spawn(async move { drop(old) })
            .detach();
        self.attach_lists();
        self.prefs = self.core.preferences();
        self.sidebar = self
            .core
            .workspace_patch(self.prefs.space_id.clone(), String::new())
            .fresh;
        self.update_side(cx);
        self.restore_local(cx);
        self.tell("Device connected.");
    }

    fn change_profile(&mut self, cx: &mut Cx) {
        if self.importing || !self.core.can_switch_profile() || self.has_local_edits() {
            return;
        }
        self.dismiss();
        self.importing = true;
        let core = self.core.clone();
        let worker = cx.background_executor().clone();
        cx.spawn(async move |this,cx| {
            let result = worker.spawn(async move {core.switch_profile()}).await;
            let _ = this.update(cx,|this,cx| {
                this.importing = false;
                match result {
                    Ok(_) if this.has_local_edits() => this.tell("Save your edits and restart to finish switching profiles."),
                    Ok(next) => {
                        this.install_profile(next,cx);
                        this.tell(if this.sidebar.paired { "Using synced tabs." } else { "Using local tabs. Sync is paused." });
                    }
                    Err(_) => this.tell("Couldn’t open the other profile. Close any other window using it and try again."),
                }
                cx.notify();
            });
        }).detach();
    }

    fn pair(&mut self, cx: &mut Cx) {
        if self.importing
            || self.sidebar.locked
            || self.sidebar.paired
            || self.core.can_switch_profile()
        {
            return;
        }
        self.dismiss();
        if self.has_local_edits() {
            self.tell(
                "Finish downloads, save your edits and close recovery copies before connecting.",
            );
            return;
        }
        self.importing = true;
        let trial = self.core.has_trial();
        let selection = (!trial).then(|| {
            cx.prompt_for_paths(PathPromptOptions {
                files: true,
                directories: false,
                multiple: false,
                prompt: Some("Import device profile".into()),
            })
        });
        let session = self.core.clone();
        let worker = cx.background_executor().clone();
        cx.spawn(async move |this, cx| {
            let result = async move {
                let Some(selection) = selection else {
                    return worker
                        .spawn(async move { Ok(Some(session.join_trial()?)) })
                        .await;
                };
                let Some(path) = selection.await??.and_then(|mut items| items.pop()) else {
                    return Ok::<_, anyhow::Error>(None);
                };
                worker
                    .spawn(async move { session.import_file(&path).map(Some) })
                    .await
            }
            .await;
            let _ = this.update(cx, |this, cx| {
                this.importing = false;
                match result {
                    Ok(Some(_)) if this.has_local_edits() => {
                        this.tell("Device connected. Save your edits and restart to open sync.")
                    }
                    Ok(Some(core)) => {
                        this.install_profile(core, cx);
                    }
                    Ok(None) => {}
                    Err(_) if trial => {
                        this.tell("Couldn’t join the test. Check Tailscale and try again.")
                    }
                    Err(_) => this.tell("Couldn’t import this device profile."),
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn run(&mut self, op: Op, w: &mut Window, cx: &mut Cx) {
        if self.blocker.migration.is_some()
            && !matches!(
                op,
                Op::Minimize | Op::ZoomWindow | Op::Exit | Op::Fullscreen
            )
        {
            return;
        }
        if self.closing.is_some()
            || self.field.saving
                && !matches!(
                    op,
                    Op::Lock | Op::Minimize | Op::ZoomWindow | Op::Exit | Op::Fullscreen
                )
        {
            return;
        }
        // Route both sidebar arrows and the mouse's history buttons
        // before any action can reach the ordinary tab underneath.
        let op = match op {
            Op::Web(Web::Back | Web::Forward) if self.linked.is_some() => {
                if self.menu.is_some() {
                    return;
                }
                Op::Linked(linked::Control::History(matches!(
                    op,
                    Op::Web(Web::Forward)
                )))
            }
            other => other,
        };
        if matches!(op, Op::Paste) && !self.accepts_typing(w) {
            return;
        }
        match &op {
            Op::Paste
            | Op::Minimize
            | Op::ZoomWindow
            | Op::Compact
            | Op::Zoom(_)
            | Op::ResetZoom
            | Op::Select(_)
            | Op::Reopen
            | Op::Switch(..)
            | Op::Visit(..) => {}
            Op::Web(Web::Reload { .. } | Web::Load(_) | Web::Back | Web::Forward) => {
                self.typing = self.typing.take().map(|_| login::Typing::Paused);
            }
            _ => self.typing = None,
        }
        if let Op::ResolveEdit(choice, _) = &op
            && (!matches!(&self.menu, Some((Panel::ChooseEdit(shown), _)) if Arc::ptr_eq(choice, shown))
                || choice.space != self.sidebar.space_id)
        {
            return;
        }
        if let Op::MoveAddress(request) = &op
            && !matches!(&self.menu, Some((Panel::ConfirmMove(shown), _)) if shown == request)
        {
            return;
        }
        if let Op::Keep(offer, _) = &op
            && !matches!(&self.menu, Some((Panel::Destination(current), _)) if Arc::ptr_eq(offer, current))
        {
            return;
        }
        let at = self
            .menu
            .as_ref()
            .map(|(_, point)| *point)
            .unwrap_or_else(|| w.mouse_position());
        self.focus.focus(w, cx);
        self.cancel_question();
        self.cancel_picker();
        if let Op::SaveOffer(generation, ticket, answer) = op {
            cx.stop_propagation();
            self.answer_offer(generation, ticket, answer, w, cx);
            cx.notify();
            return;
        }
        if let Op::Password(screen, action) = op {
            cx.stop_propagation();
            self.login_action(screen, action, w, cx);
            cx.notify();
            return;
        }
        if !matches!(op, Op::Submit) {
            self.dismiss_passwords();
            if matches!(self.editing, Some(Sheet::LoginInput(_))) {
                self.dismiss();
            }
        }
        let row = self
            .menu
            .as_ref()
            .and_then(|(panel, _)| self.pointer.find(&self.items(panel)));
        // A move from a tab's menu uses what the row showed when it opened.
        let lifted = self.lifted.take().filter(
            |seen| matches!(&self.menu, Some((Panel::Tab(id) | Panel::Move(id), _)) if seen.is(id)),
        );
        self.menu = None;
        cx.stop_propagation();
        if self.gate.is_some() {
            return;
        }
        if self.core.is_isolated() {
            match op {
                Op::Lock => {
                    self.request_lock(w, cx);
                    return;
                }
                Op::Inspect(_) if self.core.is_protected() => return,
                Op::Sheet(Sheet::NewSpace | Sheet::NewIsolated)
                | Op::Isolated(_)
                | Op::Online(_)
                | Op::CheckSidebar(_)
                | Op::CopySidebarReport
                | Op::Menu(Panel::SidebarTiming)
                | Op::Pair
                | Op::LinkDevice
                | Op::ChangeServer
                | Op::RecoveryCode
                | Op::CopyLocal
                | Op::ManageDevices(_)
                | Op::StartChecks
                | Op::CancelChecks
                | Op::Menu(Panel::EngineChecks)
                | Op::ChangeProfile
                | Op::Sheet(Sheet::AddList)
                | Op::Protected(_) => return,
                Op::ImportZen if self.core.is_protected() => return,
                _ => {}
            }
        }
        if self.linked.is_some()
            && !matches!(
                &op,
                Op::Exit
                    | Op::Minimize
                    | Op::ZoomWindow
                    | Op::Fullscreen
                    | Op::Lock
                    | Op::Linked(_)
                    | Op::Disabled
            )
        {
            return;
        }
        if self.transfer.is_some()
            && !matches!(
                op,
                Op::Exit | Op::Minimize | Op::ZoomWindow | Op::Fullscreen
            )
        {
            return;
        }
        if (self.sidebar.locked || self.importing)
            && !matches!(
                op,
                Op::Lock | Op::Minimize | Op::ZoomWindow | Op::Exit | Op::Fullscreen
            )
        {
            return;
        }
        if self.preview.is_some() && !self.preview_op(&op) {
            self.tell("Dismiss Preview to return to your tabs.");
            cx.notify();
            return;
        }
        if let Op::Visit(url, false) = &op
            && let Some(space) = self.field.new_tab_space.clone()
        {
            self.submit_new_tab(space, url.clone(), w, cx);
            return;
        }
        // A chosen result has already captured its arguments. Clear the
        // overlay for clicks and keyboard submissions, including actions
        // which stay on this tab (copying or toggling a setting).
        if matches!(
            self.editing,
            Some(Sheet::Go | Sheet::New | Sheet::Split(..))
        ) && !self.field.saving
            && !matches!(op, Op::Submit | Op::Disabled | Op::Split(..))
        {
            self.dismiss();
        }
        match op {
            Op::KeepProtected(url, entry) => self.prompt_keep(url, entry, cx),
            Op::KeepIsolated(url, id) => self.choose_isolated(url, id, at, cx),
            Op::Keep(offer, folder) => self.keep_preview(offer, folder, cx),
            Op::Retry(_) | Op::Web(Web::Reload { .. })
                if self.preview.is_some() && self.page().is_some_and(|p| p.crashed()) =>
            {
                self.preview_reload(self.url(), cx);
            }
            Op::Sheet(kind) => self.show_editor(kind, w, cx),
            Op::Password(..) | Op::SaveOffer(..) => unreachable!(),
            Op::Menu(Panel::Logins(anchor)) => self.open_logins(anchor, at, cx),
            Op::Menu(panel) => {
                // “Move to…” continues the gesture that opened the tab's menu.
                let same = matches!(&panel, Panel::Tab(id) | Panel::Move(id)
                    if lifted.as_ref().is_some_and(|seen| seen.is(id)));
                self.popup(panel, at);
                if same {
                    self.lifted = lifted;
                }
                self.load_visits(cx);
            }
            Op::Update(action) => self.update_release(action, at, cx),
            Op::StartChecks | Op::CancelChecks => {
                if matches!(op, Op::StartChecks) {
                    self.checks.start();
                } else {
                    self.checks.cancel();
                }
                self.popup(Panel::EngineChecks, at);
            }
            #[cfg(any(windows, target_os = "linux"))]
            Op::ConfigureLinks(action) => self.configure_links(action, at),
            Op::Select(id) => self.select(id, cx),
            Op::Switch(space, id) => {
                if self.sidebar.space_id != space {
                    self.switch_space(space, cx);
                }
                self.select(id, cx);
            }
            Op::OpenLink(link, engine, background) => {
                self.follow(&self.active.clone(), &link, engine, background, cx);
            }
            Op::Visit(url, background) => {
                self.dismiss();
                self.open(url, background, cx);
            }
            Op::TurnVisits(older) => self.turn_visits(older, cx),
            Op::Submit => self.submit(w, cx),
            Op::NewHome => {
                self.active.clear();
                self.layout = None;
                self.saved();
            }
            Op::Restart(id, stall) => {
                if self.revision != self.core.revision() {
                    self.update_side(cx);
                }
                // A reply, a new tab generation or a remote navigation while
                // the confirmation was visible must invalidate this action.
                if self.pages.get(&id).is_some_and(|p| {
                    p.visible && p.stalled() == Some(stall) && !p.document.detached()
                }) && self.row(&id).is_some()
                {
                    let reset = self.pages[&id].retire_stalled_session();
                    self.retire(&id, cx);
                    self.select(id, cx);
                    if reset && (self.storage.generation().is_none() || self.temporary_restart()) {
                        self.tell("This page is using a fresh session. Other tabs keep their original session.");
                    }
                }
            }
            Op::Retry(id) => {
                if self
                    .pages
                    .get(&id)
                    .is_some_and(|p| p.crashed() || p.blocking.unfiltered)
                {
                    self.retire(&id, cx);
                    self.select(id, cx);
                } else {
                    self.load_in_tab(id, Web::Reload { fresh: false }, at, cx);
                }
            }
            Op::Close(id) => {
                if self.row(&id).is_some_and(|r| r.folder)
                    && !self.sidebar.rows.iter().any(|r| r.parent_id == id)
                {
                    self.close(&id, cx)
                } else if self.row(&id).is_some_and(|r| r.folder) {
                    self.popup(Panel::CloseFolder(id), at);
                } else if self.pages.get(&id).is_some_and(Page::guard_edits) {
                    self.popup(Panel::Discard(id), at);
                } else {
                    self.close(&id, cx);
                }
            }
            Op::Edit(Edit::Close, id, _) => self.close(&id, cx),
            Op::ReopenAddress(id, expected) => {
                let Some(page) = self
                    .pages
                    .get(&id)
                    .filter(|p| p.detached_address() == Some(&expected))
                else {
                    return;
                };
                match page.document.reopen_address(
                    &self.core,
                    self.sidebar.space_id.clone(),
                    expected,
                ) {
                    Ok(visit) => {
                        self.update_side(cx);
                        self.select(visit.id, cx);
                        self.tell(
                            "Opened the address in a new tab. Your draft is still in Recovered on this device.",
                        );
                    }
                    Err(e) => self.tell(e.to_string()),
                }
            }
            Op::ResolveEdit(choice, use_mine) => {
                match self.core.resolve_edit((*choice).clone(), use_mine) {
                    Ok(()) => self.tell(if use_mine {
                        "Your change is ready to sync."
                    } else {
                        "Kept the current version."
                    }),
                    Err(mellow_session::LabError::Changed) => self.tell(
                        "This choice is out of date. Open Sync to review the latest changes.",
                    ),
                    Err(error) => self.tell(error.to_string()),
                }
                self.update_side(cx);
            }
            Op::Reopen | Op::RestoreTab(_) => {
                let space = self.sidebar.space_id.clone();
                let result = if let Op::RestoreTab(token) = op {
                    self.core.restore_tab(space, token)
                } else {
                    self.core.reopen(space)
                };
                match result {
                    Ok(v) => {
                        self.update_side(cx);
                        self.select(v.id, cx);
                    }
                    Err(e) => self.tell(e.to_string()),
                }
            }
            Op::Copy(text) => {
                if !text.is_empty() {
                    cx.write_to_clipboard(ClipboardItem::new_string(text));
                    self.tell("Copied to clipboard.");
                }
            }
            Op::Paste => self.paste_page(cx),
            Op::Web(Web::Reload { .. })
                if self
                    .page()
                    .is_none_or(|p| p.crashed() || p.blocking.unfiltered) =>
            {
                let id = self.active.clone();
                self.retire(&id, cx);
                self.select(id, cx);
            }
            Op::Web(action @ (Web::Reload { .. } | Web::Load(_))) => {
                self.load_in_tab(self.active.clone(), action, at, cx);
            }
            Op::Web(action) => self.web(action),
            Op::Filter(action) => self.filter(action, row, at, w, cx),
            Op::Edit(Edit::TabEngine, id, value) => {
                self.change_engine(id, EngineChange::Set(value), at, cx);
            }
            Op::SwitchEngine(request) => self.apply_engine(request, cx),
            Op::Edit(action, id, value) => {
                if let Err(e) = self.core.perform(action, id, value) {
                    self.tell(e.to_string());
                }
                self.update_side(cx);
            }
            Op::Dock(drop) => self.dock_tabs(&drop, cx),
            Op::SwapPane {
                grid,
                expected,
                tab,
            } => {
                if let Err(error) = self.core.swap_pane(grid, expected, tab) {
                    self.tell(error.to_string());
                }
                self.update_side(cx);
            }
            Op::Unsplit {
                grid,
                expected,
                only,
            } => {
                let result = match only {
                    Some(tab) => self.core.detach_pane(grid, expected, tab),
                    None => self.core.remove_split(grid, expected),
                };
                if let Err(error) = result {
                    self.tell(error.to_string());
                }
                self.update_side(cx);
            }
            Op::ClearSelection => {
                self.selection.clear();
            }
            Op::ReviewClose(set) => self.review_close(&set, at),
            Op::CloseSelected(review) => self.close_selected(Arc::unwrap_or_clone(review), cx),
            Op::PlaceSelected(set, target, anchor) => self.move_selected(&set, target, anchor, cx),
            Op::SplitSelected(set, stacked) => self.split_selected(&set, stacked, cx),
            Op::Place {
                seen,
                placement,
                anchor,
            } => {
                if !seen.in_space(&self.sidebar.space_id) {
                    return;
                }
                match seen.place(&self.core, placement, &anchor) {
                    Ok(()) if matches!(placement, DropTarget::Inside) => {
                        self.closed.remove(&anchor);
                        self.tab_list.invalidate();
                    }
                    Ok(()) => {}
                    Err(e) => self.tell(e.to_string()),
                }
                self.update_side(cx);
            }
            Op::Relative(action, id, position, space) => {
                if let Err(e) = self.core.move_relative(action, id, position, space) {
                    self.tell(e.to_string());
                }
                self.update_side(cx);
            }
            Op::Move(id, kind, anchor) => {
                let result = match lifted.filter(|seen| seen.is(&id)) {
                    Some(seen) => seen.place(&self.core, kind, &anchor),
                    None => self.core.relocate(id, kind, anchor),
                };
                if let Err(e) = result {
                    self.tell(e.to_string());
                }
                self.update_side(cx);
            }
            Op::ReviewMove(tab, target) => self.review_move(tab, target, at),
            Op::MoveAddress(request) => self.move_address(*request, cx),
            Op::StopMove(tab, receipt) => {
                if let Err(e) = self.core.stop_address_move(tab, receipt) {
                    self.tell(e.to_string());
                }
                self.refresh_moves();
            }
            Op::Compact => {
                self.prefs.compact = !self.prefs.compact;
                self.peek = false;
                self.edge = None;
                self.outlet = None;
                self.saved();
            }
            Op::Flip => {
                self.prefs.right_side = !self.prefs.right_side;
                self.saved();
            }
            Op::Wallpaper => {
                self.prefs.wallpaper = !self.prefs.wallpaper;
                self.saved();
            }
            Op::Theme(t) => {
                self.prefs.appearance = t;
                self.saved();
            }
            Op::Search(t) => {
                self.prefs.search = t;
                self.saved();
            }
            #[cfg(any(windows, target_os = "linux"))]
            Op::PageGraphics(choice) => self.page_graphics(choice, at),
            #[cfg(target_os = "linux")]
            Op::ConfigureEngines(action) => self.configure_engines(action, at, cx),
            Op::ChangeSites(change) => self.change_sites(change, cx),
            Op::SetSiteInterval(id, days) => self.set_site_interval(id, days, at, cx),
            Op::Remember => {
                self.prefs.remember_history = !self.prefs.remember_history;
                self.saved();
            }
            Op::Download(action) => self.download_action(action, cx),
            Op::Clear => match self.core.clear_history() {
                Ok(()) => {
                    self.forget_icons(cx);
                    self.files.forget();
                    self.tell("Cleared history, site icons and the download list.")
                }
                Err(e) => self.tell(e.to_string()),
            },
            Op::Space(choice) => self.choose_space(choice, cx),
            Op::DeleteSpace(id) => {
                if let Err(e) = self.core.remove_space(id) {
                    self.tell(e.to_string());
                }
                self.update_side(cx);
            }
            Op::ToggleFolder(id) => {
                self.tab_list.invalidate();
                if toggle_folder(&self.sidebar.rows, &id, &mut self.closed) {
                    self.tab_list.reveal(&id);
                }
                self.check_selection();
            }
            Op::Pair => self.pair(cx),
            Op::LinkDevice => self.prompt_link(None, cx),
            Op::ChangeServer => {
                self.prompt_link(Some(mellow_session::LinkCommand::ChangeServer), cx)
            }
            Op::RecoveryCode => self.prompt_link(Some(mellow_session::LinkCommand::Backup), cx),
            Op::CopyLocal => self.copy_local(cx),
            Op::ManageDevices(remove) => self.manage_devices(remove.map(|d| *d), at, cx),
            Op::ChangeProfile => self.change_profile(cx),
            Op::Isolated(id) => self.open_isolated(Some(id), String::new(), cx),
            Op::ReturnToSpaces => self.return_to_main(cx),
            Op::Protected(entry) => self.prompt(entry, cx),
            Op::ImportZen => self.review_zen(None, cx),
            Op::BeforeImport => self.recovery_copy(String::new(), cx),
            Op::Online(online) => self.core.set_online(online),
            Op::CopySidebarReport => {
                if let Some(report) = self.core.sidebar_report() {
                    cx.write_to_clipboard(ClipboardItem::new_string(report));
                    self.tell("Copied to clipboard.");
                } else {
                    self.tell("This sync check has ended.");
                }
            }
            Op::CheckSidebar(start) => {
                self.core.set_sidebar_check(start);
                self.checking_sidebar = start;
            }
            Op::Lock => {
                if self.importing {
                    return;
                }
                let locked = self.sidebar.locked;
                let result = if locked {
                    self.core.unlock()
                } else {
                    self.core.lock()
                };
                if let Err(e) = result {
                    self.tell(e.to_string());
                    return;
                }
                if locked {
                    self.prefs = self.core.preferences();
                    self.sidebar = self
                        .core
                        .workspace_patch(self.prefs.space_id.clone(), String::new())
                        .fresh;
                    self.restore_local(cx);
                }
                self.update_side(cx);
            }
            Op::Fullscreen => {
                self.peek = false;
                if !self.exit_presentation() {
                    w.toggle_fullscreen();
                }
            }
            Op::Minimize => w.minimize_window(),
            Op::ZoomWindow => super::frame::toggle_maximized(w),
            Op::Exit => self.request_close(w, cx),
            Op::StartComparison(id, revision, engines, pane) => {
                self.start_comparison(id, revision, engines, pane, w, cx)
            }
            Op::Linked(control) => self.comparison_control(control, at, w, cx),
            Op::Compare(id, navigation_id, engine) => {
                if self.comparison_source(&id).is_some_and(|(r, current)| {
                    r.navigation_id == navigation_id && current != engine
                }) && self.tab_engines().supports(&engine)
                {
                    match self.core.compare_tab(id, navigation_id, engine, false) {
                        Ok(tab) => {
                            self.update_side(cx);
                            self.select(tab.id, cx);
                        }
                        Err(e) => self.tell(e.to_string()),
                    }
                }
            }
            Op::Split(a, b, vertical) => {
                // The list is live, but the tab it splits is the one chosen
                // when the sheet opened, in the layout shown then.
                let from = self.field.split.take().filter(|from| from.is(&a));
                self.dismiss();
                let done = from
                    .ok_or(mellow_session::LabError::Changed)
                    .and_then(|from| from.finish(&self.core, &self.sidebar, b, vertical));
                match done {
                    Ok(()) => {
                        self.update_side(cx);
                        self.select(a, cx);
                    }
                    Err(e) => self.tell(e.to_string()),
                }
            }
            Op::Inspect(at) => {
                if !self.page_mut().is_some_and(|p| p.inspect(at)) {
                    self.tell("Developer Tools aren’t available on this tab.");
                }
            }
            Op::FindNext(forward) => self.web(Web::Find {
                text: self.field.line.text().to_owned(),
                forward,
                next: true,
            }),
            Op::Media(action) => self.run_media(action, w, cx),
            Op::ConfigurePasswords(setting) => self.configure_passwords(setting, at),
            Op::SignIn(target) => self.start_login(target, w),
            Op::Mute(id, muted) => {
                if self.pages.contains_key(&id) || self.row(&id).is_some_and(|r| !r.folder) {
                    if muted {
                        self.muted.insert(id.clone());
                    } else {
                        self.muted.remove(&id);
                    }
                    if let Some(page) = self.pages.get_mut(&id) {
                        page.mute(muted);
                    }
                }
            }
            Op::ResetZoom => self.web(Web::Zoom(100)),
            Op::Zoom(delta) => {
                if let Some(page) = self.page_mut() {
                    let n = (page.zoom as i16 + delta).clamp(25, 400) as u16;
                    page.action(Web::Zoom(n));
                    self.tell(format!("Zoom {n}%"));
                }
            }
            Op::Disabled => {}
        }
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::{HashSet, Session, toggle_folder};

    #[test]
    fn a_hidden_folder_opens_with_its_parents_and_a_visible_one_flips() {
        let home = tempfile::tempdir().unwrap();
        let core = Session::desktop(home.path(), None).unwrap();
        let space = core.workspace(String::new()).space_id;
        let folder = |parent: &str, name: &str| {
            core.folder_with_tabs(space.clone(), parent.into(), name.into(), vec![])
                .unwrap()
        };
        let outer = folder("", "A");
        let inner = folder(&outer, "B");
        let rows = core.workspace(space.clone()).rows;

        let mut closed = HashSet::new();
        assert!(!toggle_folder(&rows, &inner, &mut closed));
        assert_eq!(closed, HashSet::from([inner.clone()]));
        assert!(!toggle_folder(&rows, &inner, &mut closed));
        assert!(closed.is_empty());

        closed = HashSet::from([outer.clone(), inner.clone()]);
        assert!(toggle_folder(&rows, &inner, &mut closed));
        assert!(closed.is_empty());

        closed = HashSet::from([outer]);
        assert!(toggle_folder(&rows, &inner, &mut closed));
        assert!(closed.is_empty());
    }
}
