//! Open isolated Spaces share the window. Each encrypted stream keeps its
//! own live pages and local UI state. Never resolve a tab ID across streams.
use super::*;

pub(super) type Parked = HashMap<Option<String>, Partition>;

pub(super) enum Entry {
    Select,
    ReviewLink,
}

pub(super) struct Partition {
    core: Arc<Session>,
    prefs: Preferences,
    active: String,
    history: HashMap<String, String>,
    closed: HashSet<String>,
    muted: HashSet<String>,
    tab_list: sidebar::TabList,
    recents: mellow_desktop::switcher::Recents,
    pub(super) pages: HashMap<String, Page>,
    pub(super) storage: mellow_desktop::page::Storage,
    filtered: Vec<String>,
    pub(super) site_days: u16,
    pub(super) files: downloads::Files,
    icons: HashMap<String, (String, Arc<RenderImage>)>,
}

pub(super) fn clear_storage(storage: &mut mellow_desktop::page::Storage, cx: &mut App) {
    // Drop the handle now, let the supervisor reap child processes and
    // remove temporary directories off the UI thread.
    if storage.in_use() {
        let retired = storage.retire();
        cx.background_executor()
            .spawn(async move { drop(retired) })
            .detach();
    }
}

impl Partition {
    fn new(core: Arc<Session>) -> Self {
        let prefs = core.preferences();
        Self {
            core,
            active: prefs.selected_tab.clone(),
            prefs,
            history: Default::default(),
            closed: Default::default(),
            muted: Default::default(),
            tab_list: Default::default(),
            recents: Default::default(),
            pages: Default::default(),
            storage: Default::default(),
            filtered: vec![],
            site_days: 0,
            files: Default::default(),
            icons: Default::default(),
        }
    }

    pub(super) fn retire(&mut self, cx: &mut App) {
        for (_, mut page) in self.pages.drain() {
            page.retire(cx);
        }
        clear_storage(&mut self.storage, cx);
        for (_, (_, icon)) in self.icons.drain() {
            cx.drop_image(icon, None);
        }
    }

    fn available(&self) -> bool {
        !self.core.is_protected() || self.core.protected_active()
    }

    pub(super) fn send_rules(&mut self) {
        if self.storage.in_use() && self.available() {
            blocking::send(
                &self.core,
                &mut self.storage,
                &mut self.filtered,
                &self.prefs.space_id,
            );
        }
    }

    pub(super) fn has_drafts(&self) -> bool {
        self.files.pending()
            || self
                .pages
                .values()
                .any(|p| !p.can_evict() || p.document.detached())
    }

    // Drain in-flight callbacks against the *original* session. A hidden
    // renderer can finish a navigation but cannot open a tab or show a menu.
    pub(super) fn poll(&mut self, cx: &mut App) -> bool {
        let _ = self.files.poll();
        let mut changed = false;
        for (id, page) in &mut self.pages {
            let mut queue = Vec::new();
            let previous = page.capture().cloned();
            page.poll(&self.core, false, &mut queue, cx);
            changed |= previous.as_ref() != page.capture();
            for signal in queue {
                if let Signal::Saving(job) = signal {
                    self.files.saving(job);
                } else if let Signal::Icon(revision, image) = signal
                    && let Some((_, old)) = self.icons.insert(id.clone(), (revision, image))
                {
                    cx.drop_image(old, None);
                }
            }
        }
        changed
    }
}

impl Browser {
    pub(super) fn ordinary_core(&self) -> Option<&Arc<Session>> {
        if self.core.is_isolated() {
            self.parked.get(&None).map(|p| &p.core)
        } else {
            Some(&self.core)
        }
    }

    // An active child already owns the session lease. Reuse it even when its
    // UI is parked. Opening a second lease would fail or discard live drafts.
    pub(super) fn kept_session(&self, id: &Option<String>) -> Option<&Arc<Session>> {
        if self.core.partition_id() == *id {
            Some(&self.core)
        } else {
            self.parked.get(id).map(|p| &p.core)
        }
    }

    // Only switch after the chosen session has durably saved the URL.
    pub(super) fn enter_kept_partition(&mut self, core: &Arc<Session>, cx: &mut Cx) {
        if Arc::ptr_eq(core, &self.core) {
            return;
        }
        let other = self
            .parked
            .remove(&core.partition_id())
            .unwrap_or_else(|| Partition::new(core.clone()));
        debug_assert!(Arc::ptr_eq(core, &other.core));
        self.change_partition(other, cx);
    }

    pub(super) fn enter_open_partition(&mut self, id: &str, entry: Entry, cx: &mut Cx) -> bool {
        let Some(mut space) = self.parked.remove(&Some(id.to_owned())) else {
            return false;
        };
        let available = match entry {
            Entry::Select if space.core.is_protected() => space.core.protected_input(),
            _ => space.available(),
        };
        if !available {
            space.retire(cx);
            cx.notify();
            return false;
        }
        self.change_partition(space, cx);
        true
    }

    /// Drop only this partition. Never let a Space lock clear a different
    /// profile's unsaved pages, privacy settings or download state.
    pub(super) fn close_partition(&mut self, cx: &mut Cx) {
        let Some(id) = self.core.partition_id() else {
            return;
        };
        self.closing = None;
        self.preview = None;
        self.importing = false;
        self.dismiss_transfer();
        self.release_gate(cx);
        self.return_to_main(cx);
        if let Some(mut space) = self.parked.remove(&Some(id)) {
            let _ = space.core.lock();
            space.retire(cx);
        }
        cx.notify();
    }

    pub(super) fn expire_partitions(&mut self, force: bool, cx: &mut Cx) {
        if self.core.is_protected() && (force || !self.core.protected_active()) {
            self.close_partition(cx);
        }
        let mut removed = false;
        self.parked.retain(|_, space| {
            if space.core.is_protected() && (force || !space.available()) {
                let _ = space.core.lock();
                space.retire(cx);
                removed = true;
                return false;
            }
            true
        });
        if removed {
            cx.notify();
        }
    }

    pub(super) fn return_to_main(&mut self, cx: &mut Cx) {
        if let Some(main) = self.parked.remove(&None) {
            self.change_partition(main, cx);
        }
    }

    pub(super) fn leave_partitions(&mut self, cx: &mut App) {
        for (_, mut space) in self.parked.drain() {
            let _ = space.core.lock_protected_spaces();
            space.retire(cx);
        }
    }

    fn change_partition(&mut self, mut other: Partition, cx: &mut Cx) {
        use std::mem::swap;
        self.forget_passwords();
        self.forget_lock_review();
        self.blocker.forget();
        self.presentation.forget_panes();
        self.cancel_drag |= cx.has_active_drag();
        self.end_comparison(cx);
        self.dismiss();
        self.dismiss_transfer();
        self.peek = false;
        self.mouse_page = None;
        self.resize = None;
        self.edge = None;
        self.outlet = None;
        self.message = None;
        self.icon_generation += 1;
        self.prefs.space_id = self.sidebar.space_id.clone();
        for page in self.pages.values_mut() {
            page.cancel_switch(cx);
            page.hide();
        }
        self.selection.clear();
        swap(&mut self.core, &mut other.core);
        swap(&mut self.prefs, &mut other.prefs);
        swap(&mut self.pages, &mut other.pages);
        swap(&mut self.storage, &mut other.storage);
        swap(&mut self.filtered, &mut other.filtered);
        swap(&mut self.site_days, &mut other.site_days);
        swap(&mut self.files, &mut other.files);
        swap(&mut self.icons, &mut other.icons);
        swap(&mut self.history, &mut other.history);
        swap(&mut self.closed, &mut other.closed);
        swap(&mut self.muted, &mut other.muted);
        swap(&mut self.tab_list, &mut other.tab_list);
        swap(&mut self.recents, &mut other.recents);
        swap(&mut self.active, &mut other.active);
        if other.available() {
            other.poll(cx);
        }
        self.parked.insert(other.core.partition_id(), other);
        // Reconcile before showing a frame. A peer could have closed or
        // moved a tab while we were away. Never implicitly visit a new URL.
        self.sidebar.cursor.clear();
        self.sidebar.space_id = self.prefs.space_id.clone();
        self.update_side(cx);
        self.tab_list.reveal(&self.active);
        self.restore_local(cx);
        self.retire_idle(cx);
        cx.notify();
    }

    pub(super) fn open_isolated(&mut self, id: Option<String>, name: String, cx: &mut Cx) {
        if self.core.is_isolated() || self.importing || self.preview.is_some() {
            return;
        }
        self.dismiss();
        if let Some(known) = self.parked.remove(&id) {
            self.change_partition(known, cx);
            return;
        }
        let core = self.core.clone();
        let root = core.clone();
        self.importing = true;
        cx.spawn(async move |entity, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    match id {
                        Some(id) => core.open_isolated(id),
                        None => core.create_isolated(name),
                    }
                })
                .await;
            let _ = entity.update(cx, |this, cx| {
                this.importing = false;
                if !Arc::ptr_eq(&this.core, &root) || this.sidebar.locked {
                    return;
                }
                match result {
                    Ok(child) => this.change_partition(Partition::new(child), cx),
                    Err(error) => this.tell(error.to_string()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn page_count(&self) -> usize {
        self.pages.len() + self.parked.values().map(|p| p.pages.len()).sum::<usize>()
    }

    pub(super) fn evict_parked(&mut self, cx: &mut App) -> bool {
        let Some((space, tab)) = self
            .parked
            .iter()
            .flat_map(|(id, p)| p.pages.iter().map(move |(key, page)| (id, key, page)))
            .filter(|(_, _, page)| page.can_evict())
            .min_by_key(|(_, _, page)| page.touched)
            .map(|(id, key, _)| (id.clone(), key.clone()))
        else {
            return false;
        };
        if let Some(partition) = self.parked.get_mut(&space)
            && let Some(mut page) = partition.pages.remove(&tab)
        {
            if page.document.detached()
                && let Some((_, icon)) = partition.icons.remove(&tab)
            {
                cx.drop_image(icon, None);
            }
            page.retire(cx);
            return true;
        }
        false
    }
}
