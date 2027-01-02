//! Browser chrome for Windows, Linux and macOS. The page owns the whole
//! canvas. Everything that persists on screen lives in one sidebar.
mod accessibility;
mod address_move;
#[cfg(all(target_os = "macos", feature = "mac-webkit-tabs"))]
mod apple;
mod blocking;
mod capture;
mod choice;
mod close;
mod command;
mod connectivity;
mod devices;
mod dialog;
mod downloads;
mod drag;
mod engine;
#[cfg(target_os = "linux")]
mod engine_options;
mod field_button;
mod finder;
mod frame;
mod input;
#[cfg(all(test, feature = "windows-ladybird", any(windows, target_os = "linux")))]
mod installed_ladybird;
mod isolated;
mod keep;
mod keys;
mod linked;
mod login;
mod menus;
#[cfg(any(windows, target_os = "linux"))]
mod page_graphics;
#[cfg(test)]
mod page_links;
mod panes;
mod passwords;
mod preedit;
mod presentation;
mod preview;
mod rules;
#[cfg(any(
    all(target_os = "linux", feature = "ladybird-site"),
    feature = "ladybird-guide",
    feature = "mac-webkit"
))]
pub(super) mod sample;
mod selection;
mod sidebar;
mod site_data;
mod switcher;
mod theme;
mod transfer;
mod updates;
mod upload;
mod vault;
mod visits;
#[cfg(any(windows, target_os = "linux"))]
#[cfg_attr(windows, path = "windows_links.rs")]
#[cfg_attr(target_os = "linux", path = "linux_links.rs")]
mod web_links;
mod workspaces;

use command::{Entry, Op, Panel, Sheet};
use engine::{EngineChange, SwitchRequest};
use gpui::{Image, ImageFormat, prelude::*, *};
use mellow_desktop::{
    document::Change,
    editor::Line,
    engine_check::{Checks, State as CheckState},
    incoming::Inbox,
    layout::{self, Pos, Rect, rect},
    page::{Adapters, Page, PageLink, Profile, Signal},
};
use mellow_host::{Button as WebButton, Edit as WebEdit, Input, WebAction as Web};
use mellow_session::{
    Action as Edit, DropTarget, Layout, Preferences, Row, Session, Sidebar, SpaceChoice, SpaceKind,
    Visit,
};
use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
    time::{Duration, Instant},
};
use theme::*;

type Cx<'a> = Context<'a, Browser>;

const ADDRESS_WARNING: &str = "Couldn’t save the new address. Copy it before closing this page.";

#[derive(Default)]
struct Output(tokio::sync::Notify);

impl std::task::Wake for Output {
    fn wake(self: Arc<Self>) {
        self.0.notify_one();
    }

    fn wake_by_ref(self: &Arc<Self>) {
        self.0.notify_one();
    }
}

pub struct Browser {
    focus: FocusHandle,
    closing: Option<close::Review>,
    inbox: Inbox,
    activated: bool,
    #[cfg(windows)]
    shield: vault::Shield,
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    login: vault::Watch,
    releasing_media: bool,
    typing: Option<login::Typing>,
    passwords: passwords::Passwords,
    field_button: field_button::FieldButton,
    gate: Option<vault::Gate>,
    parked: isolated::Parked,
    space_swipe: workspaces::Swipe,
    core: Arc<Session>,
    connectivity: Option<connectivity::Watch>,
    preview: Option<preview::Preview>,
    linked: Option<Box<mellow_desktop::page::comparison::Comparison>>,
    sidebar: Sidebar,
    tab_list: sidebar::TabList,
    recents: mellow_desktop::switcher::Recents,
    visits: visits::Visits,
    switcher: Option<switcher::Switcher>,
    prefs: Preferences,
    revision: u64,
    active: String,
    selection: selection::Selection,
    cancel_drag: bool,
    history: HashMap<String, String>,
    closed: HashSet<String>,
    muted: HashSet<String>,
    pages: HashMap<String, Page>,
    storage: mellow_desktop::page::Storage,
    /// The ordinary Spaces that the shared profile has rules for.
    filtered: Vec<String>,
    site_days: u16,
    files: downloads::Files,
    updates: updates::Updates,
    blocker: blocking::Blocker,
    checks: Checks,
    icons: HashMap<String, (String, Arc<RenderImage>)>,
    icon_generation: u64,
    wallpaper: Arc<Image>,
    theme: Theme,
    layout: Option<Layout>,
    content: Rect,
    scale: f32,
    full: bool,
    presentation: presentation::Presentation,
    peek: bool,
    caption_keys: keys::CaptionKeys,
    edge: Option<Instant>,
    outlet: Option<Instant>,
    resize: Option<Resize>,
    message: Option<(String, Instant)>,
    question: Option<dialog::Question>,
    picker: Option<upload::Picker>,
    editing: Option<Sheet>,
    field: input::Field,
    composition: preedit::Composition,
    rules: Option<rules::Editor>,
    menu: Option<(Panel, Pos)>,
    /// The row behind an open tab menu, as it looked when the menu opened.
    lifted: Option<drag::Pickup>,
    /// The highlighted menu row. Sync can move or remove rows while a menu
    /// is open, so this follows the row instead of its place in the list.
    pointer: choice::Choice,
    choice: choice::Choice,
    choice_scroll: ScrollHandle,
    mouse_page: Option<(String, WebButton, Option<Pos>)>,
    importing: bool,
    interrupted: Vec<mellow_session::AddressMove>,
    transfer: Option<transfer::Transfer>,
    recovery: u64,
    time: String,
    date: String,
    clock_tick: Instant,
    checking_sidebar: bool,
    last_title: String,
    /// The window has shown its first frame.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    drawn: bool,
}

enum Resize {
    Sidebar,
    Scrollbar(Pixels),
    Divider {
        layout: Layout,
        id: String,
        percent: u8,
    },
}

impl Browser {
    pub fn new(
        core: Arc<Session>,
        inbox: Inbox,
        zen: Option<Vec<std::path::PathBuf>>,
        data: std::path::PathBuf,
        window: &mut Window,
        cx: &mut Cx,
    ) -> Self {
        #[cfg(all(target_os = "macos", feature = "mac-webkit-tabs"))]
        apple::bindings(cx);
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        let prefs = core.preferences();
        let sidebar = core
            .workspace_patch(prefs.space_id.clone(), String::new())
            .fresh;
        let revision = core.revision();
        let theme = Theme::from(&prefs.appearance, window.appearance());
        let wallpaper = Arc::new(Image::from_bytes(
            ImageFormat::Jpeg,
            include_bytes!("../../../../artwork/stillwater.jpg").to_vec(),
        ));
        cx.spawn_in(window, async move |entity, cx| {
            let output = Arc::new(Output::default());
            let waker = std::task::Waker::from(output.clone());
            loop {
                let started = Instant::now();
                let Ok((changes, interval, activate)) = entity.update(cx, |this, cx| {
                    let changes = this.core.sidebar_changed();
                    let interval = this.tick(&waker, cx);
                    (changes, interval, this.inbox.take_activation())
                }) else {
                    break;
                };
                if activate {
                    let _ = cx.update(|window, _| window.activate_window());
                }
                // Race the fallback against both sources of visible updates.
                // Coalesce bursts from all views and leave time for user input
                // even if a page continuously publishes new events.
                let executor = cx.background_executor();
                let earliest = (started + Duration::from_millis(4))
                    .max(Instant::now() + Duration::from_millis(1));
                tokio::select! {
                    _ = changes => {},
                    _ = output.0.notified() => {},
                    _ = executor.timer(Duration::from_millis(interval)) => continue,
                }
                if let Some(delay) = earliest.checked_duration_since(Instant::now()) {
                    executor.timer(delay).await;
                }
            }
        })
        .detach();
        let time = jiff::Zoned::now();
        let active = prefs.selected_tab.clone();
        let mut this = Self {
            #[cfg(any(target_os = "linux", target_os = "macos"))]
            login: vault::Watch::start(&core, cx.background_executor()),
            core,
            connectivity: None,
            inbox,
            closing: None,
            activated: window.is_window_active(),
            #[cfg(windows)]
            shield: Default::default(),
            releasing_media: false,
            typing: None,
            passwords: Default::default(),
            field_button: Default::default(),
            gate: None,
            parked: isolated::Parked::default(),
            space_swipe: Default::default(),
            preview: None,
            linked: None,
            focus,
            prefs,
            sidebar,
            tab_list: Default::default(),
            recents: Default::default(),
            visits: Default::default(),
            switcher: None,
            revision,
            theme,
            wallpaper,
            active,
            selection: Default::default(),
            cancel_drag: false,
            layout: None,
            icons: HashMap::new(),
            icon_generation: 0,
            history: HashMap::new(),
            closed: HashSet::new(),
            muted: HashSet::new(),
            pages: HashMap::new(),
            storage: Default::default(),
            filtered: vec![],
            site_days: 0,
            files: Default::default(),
            updates: updates::Updates::new(data.join("updates")),
            // Before anything can open a profile of an earlier version.
            blocker: blocking::Blocker::new(&data),
            checks: Checks::default(),
            content: rect(232., 7., 920., 752.),
            scale: window.scale_factor(),
            full: false,
            presentation: Default::default(),
            peek: false,
            caption_keys: Default::default(),
            edge: None,
            outlet: None,
            resize: None,
            message: None,
            question: None,
            picker: None,
            editing: None,
            field: input::Field::default(),
            composition: Default::default(),
            rules: None,
            menu: None,
            lifted: None,
            pointer: Default::default(),
            choice: Default::default(),
            choice_scroll: ScrollHandle::new(),
            mouse_page: None,
            importing: false,
            interrupted: vec![],
            transfer: None,
            recovery: 0,
            time: time.strftime("%H:%M").to_string(),
            date: time.strftime("%A, %-d %B").to_string(),
            clock_tick: Instant::now(),
            checking_sidebar: false,
            last_title: String::new(),
            #[cfg(any(target_os = "linux", target_os = "macos"))]
            drawn: false,
        };
        this.guard_window(window, cx);
        this.guard_close(window, cx);
        if this.row(&this.active).is_none() {
            this.active.clear();
        }
        this.tab_list.reveal(&this.active);
        this.layout = this.core.layout(this.active.clone());
        this.start_lists(data);
        if zen.is_some() {
            this.restore_local(cx);
            this.review_zen(zen, cx);
        } else {
            this.restore_window(cx);
        }
        this
    }

    #[cfg(any(windows, target_os = "linux"))]
    fn can_register_links(&self) -> bool {
        self.inbox.handles_default_profile() && !self.core.is_isolated()
    }

    fn row(&self, id: &str) -> Option<&Row> {
        self.sidebar
            .essentials
            .iter()
            .chain(&self.sidebar.rows)
            .find(|r| r.id == id)
    }
    fn page(&self) -> Option<&Page> {
        self.pages.get(&self.active)
    }
    fn page_mut(&mut self) -> Option<&mut Page> {
        self.pages.get_mut(&self.active)
    }
    fn url(&self) -> String {
        self.page()
            .map(|p| p.document.url.clone())
            .or_else(|| self.row(&self.active).map(|r| r.url.clone()))
            .unwrap_or_default()
    }
    fn saved(&mut self) {
        if self.sidebar.locked || self.preview.is_some() {
            return;
        }
        self.prefs.space_id = self.sidebar.space_id.clone();
        self.recents.remember(&self.active);
        self.prefs.selected_tab = self.active.clone();
        if let Err(e) = self.core.save_preferences(self.prefs.clone()) {
            self.tell(e.to_string());
        }
    }
    fn tell(&mut self, s: impl Into<String>) {
        self.message = Some((s.into(), Instant::now()));
    }
    fn switch_interrupted(&mut self, id: &str) {
        if id == self.active && self.row(id).is_some() && self.message.is_none() {
            self.tell("This tab changed elsewhere. Choose the engine again.");
        }
    }
    fn update_side(&mut self, cx: &mut Cx) {
        // Following a peer can save preferences or check the journal. Keep
        // the earlier revision until the editor finishes, except on lock.
        if self.field.saving && !self.core.is_locked() {
            return;
        }
        self.revision = self.core.revision();
        let page = self
            .page()
            .filter(|page| !page.document.detached())
            .map(|_| self.active.clone());
        let space = self.sidebar.space_id.clone();
        self.core.refresh_page_workspace(&mut self.sidebar, page);
        if !self.pages.is_empty() || !self.parked.is_empty() {
            self.send_rules();
        }
        if !self.sidebar.locked && self.sidebar.space_id != space {
            self.selection.clear();
            if self.row(&self.active).is_some() {
                self.tab_list.reveal(&self.active);
                self.saved();
            }
        } else {
            self.check_selection();
        }
        if self.sidebar.locked {
            if self.core.is_isolated() && self.parked.contains_key(&None) {
                self.close_partition(cx);
            } else {
                self.inbox.forget();
                self.drop_all(cx);
            }
            return;
        }
        if !self.interrupted.is_empty() {
            self.interrupted = self.core.pending_address_moves();
        }
        let switching = self
            .page()
            .and_then(Page::switching)
            .map(|_| self.active.clone());
        let mut retire = vec![];
        let mut detach = vec![];
        let mut previous = vec![];
        let mut follow = HashSet::new();
        for (id, page) in &mut self.pages {
            page.follow_preference(
                || {
                    self.sidebar
                        .essentials
                        .iter()
                        .chain(&self.sidebar.rows)
                        .find(|row| row.id == *id)
                        .map(|row| row.requested.as_str())
                },
                cx,
            );
            let change = page.reconcile(&self.core);
            if change == Change::Unchanged {
                continue;
            }
            page.cancel_switch(cx);
            let live = (page.visible || *id == self.active || self.presentation.covered(id))
                && !page.crashed();
            if live && page.document.should_follow() {
                self.presentation.defer_follow(id);
                follow.insert(id.clone());
            }
            match change {
                Change::Retire if page.document.was_replaced() && live => previous.push(id.clone()),
                Change::Retire => retire.push(id.clone()),
                Change::Preserve => detach.push(id.clone()),
                _ => {}
            }
        }
        for id in retire {
            self.retire(&id, cx);
        }
        // A conflict needs a choice. Leave both destinations accessible.
        for id in previous {
            if let Some(page) = self.pages.remove(&id) {
                self.preserve(&id, page);
                self.tell(
                    "This tab changed while you were offline. Your previous page is in Recovered on this device.",
                );
            }
        }
        for id in detach {
            if let Some(page) = self.pages.remove(&id) {
                let owner = page.document.recovery_space(&self.core);
                let kept = self.preserve(&id, page);
                if follow.contains(&id) {
                    self.tell("Your edits are in Recovered on this device.");
                    continue;
                }
                self.recents.replace(&id, &kept);
                if let Some(space) = owner
                    && self.history.get(&space) == Some(&id)
                {
                    self.history.insert(space, kept.clone());
                }
                if self.active == id {
                    self.tab_list.reveal(&kept);
                    self.active = kept.clone();
                }
                if let Some(preview) = self.preview.as_mut().filter(|p| p.previous == id) {
                    preview.previous = kept;
                }
                self.tell("Your edits are in Recovered on this device.");
            }
        }
        if !self.active.is_empty()
            && self.row(&self.active).is_none()
            && self.active != preview::KEY
            && !self.recovered_here(&self.active)
        {
            // A peer may have closed the pane we were reading. Stay on
            // its visible sibling when possible, without opening a new
            // page or leaving a recovered draft. A full-screen page and
            // a single tab have no other pane on screen.
            let previous = self.layout.as_ref().filter(|layout| {
                !self.presenting() && layout.panes.iter().any(|pane| pane.tab == self.active)
            });
            let next = previous.and_then(|layout| {
                layout
                    .pair
                    .tabs
                    .iter()
                    .chain(layout.panes.iter().map(|pane| &pane.tab))
                    .find(|tab| self.row(tab).is_some())
                    .cloned()
            });
            self.active = next.unwrap_or_default();
            if !self.active.is_empty() {
                self.tab_list.reveal(&self.active);
                self.saved();
            }
        }
        self.refresh_switcher();
        self.layout = self.core.layout(self.active.clone());
        self.presentation
            .keep_panes(&self.active, self.layout.as_ref());
        if !follow.is_empty() {
            // Only replace an existing pane that is still on display. A peer
            // opening a background tab or adding a split starts no requests.
            for (id, bounds) in self.rectangles() {
                if follow.contains(&id) {
                    self.load_pane(id, bounds, true);
                }
            }
        }
        if let Some(id) = switching
            && self.page().and_then(Page::switching).is_none()
        {
            self.switch_interrupted(&id);
        }
        if let Some(Resize::Divider { layout, .. }) = &self.resize
            && self
                .layout
                .as_ref()
                .is_none_or(|actual| actual.revision != layout.revision)
        {
            self.resize = None;
        }
        cx.notify();
    }
    fn recovered_here(&self, id: &str) -> bool {
        self.pages
            .get(id)
            .and_then(|p| p.document.recovery_space(&self.core))
            .is_some_and(|s| s == self.sidebar.space_id)
    }
    fn recovered(&self) -> Vec<(&String, &Page)> {
        let mut pages: Vec<_> = self
            .pages
            .iter()
            .filter(|(id, _)| self.recovered_here(id))
            .collect();
        pages.sort_by_key(|(_, page)| std::cmp::Reverse(page.touched));
        pages
    }
    fn preserve(&mut self, id: &str, mut page: Page) -> String {
        debug_assert!(page.document.detached());
        page.leave_fullscreen();
        self.recovery += 1;
        let kept = format!("local-{}", self.recovery);
        if let Some(icon) = self.icons.remove(id) {
            self.icons.insert(kept.clone(), icon);
        }
        if self.muted.contains(id) {
            self.muted.insert(kept.clone());
        }
        self.pages.insert(kept.clone(), page);
        kept
    }
    fn retire(&mut self, id: &str, cx: &mut Cx) {
        if self.muted.contains(id)
            && (id == preview::KEY || self.core.current_visit(id.to_owned()).is_none())
        {
            self.muted.remove(id);
        }
        if let Some(mut page) = self.pages.remove(id) {
            if page.download.as_ref().is_some_and(|f| !f.offered()) && self.preview.is_none() {
                self.tell("Closing the tab cancelled its download.");
            }
            page.retire(cx);
        }
        if let Some((_, icon)) = self.icons.remove(id) {
            cx.drop_image(icon, None);
        }
    }
    fn forget_icons(&mut self, cx: &mut Cx) {
        self.icon_generation += 1;
        for (_, (_, icon)) in self.icons.drain() {
            cx.drop_image(icon, None);
        }
    }

    fn restore_window(&mut self, cx: &mut Cx) {
        if !self.restore_local(cx) {
            return;
        }
        // A link from another app opens in Preview instead. Only the local
        // window selection can start pages here, never a sidebar update.
        self.receive_link(cx);
        if self.preview.is_none()
            && self.active == self.prefs.selected_tab
            && self.row(&self.active).is_some_and(|row| !row.folder)
        {
            self.open_visible_panes();
        }
    }

    fn restore_local(&mut self, cx: &mut Cx) -> bool {
        self.refresh_moves();
        if self.sidebar.locked || self.blocker.migration.is_some() {
            return false;
        }
        let ready = self.prepare_storage(Some(cx));
        let core = self.core.clone();
        let generation = self.icon_generation;
        cx.spawn(async move |entity, cx| {
            let saved = cx
                .background_executor()
                .spawn(async move { core.saved_icons() })
                .await;
            let _ = entity.update(cx, |this, cx| {
                // A lock, profile switch or history clear invalidates in-flight work.
                if generation != this.icon_generation || this.sidebar.locked {
                    return;
                }
                for entry in saved {
                    if let std::collections::hash_map::Entry::Vacant(slot) =
                        this.icons.entry(entry.tab)
                        && let Some(icon) =
                            mellow_desktop::page::image(entry.width, entry.height, entry.bgra)
                    {
                        slot.insert((entry.navigation_id, icon));
                    }
                }
                cx.notify();
            });
        })
        .detach();
        ready
    }

    fn drop_all(&mut self, cx: &mut Cx) {
        self.forget_passwords();
        self.presentation.forget_panes();
        self.checks.cancel();
        self.cancel_drag |= cx.has_active_drag();
        self.end_comparison(cx);
        self.closing = None;
        self.dismiss_transfer();
        self.leave_partitions(cx);
        self.release_gate(cx);
        self.preview = None;
        for (_, mut page) in self.pages.drain() {
            page.retire(cx);
        }
        isolated::clear_storage(&mut self.storage, cx);
        self.forget_icons(cx);
        self.blocker.forget();
        self.interrupted.clear();
        self.files = Default::default();
        self.selection.clear();
        self.history.clear();
        self.closed.clear();
        self.muted.clear();
        self.tab_list = Default::default();
        self.recents = Default::default();
        self.active.clear();
        self.layout = None;
        self.message = None;
        self.mouse_page = None;
        self.resize = None;
        self.dismiss();
        self.peek = false;
        self.prefs = Preferences::default();
    }
    fn tick(&mut self, output: &std::task::Waker, cx: &mut Cx) -> u64 {
        #[cfg(windows)]
        self.check_windows_lock(cx);
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        self.check_device_lock(cx);
        if self.core.is_protected()
            && !self.core.protected_display(
                self.activated
                    && (self
                        .linked
                        .as_ref()
                        .is_some_and(|session| session.panes.iter().any(|pane| !pane.failed))
                        || self
                            .pages
                            .values()
                            .any(|page| page.visible && !page.crashed())),
            )
        {
            self.close_partition(cx);
            return 16;
        }
        if self.sidebar.paired {
            if self
                .connectivity
                .get_or_insert_with(connectivity::Watch::start)
                .poll()
            {
                self.ordinary_core().unwrap_or(&self.core).resume_sync();
            }
        } else {
            self.connectivity = None;
        }
        if self.core.revision() != self.revision {
            self.update_side(cx);
        }
        self.receive_link(cx);
        let mut change = self.reveal_switcher();
        change |= self.presentation.hide_notice();
        change |= self.checks.poll()
            && matches!(self.menu, Some((Panel::EngineChecks | Panel::About, _)));
        change |=
            self.updates.poll() && matches!(self.menu, Some((Panel::Updates | Panel::Settings, _)));
        if self.clock_tick.elapsed() > Duration::from_secs(1) {
            self.expire_partitions(false, cx);
            #[cfg(any(target_os = "linux", target_os = "macos"))]
            self.compile_ahead();
            self.clock_tick = Instant::now();
            change |= self.sidebar.paired
                && matches!(self.menu, Some((Panel::Sync | Panel::SidebarTiming, _)));
            change |= self.pages.values().any(|p| p.visible && p.preparing());
            // A download reports its progress without an event.
            if matches!(
                self.menu,
                Some((
                    Panel::Filters | Panel::FilterGroup(_) | Panel::FilterList(_),
                    _
                ))
            ) {
                self.blocker.forget();
                change = true;
            }
            if self.checking_sidebar {
                self.checking_sidebar = self
                    .ordinary_core()
                    .unwrap_or(&self.core)
                    .sidebar_check()
                    .is_some_and(|check| check.active);
                change = true;
            }
            for space in self.parked.values_mut() {
                change |= space.poll(cx);
            }
            let now = jiff::Zoned::now();
            let time = now.strftime("%H:%M").to_string();
            if time != self.time {
                self.time = time;
                self.date = now.strftime("%A, %-d %B").to_string();
                change |= self.active.is_empty();
            }
        }
        if self.message.as_ref().is_some_and(|(message, at)| {
            at.elapsed() > Duration::from_secs(5)
                || (message == ADDRESS_WARNING
                    && !self.page().is_some_and(|p| p.document.address_unsaved()))
        }) {
            self.message = None;
            change = true;
        }
        if self
            .edge
            .is_some_and(|at| at.elapsed() > Duration::from_millis(105))
        {
            self.peek = true;
            self.edge = None;
            change = true;
        }
        if self
            .outlet
            .is_some_and(|at| at.elapsed() > Duration::from_millis(220))
            && self.menu.is_none()
            && self.resize.is_none()
        {
            self.peek = false;
            self.outlet = None;
            change = true;
        }
        if (self.editing.is_some() || self.question_input()) && self.field.pulse() {
            change = true;
        }
        let mut signals = Vec::new();
        let mut subscribed = true;
        // A waiting editor has the session writer. Pages keep painting and
        // record what they reported, in order, once it is free again.
        let hold = self.field.saving;
        let mut stale = false;
        for (id, page) in self.pages.iter_mut() {
            subscribed &= page.wake_on_output(output);
            let mut queue = vec![];
            change |= page.poll(&self.core, hold, &mut queue, cx);
            stale |= !hold && page.reconcile_due();
            signals.extend(queue.into_iter().map(|s| (id.clone(), s)));
        }
        change |= self.update_media();
        if let Some((Panel::ConfirmRestart(id, at), _)) = &self.menu
            && self.pages.get(id).and_then(Page::stalled) != Some(*at)
        {
            self.menu = None;
            change = true;
        }
        if let Some((Panel::Page(link, ..), _)) = &self.menu
            && self.page().is_none_or(|page| !page.owns_link(link))
        {
            self.dismiss();
            change = true;
        }
        for (id, signal) in signals {
            match signal {
                Signal::Icon(revision, image) => {
                    if let Some((_, old)) = self.icons.insert(id, (revision, image)) {
                        cx.drop_image(old, None);
                    }
                }
                Signal::Open(..) | Signal::Context { .. }
                    if self.gate.is_some()
                        || self.transfer.is_some()
                        || self.importing
                        || self.field.saving
                        || self.rules.is_some()
                        || self.blocker.migration.is_some() => {}
                Signal::Open(link, background) => {
                    self.follow(&id, &link, "Inherit", background, cx);
                }
                Signal::Preserve(original) => {
                    self.preserve(&id, *original);
                    self.tell("The original page is in Recovered on this device.");
                }
                Signal::SwitchInterrupted => self.switch_interrupted(&id),
                Signal::SwitchFailed(engine) => self.tell(format!(
                    "Couldn’t open this page in {engine}. The original is still open."
                )),
                Signal::InspectorFailed => {
                    self.tell("Couldn’t open Developer Tools for this page.")
                }
                Signal::DownloadOffered => {
                    if self.preview.is_none() && (self.prefs.compact || self.full) {
                        self.tell(if cfg!(target_os = "macos") {
                            "Download available · ⌘ J"
                        } else {
                            "Download available · Ctrl J"
                        });
                    }
                }
                Signal::Saving(job) => self.files.saving(job),
                Signal::DownloadFailed(why) => {
                    if self.preview.is_none() {
                        self.tell(why);
                    }
                }
                Signal::AddressNotSaved => {
                    if id == self.active && self.page().is_some_and(|p| p.document.address_unsaved()) {
                        self.tell(ADDRESS_WARNING);
                    }
                }
                Signal::SoundFailed => self.tell("Couldn’t change sound for this tab."),
                Signal::RulesReady(confirmed) => self.rules_ready(&id, confirmed),
                Signal::Refused => self.tell("Mellow Next blocked this page’s request."),
                Signal::InputInterrupted if self.typing.is_some() && !self.review_typing() => {
                    self.tell("Typing paused. Press Escape and check the page before trying again.");
                }
                Signal::InputInterrupted => self.tell("Mellow Next couldn’t confirm which field to use. Click the field and try again."),
                Signal::Context {
                    link,
                    x,
                    y,
                    editable,
                    selection,
                } => {
                    if let Some(page) = self.pages.get(&id).filter(|p| p.owns_link(&link)) {
                        let at = page.bounds.origin + point(px(x as f32), px(y as f32));
                        if self.active == id {
                            self.popup(
                                Panel::Page(
                                    link,
                                    editable,
                                    selection,
                                    (x.max(0) as u32, y.max(0) as u32),
                                ),
                                at,
                            );
                        }
                    }
                }
            }
        }
        if stale || self.core.revision() != self.revision {
            self.update_side(cx);
        }
        if let Some(message) = self.files.poll()
            && self.preview.is_none()
            && self.gate.is_none()
        {
            self.tell(message);
            change = true;
        }
        self.load_visits(cx);
        let space = self.space_key();
        if let Some(linked) = &mut self.linked {
            change |= linked.poll(cx);
            if linked.opening() {
                let profile =
                    Profile::for_comparison(&mut self.storage, self.core.is_protected(), space);
                linked.open_waiting(profile);
                change = true;
            }
        } else {
            change |= self.sync_question();
            change |= self.sync_picker();
        }
        change |= self.poll_passwords();
        if change {
            cx.notify();
        }
        if self.linked.is_some() {
            7
        } else if !subscribed
            || self.core.is_protected()
            || self.passwords.busy()
            || self.edge.is_some()
            || self.outlet.is_some()
            || self.editing.is_some()
            || self.question_input()
        {
            12
        } else if self.pages.is_empty() {
            32
        } else {
            50
        }
    }
    fn retire_idle(&mut self, cx: &mut Cx) {
        // Keep local back stacks warm. Never evict a draft to make room.
        while self.page_count() > 8 {
            if self.evict_parked(cx) {
                continue;
            }
            let Some(id) = self
                .pages
                .iter()
                .filter(|(id, p)| !p.visible && p.can_evict() && **id != self.active)
                .min_by_key(|(_, p)| p.touched)
                .map(|(id, _)| id.clone())
            else {
                break;
            };
            if self.recovered_here(&id) {
                self.retire(&id, cx);
            } else if let Some(mut page) = self.pages.remove(&id) {
                page.retire(cx);
            }
        }
    }
    fn load_pane(&mut self, id: String, bounds: Rect, follow: bool) {
        if let Some(row) = self.row(&id).cloned()
            && mellow_address::page(&row.url).is_some()
        {
            // A profile without its settings filters everything.
            self.send_rules();
            let space = self.space_key();
            let profile = Profile::new(&mut self.storage, space);
            let mut page = Page::open(&row, bounds, self.scale, &self.core, profile);
            if follow {
                page.document.follow_peer();
            }
            if self.muted.contains(&id) {
                page.mute(true);
            }
            page.document.viewed_in(&self.core, &self.sidebar.space_id);
            if row.requested != "Inherit" && row.requested != page.engine {
                self.tell(format!(
                    "{} is unavailable here. This tab is using {}.",
                    row.requested, page.engine
                ));
            }
            self.pages.insert(id, page);
        }
    }
    fn open_visible_panes(&mut self) {
        for (id, bounds) in self.rectangles() {
            if let Some(page) = self.pages.get_mut(&id) {
                page.document.viewed_in(&self.core, &self.sidebar.space_id);
                continue;
            }
            self.load_pane(id, bounds, false);
        }
    }

    fn select(&mut self, id: String, cx: &mut Cx) {
        self.selection.clear();
        if !self.recovered_here(&id) && self.row(&id).is_none_or(|r| r.folder || r.url.is_empty()) {
            return;
        }
        if !self.prepare_storage(None) {
            cx.notify();
            return;
        }
        if sidebar::expand_path(&self.sidebar.rows, &id, &mut self.closed) {
            self.tab_list.invalidate();
        }
        self.tab_list.reveal(&id);
        self.active = id;
        self.layout = self.core.layout(self.active.clone());
        self.open_visible_panes();
        if let Some(page) = self.page_mut() {
            page.touched = Instant::now();
        }
        self.dismiss();
        self.retire_idle(cx);
        self.saved();
        cx.notify();
    }
    fn follow(
        &mut self,
        source: &str,
        link: &PageLink,
        engine: &str,
        background: bool,
        cx: &mut Cx,
    ) {
        let Some(page) = self.pages.get(source).filter(|page| page.owns_link(link)) else {
            return;
        };
        if self.preview.is_some() || link.url.is_empty() {
            return;
        }
        let Some(revision) = page.document.navigation_id() else {
            return;
        };
        if engine != "Inherit" && !self.tab_engines().supports(engine) {
            self.tell("This engine is unavailable on this device.");
            return;
        }
        // A synced preference can change under a running document, and an
        // Essential ignores the current Space's default. Copy the live engine
        // only if normal inheritance would reopen this link in another one.
        let engine = if engine == "Inherit"
            && self.row(source).is_some_and(|row| {
                if row.requested == "Inherit" {
                    let fresh = if self.sidebar.space_engine == "Inherit" {
                        &self.sidebar.global_engine
                    } else {
                        &self.sidebar.space_engine
                    };
                    page.engine != self.tab_engines().resolve(fresh)
                } else {
                    row.requested != page.engine
                }
            }) {
            page.engine
        } else {
            engine
        };
        let visit = self.core.open_page_link(
            self.sidebar.space_id.clone(),
            source.into(),
            revision.into(),
            link.url.clone(),
            engine.into(),
        );
        self.show_opened(visit, background, cx);
    }

    fn open(&mut self, url: String, background: bool, cx: &mut Cx) {
        let visit = self.core.open_url(self.sidebar.space_id.clone(), url);
        self.show_opened(visit, background, cx);
    }

    fn show_opened(
        &mut self,
        visit: Result<Visit, mellow_session::LabError>,
        background: bool,
        cx: &mut Cx,
    ) {
        match visit {
            Ok(Visit { id, .. }) => {
                self.update_side(cx);
                if !background {
                    self.select(id, cx);
                }
            }
            Err(e) => self.tell(e.to_string()),
        }
    }
    fn switch_space(&mut self, id: String, cx: &mut Cx) {
        self.forget_passwords();
        self.selection.clear();
        self.history
            .insert(self.sidebar.space_id.clone(), self.active.clone());
        self.sidebar = self.core.workspace_patch(id.clone(), String::new()).fresh;
        let selected = self.history.get(&id).cloned().unwrap_or_default();
        self.active = if self.row(&selected).is_some() || self.recovered_here(&selected) {
            selected
        } else {
            String::new()
        };
        // Returning to a Space can show its last Essential without a click.
        // Keep the live draft here if a peer closes it. Don't start an unloaded page.
        if let Some(page) = self.pages.get_mut(&self.active) {
            page.document.viewed_in(&self.core, &self.sidebar.space_id);
        }
        self.tab_list.reveal(&self.active);
        self.update_side(cx);
        self.dismiss();
        self.saved();
    }
    // Closing a visible tab may beat the last network request. Finish the
    // already committed visit before closing removes its tab revision.
    fn finish_visit(&mut self, id: &str) {
        if !self.core.is_isolated()
            && let Some(page) = self.pages.get_mut(id)
            && page.failure.is_none()
        {
            page.document.loaded(&self.core, true);
        }
    }

    fn close(&mut self, id: &str, cx: &mut Cx) {
        if id == preview::KEY {
            self.end_preview(cx);
            return;
        }
        if id.is_empty() {
            return;
        }
        let local = self.pages.get(id).is_some_and(|p| p.document.detached());
        let next = if id == self.active {
            self.pages
                .iter()
                .filter(|(k, p)| {
                    k.as_str() != id && !p.document.detached() && self.row(k).is_some()
                })
                .max_by_key(|(_, p)| p.touched)
                .map(|(k, _)| k.clone())
                .unwrap_or_default()
        } else {
            self.active.clone()
        };
        if !local {
            let result = if self.row(id).is_some_and(|r| r.folder) {
                self.core
                    .perform(Edit::Close, id.into(), String::new())
                    .map(|_| ())
            } else {
                self.finish_visit(id);
                self.core.close_tab(id.into())
            };
            if let Err(e) = result {
                self.tell(e.to_string());
                return;
            }
        }
        self.retire(id, cx);
        self.active = next;
        self.update_side(cx);
        self.saved();
    }
    fn web(&mut self, action: Web) {
        if self.linked.is_some() {
            return;
        }
        if let Some(page) = self.page_mut() {
            page.action(action);
        }
    }
    fn dismiss(&mut self) {
        self.dismiss_passwords();
        self.dismiss_media();
        self.visits.reset();
        self.switcher = None;
        self.cancel_question();
        self.cancel_picker();
        self.editing = None;
        self.menu = None;
        self.pointer = Default::default();
        self.choice = Default::default();
        self.choice_scroll = ScrollHandle::new();
        self.field = input::Field::default();
        self.rules = None;
    }
    fn popup(&mut self, panel: Panel, at: Pos) {
        self.dismiss();
        let entries = self.items(&panel);
        self.pointer.pick(&entries, 0);
        self.lifted = match &panel {
            Panel::Tab(id) | Panel::Move(id) => {
                self.row(id).map(|row| drag::Pickup::of(row, &self.sidebar))
            }
            _ => None,
        };
        self.menu = Some((panel, at));
    }
}
