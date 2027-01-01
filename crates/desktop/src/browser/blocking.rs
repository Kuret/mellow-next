//! Everything the owner sees of the blocker. The session keeps the choices,
//! the list manager keeps the lists, the page reports what was blocked. A
//! site switch uses only the session, so it works offline and without lists.
use super::*;
use mellow_desktop::page::blocking::{MAX_ROWS, capabilities, kind_name, limits};
use mellow_session::{FilterSettings, FilterSite, LabError, PageFilter, RuleError};
use std::cell::RefCell;

pub(super) mod lists;
pub(super) mod notice;
#[cfg(test)]
mod tests;

/// The session functions behind these screens, with the same signatures.
/// Tests put a double here.
pub(super) trait Settings: Send + Sync {
    fn filter_settings(&self, space: String) -> Result<FilterSettings, LabError>;
    fn filter_site(&self, space: String, url: String) -> Option<PageFilter>;
    fn set_filtering(&self, on: bool) -> Result<(), LabError>;
    fn set_space_filtering(&self, space: String, on: Option<bool>) -> Result<(), LabError>;
    fn set_site_filtering(
        &self,
        space: String,
        url: String,
        exact: bool,
        on: Option<bool>,
    ) -> Result<(), LabError>;
    fn set_filter_list(&self, id: String, on: bool) -> Result<(), LabError>;
    fn add_filter_list(&self, url: String, title: String, trusted: bool) -> Result<(), LabError>;
    fn remove_filter_list(&self, id: String) -> Result<(), LabError>;
    fn save_edited_rules(
        &self,
        space: String,
        opened: String,
        text: String,
    ) -> Result<Vec<RuleError>, LabError>;
    fn set_rules_trusted(&self, space: String, on: bool) -> Result<(), LabError>;
    fn answer_cookie_lists(&self, hide: bool) -> Result<(), LabError>;
}

impl Settings for Session {
    fn filter_settings(&self, space: String) -> Result<FilterSettings, LabError> {
        self.filter_settings(space)
    }
    fn filter_site(&self, space: String, url: String) -> Option<PageFilter> {
        self.filter_site(space, url)
    }
    fn set_filtering(&self, on: bool) -> Result<(), LabError> {
        self.set_filtering(on)
    }
    fn set_space_filtering(&self, space: String, on: Option<bool>) -> Result<(), LabError> {
        self.set_space_filtering(space, on)
    }
    fn set_site_filtering(
        &self,
        space: String,
        url: String,
        exact: bool,
        on: Option<bool>,
    ) -> Result<(), LabError> {
        self.set_site_filtering(space, url, exact, on)
    }
    fn set_filter_list(&self, id: String, on: bool) -> Result<(), LabError> {
        self.set_filter_list(id, on)
    }
    fn add_filter_list(&self, url: String, title: String, trusted: bool) -> Result<(), LabError> {
        self.add_filter_list(url, title, trusted)
    }
    fn remove_filter_list(&self, id: String) -> Result<(), LabError> {
        self.remove_filter_list(id)
    }
    fn save_edited_rules(
        &self,
        space: String,
        opened: String,
        text: String,
    ) -> Result<Vec<RuleError>, LabError> {
        self.save_edited_rules(space, opened, text)
    }
    fn set_rules_trusted(&self, space: String, on: bool) -> Result<(), LabError> {
        self.set_rules_trusted(space, on)
    }
    fn answer_cookie_lists(&self, hide: bool) -> Result<(), LabError> {
        self.answer_cookie_lists(hide)
    }
}

/// One Space at one revision. The sidebar asks for it on every frame.
struct Cached {
    owner: std::sync::Weak<Session>,
    space: String,
    revision: u64,
    settings: Option<Arc<FilterSettings>>,
    /// By address, for the tabs that were in front.
    pages: HashMap<String, Option<PageFilter>>,
}

#[derive(Default)]
pub(super) struct Blocker {
    cached: RefCell<Option<Cached>>,
    pub lists: lists::Lists,
    pub migration: Option<notice::Migration>,
    pub cookies: notice::Cookies,
    #[cfg(test)]
    pub double: Option<Arc<dyn Settings>>,
    #[cfg(test)]
    pub sent: Option<Arc<std::sync::Mutex<tests::Sent>>>,
}

impl Blocker {
    pub fn new(data: &std::path::Path) -> Self {
        Self {
            migration: notice::Migration::find(data),
            ..Self::default()
        }
    }

    /// A locked Space leaves nothing behind, including its own rules.
    pub fn forget(&self) {
        *self.cached.borrow_mut() = None;
    }
}

#[derive(Clone, Debug)]
pub(super) enum Action {
    /// The address of the page on screen. Switch its whole site. An entry for
    /// the host alone would win, so that one goes.
    Site(String, bool),
    /// Only the exact host of the page on screen.
    Host(String, bool),
    /// Undo one entry in the list of sites.
    Forget(String, bool),
    /// Filter a site again in this Space that is off in the ordinary ones.
    Here(String, bool),
    Everywhere(bool),
    Space(Option<bool>),
    List(String, bool),
    Remove(String),
    Update,
    Review(String),
    Add(Arc<lists::Offer>, bool),
    Cookies(bool),
    /// Stay on the page that a stopped address was opened from.
    Dismiss(String),
    OpenStopped(String, String),
    OpenUnfiltered(String),
}

impl Action {
    /// Lists and the global switch belong to the ordinary Spaces.
    fn shared(&self) -> bool {
        matches!(
            self,
            Self::Everywhere(_)
                | Self::List(..)
                | Self::Remove(_)
                | Self::Update
                | Self::Review(_)
                | Self::Add(..)
                | Self::Cookies(_)
        )
    }
}

fn local(host: &str) -> bool {
    host == "localhost" || host.starts_with('[') || host.parse::<std::net::Ipv4Addr>().is_ok()
}

/// What the shield says about the page on screen.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct Shield {
    pub url: String,
    pub page: PageFilter,
    /// Without an entry for this site or host.
    usual: bool,
    /// For the site as a whole.
    site: bool,
}

impl Shield {
    fn new(url: String, page: PageFilter, settings: &FilterSettings) -> Self {
        let usual = settings.space_enabled.unwrap_or(settings.enabled);
        Self {
            url,
            usual,
            site: page.site_on.unwrap_or(usual),
            page,
        }
    }

    /// The name that the current state belongs to.
    fn name(&self) -> &str {
        match &self.page.host {
            Some(host) if self.page.on != self.site => host,
            _ => &self.page.site,
        }
    }

    pub fn title(&self) -> String {
        let state = if self.page.on { "on" } else { "off" };
        format!("Blocking {state} for {}", self.name())
    }
}

impl Browser {
    pub(super) fn blocking_owned(&self) -> Arc<dyn Settings> {
        #[cfg(test)]
        if let Some(double) = &self.blocker.double {
            return double.clone();
        }
        self.core.clone()
    }

    fn blocking(&self) -> &dyn Settings {
        #[cfg(test)]
        if let Some(double) = &self.blocker.double {
            return &**double;
        }
        &*self.core
    }

    fn cached<R>(&self, read: impl FnOnce(&mut Cached) -> R) -> Option<R> {
        if self.sidebar.locked || self.core.is_locked() {
            self.blocker.forget();
            return None;
        }
        let owner = Arc::downgrade(&self.core);
        let revision = self.core.revision();
        let space = &self.sidebar.space_id;
        let mut slot = self.blocker.cached.borrow_mut();
        if !slot.as_ref().is_some_and(|old| {
            old.owner.ptr_eq(&owner) && old.revision == revision && old.space == *space
        }) {
            *slot = Some(Cached {
                owner,
                revision,
                space: space.clone(),
                settings: self
                    .blocking()
                    .filter_settings(space.clone())
                    .ok()
                    .map(Arc::new),
                pages: HashMap::new(),
            });
        }
        slot.as_mut().map(read)
    }

    pub(super) fn filters(&self) -> Option<Arc<FilterSettings>> {
        self.cached(|cached| cached.settings.clone()).flatten()
    }

    pub(super) fn shield(&self) -> Option<Shield> {
        let url = mellow_address::page(&self.url())?.url;
        let (settings, page) = self.cached(|cached| {
            let space = cached.space.clone();
            let page = cached
                .pages
                .entry(url.clone())
                .or_insert_with(|| self.blocking().filter_site(space, url.clone()))
                .clone();
            (cached.settings.clone(), page)
        })?;
        Some(Shield::new(url, page?, &*settings?))
    }

    /// Only Spaces that opened a page share the profile with this one.
    fn on_in_another_space(&self, url: &str) -> bool {
        !self.core.is_isolated()
            && self
                .filtered
                .iter()
                .filter(|space| **space != self.sidebar.space_id)
                .any(|space| {
                    self.blocking()
                        .filter_site(space.clone(), url.to_owned())
                        .is_some_and(|page| page.on)
                })
    }

    /// The button beside the address.
    pub(super) fn shield_button(&self) -> (&'static str, String) {
        if self.page().is_some_and(|page| page.blocking.unfiltered) {
            return ("shield-alert", "Opened without blocking".into());
        }
        if self.preview.is_some() {
            return ("shield-check", "Blocking on in Preview".into());
        }
        match self.shield() {
            Some(shield) if shield.page.on => ("shield-check", shield.title()),
            Some(shield) => ("shield-off", shield.title()),
            None => ("shield", "Page protections".into()),
        }
    }

    pub(super) fn shield_items(&self) -> Vec<Entry> {
        let mut v = vec![];
        let act = |action| Op::Filter(action);
        let page = self.page();
        if page.is_some_and(|page| page.blocking.unfiltered) {
            return v;
        }
        let counted = page
            .filter(|page| {
                !page.crashed() && page.failure.is_none() && capabilities(page.engine).counts
            })
            .map(|page| {
                let entry = Entry::new(
                    "list-filter",
                    format!(
                        "{} blocked on this page",
                        lists::count(page.blocking.blocked)
                    ),
                    Op::Menu(Panel::Blocked),
                );
                let rows = !page.blocking.rows().is_empty();
                if rows { entry.hint("›") } else { entry }
            });
        // Preview runs outside every Space, so a site setting can’t reach it.
        if self.preview.is_some() {
            v.extend(counted);
        } else if let Some(shield) = self.shield() {
            v.push(
                Entry::new(
                    "shield",
                    format!("Block on {}", shield.page.site),
                    act(Action::Site(shield.url.clone(), !shield.site)),
                )
                .switch(shield.site),
            );
            if let Some(host) = &shield.page.host {
                v.push(
                    Entry::new(
                        "globe",
                        format!("Only for {host}"),
                        act(Action::Host(shield.url.clone(), !shield.page.on)),
                    )
                    .switch(shield.page.on),
                );
            }
            v.extend(counted);
            v.push(if shield.page.on {
                Entry::new(
                    "circle-alert",
                    "Site not working?",
                    act(Action::Site(shield.url.clone(), false)),
                )
                .hint("Turn off and reload")
            } else {
                Entry::new(
                    "undo-2",
                    "Turn back on",
                    act(Action::Site(shield.url.clone(), true)),
                )
            });
        }
        if self.preview.is_none() {
            v.push(self.lists_entry());
        }
        v
    }

    pub(super) fn lists_entry(&self) -> Entry {
        let label = if self.core.is_isolated() {
            "Rules for this Space"
        } else {
            "Lists and rules"
        };
        Entry::new("library", label, Op::Menu(Panel::Filters)).hint("›")
    }

    /// What `> lists`, `> my rules` and `> blocking` find, beside Settings.
    pub(super) fn blocking_commands(&self) -> Vec<Entry> {
        let mut found = vec![];
        if self.page().is_some() {
            found.push(Entry::new(
                "shield",
                "Blocking on this page",
                Op::Menu(Panel::Protection),
            ));
        }
        found.push(Entry::new("pencil", "My rules", Op::Sheet(Sheet::Rules)));
        found.push(Entry::new(
            "globe",
            "Sites where blocking is off",
            Op::Menu(Panel::FilterSites),
        ));
        found
    }

    pub(super) fn shield_header(&self) -> (String, String) {
        let page = self.page();
        if page.is_some_and(|page| page.blocking.unfiltered) {
            return ("Opened without blocking".into(), UNFILTERED.into());
        }
        let limits = page.map(|page| limits(page.engine));
        if self.preview.is_some() {
            let mut detail = "Preview always blocks ads and trackers. Keep the page to change blocking for this site.".to_owned();
            if let Some(line) = limits {
                detail.push('\n');
                detail.push_str(&line);
            }
            return ("Blocking on in Preview".into(), detail);
        }
        let Some(shield) = self.shield() else {
            let detail = match page {
                Some(_) => {
                    "Couldn’t read the blocking settings. Pages use the last rules that worked."
                }
                None => "Mellow Next blocks ads and trackers by default.",
            };
            return ("Page protections".into(), detail.into());
        };
        let mut lines = vec![];
        if page.is_some_and(|page| {
            page.blocking
                .enabled
                .is_some_and(|enabled| enabled != shield.page.on)
        }) {
            lines.push("Reload the page to apply this.".to_owned());
        } else if !shield.usual && !shield.page.on {
            lines.push("Blocking is off in this Space.".to_owned());
        }
        if !shield.page.on && page.is_some_and(|page| page.engine == "Ladybird") {
            // Ladybird has one setting for every ordinary Space.
            lines.push(if self.on_in_another_space(&shield.url) {
                "Ladybird still blocks ads and trackers on this site because another Space has blocking on.".into()
            } else {
                "Ladybird still blocks requests from this site’s service workers.".into()
            });
        }
        if page.is_some_and(|page| page.blocking.fallback && page.failure.is_none()) {
            lines.push(
                "This page uses the last rules that worked, because the newest ones didn’t load."
                    .into(),
            );
        }
        lines.extend(limits);
        (shield.title(), lines.join("\n"))
    }

    pub(super) fn blocked_items(&self) -> Vec<Entry> {
        let mut v = vec![Entry::new(
            "arrow-left",
            "Page protections",
            Op::Menu(Panel::Protection),
        )];
        v.extend(
            self.page()
                .into_iter()
                .flat_map(|page| page.blocking.rows())
                .map(|row| {
                    Entry::new("globe", row.host.clone(), Op::Copy(row.host))
                        .note(kind_name(row.kind))
                        .hint(lists::count(row.count))
                        .spoken()
                }),
        );
        v
    }

    pub(super) fn blocked_header(&self) -> (String, String) {
        let Some(page) = self.page() else {
            return Default::default();
        };
        let detail = if page.blocking.rows().len() >= MAX_ROWS {
            "Showing 100 entries. These items stay in memory until you leave the page."
        } else {
            "These items stay in memory until you leave the page."
        };
        (
            format!(
                "{} blocked on this page",
                lists::count(page.blocking.blocked)
            ),
            detail.into(),
        )
    }

    pub(super) fn space_filter_hint(&self) -> &'static str {
        match self
            .filters()
            .map(|filters| (filters.space_enabled, filters.enabled))
        {
            Some((Some(true), _)) => "On",
            Some((Some(false), _)) => "Off",
            Some((None, true)) => "Follow (on)",
            Some((None, false)) => "Follow (off)",
            None => "",
        }
    }

    pub(super) fn space_filter_header(&self) -> (String, String) {
        let mut detail = "Follow uses the Block ads and trackers switch. A site that you turned on or off keeps its own setting.".to_owned();
        if !self.core.is_isolated() && self.tab_engines().supports("Ladybird") {
            detail.push_str(" In Ladybird, ordinary Spaces share blocking. If their settings differ, blocking stays on.");
        }
        ("Blocking in this Space".into(), detail)
    }

    pub(super) fn space_filter_items(&self) -> Vec<Entry> {
        let mut v = vec![];
        if let Some(filters) = self.filters() {
            for (value, label, hint) in [
                (None, "Follow", if filters.enabled { "On" } else { "Off" }),
                (Some(true), "On", ""),
                (Some(false), "Off", ""),
            ] {
                v.push(
                    Entry::new("circle", label, Op::Filter(Action::Space(value)))
                        .radio(filters.space_enabled == value)
                        .hint(hint),
                );
            }
        }
        v.push(
            Entry::new(
                "arrow-left",
                "Space settings",
                Op::Menu(Panel::Space(self.sidebar.space_id.clone())),
            )
            .gap(),
        );
        v
    }

    /// The name of the Space in front within the shared profile.
    pub(super) fn space_key(&self) -> Option<mellow_model::Id> {
        (!self.core.is_isolated())
            .then(|| self.sidebar.space_id.parse().ok())
            .flatten()
    }

    /// Hand the rules of the Space in front to its open helpers. Returns the
    /// generation that a page reports once it has them. Only the rules of the
    /// ordinary Spaces may reach files that engines share.
    pub(super) fn send_rules(&mut self) -> Option<u64> {
        self.blocker.forget();
        #[cfg(test)]
        if let Some(sent) = self.blocker.sent.clone() {
            let rules = self.filters()?.rules.clone();
            let mut sent = sent.lock().unwrap();
            if !self.core.is_isolated() {
                sent.ordinary.push(rules);
            }
            sent.generation += 1;
            return Some(sent.generation);
        }
        if !self.core.is_isolated() {
            let rules = self.filters()?.rules.clone();
            mellow_host::set_ordinary_rules(rules);
        }
        // An isolated Space inherits what changes in the ordinary ones.
        for space in self.parked.values_mut() {
            space.send_rules();
        }
        send(
            &self.core,
            &mut self.storage,
            &mut self.filtered,
            &self.sidebar.space_id,
        )
    }

    /// Open the page again once its helper has the rules that were sent.
    fn reload_filtered(&mut self, generation: Option<u64>) {
        let ready = match generation {
            Some(generation) => self
                .page_mut()
                .filter(|page| !page.crashed())
                .is_some_and(|page| page.blocking.expect_rules(generation)),
            None => false,
        };
        if ready {
            let id = self.active.clone();
            self.rules_ready(&id, true);
        }
    }

    pub(super) fn rules_ready(&mut self, id: &str, confirmed: bool) {
        let Some(page) = self.pages.get_mut(id) else {
            return;
        };
        if !confirmed {
            self.tell("The change is saved. Reload the page to apply it.");
        } else if page.guard_edits() {
            self.tell("This page has unsaved edits. Reload it to apply the change.");
        } else {
            page.action(Web::Reload { fresh: false });
        }
    }

    /// Show the same menu again, with the highlight where it was.
    fn stay(&mut self, panel: Panel, at: Pos, row: Option<usize>) {
        let scroll = self.choice_scroll.clone();
        self.popup(panel, at);
        self.choice_scroll = scroll;
        if let (Some(row), Some((panel, _))) = (row, &self.menu) {
            let entries = self.items(panel);
            self.pointer
                .pick(&entries, row.min(entries.len().saturating_sub(1)));
        }
    }

    fn site_change(&mut self, url: &str, exact: bool, on: bool) -> Result<(), LabError> {
        let Some(shield) = self.shield().filter(|shield| shield.url == url) else {
            return Err(LabError::Changed);
        };
        let isolated = self.core.is_isolated();
        let set = |exact, value| {
            let space = self.sidebar.space_id.clone();
            self.blocking()
                .set_site_filtering(space, url.to_owned(), exact, value)
        };
        let strict = exact || local(&shield.page.site);
        let parent = if exact { shield.site } else { shield.usual };
        // An entry that says the same as the setting above it is no use,
        // except in a Space that inherits another entry for the same site.
        let value = (isolated || on != parent).then_some(on);
        let saved = if exact {
            shield.page.host_on
        } else {
            shield.page.site_on
        };
        if saved != value {
            set(strict, value)?;
        }
        if !exact && !strict && shield.page.host_on.is_some() {
            set(true, isolated.then_some(on))?;
        }
        self.blocker.forget();
        Ok(())
    }

    /// The row is the place of the choice in the menu it came from.
    pub(super) fn filter(
        &mut self,
        action: Action,
        row: Option<usize>,
        at: Pos,
        w: &mut Window,
        cx: &mut Cx,
    ) {
        if self.sidebar.locked
            || self.core.is_isolated() && action.shared()
            || self.core.is_protected() && !self.core.protected_input()
        {
            return;
        }
        let space = self.sidebar.space_id.clone();
        // The menu stays open, so a switch shows that it moved.
        let (result, next, reload) = match action {
            Action::Site(url, on) => (
                self.site_change(&url, false, on),
                Some(Panel::Protection),
                true,
            ),
            Action::Host(url, on) => (
                self.site_change(&url, true, on),
                Some(Panel::Protection),
                true,
            ),
            Action::Forget(host, exact) => (
                self.blocking()
                    .set_site_filtering(space, format!("https://{host}/"), exact, None),
                Some(Panel::FilterSites),
                false,
            ),
            Action::Here(host, exact) => (
                self.blocking().set_site_filtering(
                    space,
                    format!("https://{host}/"),
                    exact,
                    Some(true),
                ),
                Some(Panel::FilterSites),
                false,
            ),
            Action::Everywhere(on) => (
                self.blocking().set_filtering(on),
                Some(Panel::Filters),
                false,
            ),
            Action::Space(on) => (
                self.blocking().set_space_filtering(space, on),
                Some(Panel::SpaceFilter),
                false,
            ),
            Action::List(id, on) => {
                let panel = self.list_panel(&id);
                (self.blocking().set_filter_list(id, on), panel, false)
            }
            Action::Remove(id) => (
                self.blocking().remove_filter_list(id),
                Some(Panel::Filters),
                false,
            ),
            Action::Update => {
                self.blocker.lists.update();
                (Ok(()), Some(Panel::Filters), false)
            }
            Action::Review(url) => return self.check_list(url, at, cx),
            Action::Add(offer, trusted) => (
                self.blocking()
                    .add_filter_list(offer.url.clone(), offer.title.clone(), trusted),
                Some(Panel::FilterGroup(lists::CUSTOM.into())),
                false,
            ),
            Action::Cookies(hide) => {
                let result = self.blocking().answer_cookie_lists(hide);
                if result.is_ok() && hide {
                    self.tell("Cookie notices will be hidden on pages you open from now on.");
                }
                (result, None, false)
            }
            Action::Dismiss(id) => {
                if let Some(page) = self.pages.get_mut(&id) {
                    page.leave_stopped();
                }
                return;
            }
            Action::OpenStopped(id, url) => {
                if let Some(page) = self.pages.get_mut(&id)
                    && page.blocking.stopped.as_ref() == Some(&url)
                {
                    page.action(Web::OpenStopped(url));
                }
                return;
            }
            Action::OpenUnfiltered(id) => return self.open_unfiltered(&id, cx),
        };
        let generation = result.is_ok().then(|| self.send_rules()).flatten();
        self.blocker.forget();
        match result {
            Ok(()) if reload => self.reload_filtered(generation),
            Ok(()) => {}
            Err(error) => self.tell(error.to_string()),
        }
        if let Some(panel) = next {
            self.stay(panel, at, row);
        }
        self.focus.focus(w, cx);
    }

    fn open_unfiltered(&mut self, id: &str, cx: &mut Cx) {
        let Some(row) = self.row(id).cloned() else {
            return;
        };
        if !self
            .pages
            .get(id)
            .is_some_and(|page| page.blocking.unusable)
        {
            return;
        }
        let Some((_, bounds)) = self.rectangles().into_iter().find(|(tab, _)| tab == id) else {
            return;
        };
        self.retire(id, cx);
        let page = Page::open_unfiltered(&row, bounds, self.scale);
        self.pages.insert(id.to_owned(), page);
    }
}

/// Whether the text above these rows matters as much as the rows.
pub(super) fn explains(panel: &Panel) -> bool {
    matches!(
        panel,
        Panel::Protection
            | Panel::Blocked
            | Panel::Filters
            | Panel::FilterGroup(_)
            | Panel::FilterList(_)
            | Panel::FilterSites
            | Panel::SpaceFilter
            | Panel::CheckList(_)
            | Panel::NewList(..)
            | Panel::CookieLists
            | Panel::ConfirmStopped(..)
            | Panel::ConfirmUnfiltered(_)
    )
}

/// Give a profile the rules of its Spaces. An isolated Space has one profile.
/// The ordinary ones share theirs, and each page there keeps the rules of its
/// own Space, also behind another one. Returns the generation for `front`.
pub(super) fn send(
    core: &Session,
    storage: &mut mellow_desktop::page::Storage,
    spaces: &mut Vec<String>,
    front: &str,
) -> Option<u64> {
    // Every overlay already has the switch of its Space.
    if core.is_isolated() {
        let overlay = core.filter_overlay(front).ok()?;
        return storage.set_rules(overlay, None).ok();
    }
    if !spaces.iter().any(|space| space == front) {
        spaces.push(front.to_owned());
    }
    let mut current = None;
    spaces.retain(|space| {
        let Ok(id) = space.parse() else {
            return false;
        };
        match core.filter_overlay(space) {
            Ok(overlay) => {
                let sent = storage.set_rules_for(id, overlay, None).ok();
                if space == front {
                    current = sent;
                }
                true
            }
            Err(LabError::Space) => {
                storage.drop_space(id);
                false
            }
            // A locked session keeps the rules that its pages have.
            Err(_) => true,
        }
    });
    current
}

pub(super) const UNFILTERED: &str = "This page runs in a temporary session without ad, tracker or malware blocking. You aren’t signed in and nothing is kept. Links, downloads, uploads and permission requests don’t work here. Reload the page to go back to normal.";

pub(super) fn site_entry(site: &FilterSite, isolated: bool) -> Entry {
    let scope = if site.exact {
        "Only this host"
    } else {
        "And its subdomains"
    };
    // In an ordinary Space every entry is its own.
    if site.own || !isolated {
        Entry::new(
            "globe",
            site.host.clone(),
            Op::Filter(Action::Forget(site.host.clone(), site.exact)),
        )
        .note(scope)
        .hint("Remove")
    } else {
        Entry::new(
            "globe",
            site.host.clone(),
            Op::Filter(Action::Here(site.host.clone(), site.exact)),
        )
        .note(format!("{scope} · Off in ordinary Spaces"))
        .hint("Turn on here")
    }
    .spoken()
}
