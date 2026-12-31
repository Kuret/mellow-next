//! One live top-level document. Its renderer can describe only the tab revision
//! it was opened for. Detaching preserves unsaved input without restoring a
//! deleted ID or sending any more changes to peers.
use crate::{LabError, Session, Visit};
use mellow_model::{HOME, Id, Parent};
use std::sync::Mutex;

#[derive(Debug, PartialEq, Eq, uniffi::Enum)]
pub enum Change {
    Unchanged,
    Retire,
    Preserve,
}
struct Origin {
    scope: Id,
    space: Id,
}

pub struct Document {
    visit: Option<Visit>,
    origin: Option<Origin>,
    has_commit: bool,
    replaced: Option<String>,
    follow_replacement: bool,
    following: bool,
    pub url: String,
    pub title: String,
    pub dirty: bool,
    pub private_result: bool,
    /// The displayed GET address never reached storage, so no tab has it.
    unsaved: bool,
    record: Option<crate::history::PendingVisit>,
    recorded: Option<Id>,
    may_cache_icon: bool,
}

impl Document {
    pub fn new(visit: Visit, title: String) -> Self {
        Self {
            url: visit.url.clone(),
            title,
            visit: Some(visit),
            dirty: false,
            origin: None,
            has_commit: false,
            replaced: None,
            follow_replacement: false,
            following: false,
            private_result: false,
            unsaved: false,
            record: None,
            recorded: None,
            may_cache_icon: false,
        }
    }
    /// An outside link never acquires an ID or a write path. Until the engine
    /// confirms a GET, even its initial address is ineligible for Keep.
    pub fn preview(dest: mellow_address::Destination) -> Self {
        Self {
            url: dest.url,
            title: dest.host,
            visit: None,
            dirty: false,
            origin: None,
            has_commit: false,
            replaced: None,
            follow_replacement: false,
            following: false,
            private_result: true,
            unsaved: false,
            record: None,
            recorded: None,
            may_cache_icon: false,
        }
    }

    pub fn navigation_id(&self) -> Option<&str> {
        self.visit
            .as_ref()
            .map(|visit| visit.navigation_id.as_str())
    }
    /// A cleanly ordered peer navigation. Only an already displayed pane
    /// should start its new renderer. Opening a tab remotely is still lazy.
    pub fn should_follow(&self) -> bool {
        self.follow_replacement
    }
    /// A page loaded in response to a peer edit can redirect differently on
    /// each device. It stays a reader until a local action starts browsing.
    pub fn follow_peer(&mut self) {
        if !self.has_commit && self.visit.is_some() {
            self.following = true;
        }
    }
    pub fn local_action(&mut self) {
        self.following = false;
    }
    pub fn was_replaced(&self) -> bool {
        self.replaced.is_some()
    }
    pub fn replaced_tab(&self) -> Option<&str> {
        self.replaced.as_deref()
    }
    pub fn detached(&self) -> bool {
        self.visit.is_none()
    }
    /// A shared Essential has no single owner. Remember the Space where the
    /// person last selected it. Ordinary tabs follow moves while attached.
    pub fn viewed_in(&mut self, core: &Session, space: &str) {
        if self.visit.is_none()
            || self
                .origin
                .as_ref()
                .is_some_and(|o| o.scope != core.files.binding.stream.scope)
        {
            return;
        }
        let Ok(space) = space.parse() else { return };
        self.origin = Some(Origin {
            scope: core.files.binding.stream.scope,
            space,
        });
    }

    /// The home Space is the fallback within the same encrypted stream if a
    /// peer removed an emptied Space. A Preview never has an origin.
    pub fn recovery_space(&self, core: &Session) -> Option<String> {
        let origin = self.origin.as_ref()?;
        if !self.detached() || origin.scope != core.files.binding.stream.scope {
            return None;
        }
        let snapshot = core.visible_snapshot();
        let model = snapshot.model.as_ref()?;
        Some(
            if model.spaces.contains_key(&origin.space) {
                origin.space
            } else {
                HOME
            }
            .to_string(),
        )
    }

    /// A fresh ID gets only the confirmed GET address. The original renderer
    /// and all late callbacks remain detached, including after a successful copy.
    pub fn reopen_address(
        &self,
        core: &Session,
        space: String,
        expected: String,
    ) -> Result<Visit, LabError> {
        if !self.has_commit
            || self.private_result
            || self.url != expected
            || self.recovery_space(core).as_ref() != Some(&space)
        {
            return Err(LabError::Changed);
        }
        core.open_url(space, expected)
    }

    pub fn reconcile(&mut self, core: &Session) -> Change {
        let Some(visit) = &mut self.visit else {
            return Change::Unchanged;
        };
        let snapshot = core.visible_snapshot();
        let Some(model) = snapshot.model.as_ref() else {
            return Change::Retire;
        };
        if self
            .origin
            .as_ref()
            .is_some_and(|o| o.scope != core.files.binding.stream.scope)
        {
            return Change::Retire;
        }
        if let Ok(id) = visit.id.parse()
            && let Some(tab) = model.tab(id)
        {
            let revision = tab.url.revision.to_string();
            let current = revision == visit.navigation_id;
            let same_get = self.has_commit
                && !self.private_result
                && self.url == visit.url
                && self.url == tab.url.value;
            if current || (same_get && !snapshot.replaying) {
                if !current {
                    // Simultaneous undo can yield the same tab and address
                    // with a different winning operation. Keep scroll, Back
                    // and drafts, but never republish from the old load.
                    visit.navigation_id = revision;
                    self.following = true;
                    self.record = None;
                    self.recorded = None;
                    self.may_cache_icon = false;
                }
                if model.nodes[&id].parent.value != Parent::Essentials
                    && let Some(space) = model.space_of(id)
                {
                    self.origin = Some(Origin {
                        scope: core.files.binding.stream.scope,
                        space,
                    });
                }
                return Change::Unchanged;
            }
            // A checkpoint and every batch before the first watermark can
            // still be superseded. Never give these URLs to an active engine.
            // A lock or close still retires the current document immediately.
            if snapshot.replaying {
                return Change::Unchanged;
            }
            self.follow_replacement = !core.paired
                || visit
                    .navigation_id
                    .parse()
                    .is_ok_and(|id| core.client.settled(id));
            // An unaccepted local revision is a real conflict. Preserve a
            // visible back stack instead of automatically loading the winner.
            if !self.follow_replacement
                && self.has_commit
                && !self.dirty
                && !self.private_result
                && !self.unsaved
                && tab.url.value != self.url
            {
                self.replaced = Some(visit.id.clone());
            }
        }
        self.detach();
        if self.dirty || self.private_result || self.unsaved {
            Change::Preserve
        } else {
            Change::Retire
        }
    }
    pub fn detach(&mut self) {
        self.visit = None;
        self.record = None;
        self.recorded = None;
        self.may_cache_icon = false;
    }
    /// A shareable address failed to save. Keep its only live copy until
    /// another commit succeeds or the user explicitly closes the page.
    pub fn address_unsaved(&self) -> bool {
        self.unsaved
    }

    /// An attachment before the first document has no previous page to show.
    pub fn has_committed(&self) -> bool {
        self.has_commit
    }

    /// The browser reports the final main-frame address, including redirects.
    /// No session history, POST destination or private title crosses this boundary.
    pub fn committed(&mut self, core: &Session, url: String, share: bool) {
        let Some(dest) = mellow_address::page(&url) else {
            return;
        };
        if self.url != dest.url {
            // A second navigation can replace a visible document while one
            // of its resources is still loading. Account for the previous
            // committed address before advancing the tab's revision.
            if !core.is_isolated() {
                self.loaded(core, true);
            }
            // Mobile engines can deliver method proof after the initial address.
            // A second report of that same address must not erase intervening input.
            self.dirty = false;
        }
        if self.url != dest.url || self.unsaved {
            // A retry can report the same title that failed to reach the row.
            self.title = dest.host;
            self.url = dest.url;
        }
        self.publish(core, share);
    }

    /// pushState, replaceState, fragments and same-document traversals keep the
    /// live DOM. Never upgrade an unknown or submitted document to a GET here.
    pub fn history_changed(&mut self, core: &Session, url: String, share: bool) {
        let Some(dest) = mellow_address::page(&url) else {
            return;
        };
        let allowed = self.has_commit
            && !self.private_result
            && share
            && crate::same_web_origin(self.url.clone(), dest.url.clone());
        if self.url == dest.url && self.has_commit && allowed != self.private_result {
            return;
        }
        // A same-document change can arrive before the first finish event.
        // The script is running in the committed document. Count that page
        // before arming the new address, provided the old tab is still current.
        if allowed && self.record.is_some() {
            self.loaded(core, true);
        }
        self.url = dest.url;
        // A History API call need not trigger another title notification.
        if self.publish(core, allowed)
            && let Some(v) = &self.visit
        {
            let _ = core.describe(v.id.clone(), v.navigation_id.clone(), self.title.clone());
        }
    }

    fn publish(&mut self, core: &Session, share: bool) -> bool {
        self.has_commit = true;
        self.private_result = !share;
        self.record = None;
        self.recorded = None;
        self.may_cache_icon = false;
        if !share || self.following {
            self.unsaved = false;
            return false;
        }
        let Some(v) = &self.visit else { return false };
        match core.navigate(v.id.clone(), v.navigation_id.clone(), self.url.clone()) {
            Ok(next) => {
                self.visit = Some(next);
                self.unsaved = false;
                self.record = core.begin_page().ok().flatten();
                self.may_cache_icon = true;
                return true;
            }
            Err(LabError::Save) => self.unsaved = true,
            Err(_) => {}
        }
        false
    }

    /// Cache at most one icon per committed navigation. A changing favicon
    /// should never turn into a stream of encrypted disk writes.
    pub fn remember_icon(
        &mut self,
        core: &Session,
        url: &str,
        width: u32,
        height: u32,
        bgra: Vec<u8>,
    ) -> bool {
        if self.may_cache_icon
            && self.url == url
            && let Some(v) = &self.visit
            && v.url == url
            && core.store_icon(v, width, height, bgra)
        {
            self.may_cache_icon = false;
            return true;
        }
        false
    }

    pub fn title_changed(&mut self, core: &Session, url: &str, title: String) {
        if url != self.url || self.title == title {
            return;
        }
        self.title = title;
        if let Some(v) = &self.visit
            && !self.private_result
            && !self.following
            && v.url == url
        {
            let _ = core.describe(v.id.clone(), v.navigation_id.clone(), self.title.clone());
            // Hash routes can finish before their title changes. Associate
            // one late title with this visit, never with a newer navigation.
            if let Some(id) = self.recorded.take() {
                core.retitle_page(id, &self.title);
            }
        }
    }
    pub fn loaded(&mut self, core: &Session, success: bool) {
        if let Some(start) = self.record.take()
            && success
            && let Some(v) = &self.visit
            && v.url == self.url
            && core.current_visit(v.id.clone()).as_ref() == Some(v)
        {
            self.recorded = core
                .finish_page(start, &self.url, &self.title)
                .ok()
                .flatten();
        }
    }
}

/// One of these accompanies each mobile renderer, even while parked. An old
/// callback always carries its original generation. Native shells send changes
/// on their serialized writer queue, away from the UI thread.
#[derive(uniffi::Object)]
pub struct LiveDocument(Mutex<Document>);

#[uniffi::export]
impl LiveDocument {
    #[uniffi::constructor]
    pub fn new(visit: Visit, title: String) -> Self {
        Self(Mutex::new(Document::new(visit, title)))
    }
    pub fn viewed_in(&self, session: &Session, space: String) {
        self.0.lock().unwrap().viewed_in(session, &space);
    }
    pub fn recovery_space(&self, session: &Session) -> Option<String> {
        self.0.lock().unwrap().recovery_space(session)
    }
    pub fn detach(&self) {
        self.0.lock().unwrap().detach();
    }
    pub fn address_unsaved(&self) -> bool {
        self.0.lock().unwrap().address_unsaved()
    }
    pub fn should_follow(&self) -> bool {
        self.0.lock().unwrap().should_follow()
    }
    pub fn follow_peer(&self) {
        self.0.lock().unwrap().follow_peer();
    }
    pub fn local_action(&self) {
        self.0.lock().unwrap().local_action();
    }
    pub fn was_replaced(&self) -> bool {
        self.0.lock().unwrap().was_replaced()
    }
    pub fn reopen_address(
        &self,
        session: &Session,
        space: String,
        expected: String,
    ) -> Result<Visit, LabError> {
        self.0
            .lock()
            .unwrap()
            .reopen_address(session, space, expected)
    }
    /// A parked renderer can still navigate. Accept only local updates once
    /// it is detached, so even a same-URL POST invalidates a previous GET.
    pub fn recovered_commit(&self, url: String, share: bool) {
        let mut d = self.0.lock().unwrap();
        if d.detached() {
            d.has_commit = mellow_address::page(&url).is_some();
            d.url = url;
            d.private_result = !share;
        }
    }
    pub fn user_input(&self) {
        let mut d = self.0.lock().unwrap();
        d.local_action();
        d.dirty = true;
    }
    pub fn change(&self, session: &Session) -> Change {
        self.0.lock().unwrap().reconcile(session)
    }
    pub fn commit(&self, session: &Session, url: String, share: bool) {
        self.0.lock().unwrap().committed(session, url, share);
    }
    pub fn history_changed(&self, session: &Session, url: String, share: bool) {
        self.0.lock().unwrap().history_changed(session, url, share);
    }
    pub fn title(&self, session: &Session, url: String, title: String) {
        self.0.lock().unwrap().title_changed(session, &url, title);
    }
    pub fn remember_icon(
        &self,
        session: &Session,
        url: String,
        width: u32,
        height: u32,
        bgra: Vec<u8>,
    ) -> bool {
        self.0
            .lock()
            .unwrap()
            .remember_icon(session, &url, width, height, bgra)
    }
    pub fn finish(&self, session: &Session, success: bool) {
        self.0.lock().unwrap().loaded(session, success);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn preview_writes_nothing_even_after_redirects_titles_icons_and_input() {
        let dir = tempfile::tempdir().unwrap();
        let core = Session::desktop(dir.path(), None).unwrap();
        let before = core.sidebar();
        let mut doc = Document::preview(mellow_address::page("https://outside.test/").unwrap());
        assert!(doc.private_result && doc.detached());
        assert!(doc.navigation_id().is_none());
        let target = "https://final.test/article";
        doc.committed(&core, target.into(), true);
        doc.title_changed(&core, target, "A story".into());
        assert!(!doc.remember_icon(&core, target, 3, 3, vec![192; 36]));
        doc.loaded(&core, true);
        assert!(!doc.private_result);
        doc.dirty = true;
        doc.committed(&core, "https://final.test/posted".into(), false);
        doc.loaded(&core, true);
        assert!(doc.private_result);
        assert_eq!(doc.reconcile(&core), Change::Unchanged);
        assert!(core.find_tabs(String::new(), String::new(), 30).is_empty());
        assert!(core.saved_icons().is_empty() && core.recent().is_empty());
        let after = core.sidebar();
        assert_eq!(
            (before.sequence, before.pending),
            (after.sequence, after.pending)
        );
        assert!(after.rows.is_empty() && after.essentials.is_empty());
    }

    fn tab(core: &Session) -> Document {
        let v = core
            .open_url(String::new(), "https://first.example/".into())
            .unwrap();
        Document::new(v, "First".into())
    }
    #[test]
    fn history_uses_page_titles_and_counts_repeated_finishes_only_once() {
        let dir = tempfile::tempdir().unwrap();
        let core = Session::desktop(dir.path(), None).unwrap();
        let mut a = tab(&core);
        let id = a.visit.as_ref().unwrap().id.clone();
        core.perform(crate::Action::Rename, id, "My bookmark".into())
            .unwrap();
        let start = a.url.clone();
        a.committed(&core, start.clone(), true);
        a.title_changed(&core, &start, "Woodland walks".into());
        let next = format!("{start}#ridge");
        a.history_changed(&core, next.clone(), true);
        a.loaded(&core, true);
        a.loaded(&core, true);
        a.title_changed(&core, &next, "Ridge route".into());
        a.committed(&core, next.clone(), true);
        a.loaded(&core, true);
        a.history_changed(&core, next.clone(), true);
        a.loaded(&core, true);
        let entries = core.history_page(String::new(), String::new(), 100).entries;
        assert_eq!(entries.len(), 3);
        assert!(entries.iter().all(|e| e.visited_ms > 0));
        assert_eq!(entries[0].url, next);
        assert_eq!(entries[1].url, next);
        assert_eq!(entries[2].url, start);
        assert_eq!(entries[1].title, "Ridge route");
        assert_eq!(entries[2].title, "Woodland walks");
        assert_eq!(core.sidebar().rows[0].title, "My bookmark");
        assert_eq!(core.history_suggestions("Ridge FIRST".into(), 10).len(), 1);
        core.clear_history().unwrap();
        a.title_changed(&core, &next, "Late title".into());
        assert!(core.recent().is_empty());
        a.committed(&core, next, false);
        a.loaded(&core, true);
        a.committed(&core, start, true);
        a.loaded(&core, false);
        assert!(core.recent().is_empty());
    }
    #[test]
    fn history_uses_commit_order_and_drops_visits_cleared_during_a_load() {
        let dir = tempfile::tempdir().unwrap();
        let core = Session::desktop(dir.path(), None).unwrap();
        let mut a = tab(&core);
        let mut b = tab(&core);
        a.committed(&core, "https://slow.example/".into(), true);
        b.committed(&core, "https://quick.example/".into(), true);
        b.loaded(&core, true);
        a.loaded(&core, true);
        let rows = core.recent();
        assert_eq!(rows[0].url, b.url);
        assert_eq!(rows[1].url, a.url);
        a.committed(&core, a.url.clone(), true);
        b.committed(&core, b.url.clone(), true);
        core.clear_history().unwrap();
        a.loaded(&core, true);
        b.committed(&core, "https://fresh.example/".into(), true);
        b.loaded(&core, true);
        let rows = core.recent();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].url, b.url);

        let mut settings = core.preferences();
        settings.remember_history = false;
        core.save_preferences(settings.clone()).unwrap();
        a.committed(&core, a.url.clone(), true);
        settings.remember_history = true;
        core.save_preferences(settings).unwrap();
        a.loaded(&core, true);
        assert_eq!(core.recent().len(), 1);
        assert_eq!(core.recent()[0].url, b.url);
    }

    #[test]
    fn leaving_a_displayed_page_before_it_finishes_keeps_its_visit() {
        let dir = tempfile::tempdir().unwrap();
        let core = Session::desktop(dir.path(), None).unwrap();
        let mut a = tab(&core);
        let start = a.url.clone();
        let next = "https://second.example/";
        // A slow resource keeps the first page loading. A link leaves it.
        a.committed(&core, start.clone(), true);
        a.title_changed(&core, &start, "Still loading".into());
        a.committed(&core, next.into(), true);
        a.loaded(&core, true);
        let entries = core.history_page(String::new(), String::new(), 10).entries;
        let urls: Vec<_> = entries.iter().map(|e| e.url.as_str()).collect();
        assert_eq!(urls, [next, start.as_str()]);
        // A failed page still leaves nothing behind.
        a.committed(&core, "https://failed.example/".into(), true);
        a.loaded(&core, false);
        a.committed(&core, next.into(), true);
        a.loaded(&core, true);
        let page = core.history_page("failed".into(), String::new(), 10);
        assert!(page.entries.is_empty());
    }
    #[test]
    fn a_followed_redirect_cannot_navigate_the_originating_device() {
        let dir = tempfile::tempdir().unwrap();
        let core = Session::desktop(dir.path(), None).unwrap();
        let initial = core
            .open_url(String::new(), "https://first.example/".into())
            .unwrap();
        let page = LiveDocument::new(initial.clone(), "First".into());
        page.follow_peer();
        page.commit(&core, initial.url.clone(), true);
        page.title(
            &core,
            initial.url.clone(),
            "A title from a different device".into(),
        );
        page.commit(&core, "https://mobile.example/".into(), true);
        page.history_changed(&core, "https://mobile.example/redirect".into(), true);
        page.finish(&core, true);
        assert_eq!(
            core.current_visit(initial.id.clone()).unwrap().url,
            initial.url
        );
        assert_ne!(
            core.sidebar().rows[0].title,
            "A title from a different device"
        );
        assert!(core.recent().is_empty());
        page.local_action();
        page.history_changed(&core, "https://mobile.example/next".into(), true);
        page.finish(&core, true);
        assert_eq!(
            core.current_visit(initial.id).unwrap().url,
            "https://mobile.example/next"
        );
        assert_eq!(core.recent().len(), 1);
    }

    /// SQLite refuses the journal insert, as it does on a full disk.
    fn failed_save(core: &Session) -> (Document, rusqlite::Connection) {
        let mut page = tab(core);
        page.committed(core, page.url.clone(), true);
        page.title_changed(core, "https://first.example/", "Start".into());
        assert_eq!(page.reconcile(core), Change::Unchanged);
        let db = rusqlite::Connection::open(core.files.database()).unwrap();
        db.execute_batch(
            "CREATE TRIGGER full BEFORE INSERT ON journal
             BEGIN SELECT RAISE(FAIL,'disk full'); END;",
        )
        .unwrap();
        page.committed(core, "https://second.example/".into(), true);
        page.title_changed(core, "https://second.example/", "Second".into());
        page.loaded(core, true);
        (page, db)
    }

    #[test]
    fn a_failed_save_keeps_the_old_row_until_the_next_commit() {
        let dir = tempfile::tempdir().unwrap();
        let core = Session::desktop(dir.path(), None).unwrap();
        let (mut page, db) = failed_save(&core);
        assert!(page.address_unsaved() && !page.dirty && !page.private_result);
        assert_eq!(page.url, "https://second.example/");
        let row = &core.sidebar().rows[0];
        assert_eq!(
            (row.url.as_str(), row.title.as_str()),
            ("https://first.example/", "Start")
        );
        let visits = core.recent();
        assert_eq!(visits.len(), 1);
        assert_eq!(visits[0].url, "https://first.example/");
        db.execute_batch("DROP TRIGGER full").unwrap();
        page.committed(&core, page.url.clone(), true);
        assert_eq!(core.sidebar().rows[0].url, page.url);
        assert!(!page.address_unsaved());
        page.title_changed(&core, "https://second.example/", "Second".into());
        assert_eq!(core.sidebar().rows[0].title, "Second");
        // Once saved, a clean page follows a peer's close like any other.
        core.close_tab(page.visit.as_ref().unwrap().id.clone())
            .unwrap();
        assert_eq!(page.reconcile(&core), Change::Retire);
    }

    #[test]
    fn an_unsaved_address_survives_a_peer_navigation_without_overwriting_it() {
        let dir = tempfile::tempdir().unwrap();
        let core = Session::desktop(dir.path(), None).unwrap();
        let (mut page, db) = failed_save(&core);
        let stale_url = page.url.clone();
        db.execute_batch("DROP TRIGGER full").unwrap();
        let visit = page.visit.clone().unwrap();
        core.navigate(
            visit.id,
            visit.navigation_id,
            "https://peer.example/".into(),
        )
        .unwrap();
        page.history_changed(&core, "https://second.example/late".into(), true);
        assert_eq!(page.reconcile(&core), Change::Preserve);
        assert!(page.should_follow() && !page.was_replaced());
        assert_eq!(page.url, "https://second.example/late");
        assert_eq!(core.sidebar().rows[0].url, "https://peer.example/");
        let visits = core.recent();
        assert_eq!(visits.len(), 1);
        assert_eq!(visits[0].url, "https://first.example/");

        let space = page.recovery_space(&core).unwrap();
        assert!(matches!(
            page.reopen_address(&core, space.clone(), stale_url),
            Err(LabError::Changed)
        ));
        db.execute_batch(
            "CREATE TRIGGER full BEFORE INSERT ON journal
             BEGIN SELECT RAISE(FAIL,'disk full'); END;",
        )
        .unwrap();
        assert!(matches!(
            page.reopen_address(&core, space.clone(), page.url.clone()),
            Err(LabError::Save)
        ));
        assert!(page.detached() && page.address_unsaved());
        assert_eq!(core.sidebar().rows.len(), 1);
        assert_eq!(core.sidebar().rows[0].url, "https://peer.example/");

        db.execute_batch("DROP TRIGGER full").unwrap();
        let reopened = page.reopen_address(&core, space, page.url.clone()).unwrap();
        assert_eq!(reopened.url, "https://second.example/late");
        assert_eq!(core.sidebar().rows.len(), 2);
        assert_eq!(core.sidebar().rows[0].url, "https://peer.example/");
    }

    #[test]
    fn a_private_result_after_a_failed_save_never_reopens() {
        let dir = tempfile::tempdir().unwrap();
        let core = Session::desktop(dir.path(), None).unwrap();
        let (mut page, db) = failed_save(&core);
        db.execute_batch("DROP TRIGGER full").unwrap();
        page.committed(&core, page.url.clone(), false);
        assert!(!page.address_unsaved() && page.private_result);
        assert_eq!(core.sidebar().rows[0].url, "https://first.example/");
        core.close_tab(page.visit.as_ref().unwrap().id.clone())
            .unwrap();
        assert_eq!(page.reconcile(&core), Change::Preserve);
        let space = page.recovery_space(&core).unwrap();
        assert!(page.reopen_address(&core, space, page.url.clone()).is_err());
    }

    #[test]
    fn a_page_with_an_unsaved_address_is_recoverable_after_its_tab_closes() {
        let dir = tempfile::tempdir().unwrap();
        let core = Session::desktop(dir.path(), None).unwrap();
        let (mut page, db) = failed_save(&core);
        db.execute_batch("DROP TRIGGER full").unwrap();
        let id = page.visit.as_ref().unwrap().id.clone();
        core.close_tab(id).unwrap();
        assert_eq!(page.reconcile(&core), Change::Preserve);
        let space = page.recovery_space(&core).unwrap();
        let next = page
            .reopen_address(&core, space, "https://second.example/".into())
            .unwrap();
        assert_eq!(core.current_visit(next.id).unwrap().url, page.url);
    }

    #[test]
    fn matching_get_keeps_its_live_document_when_a_peer_wins_the_revision() {
        let dir = tempfile::tempdir().unwrap();
        let core = Session::desktop(dir.path(), None).unwrap();
        for draft in [true, false] {
            let mut page = tab(&core);
            let before = page.visit.clone().unwrap();
            page.committed(&core, before.url.clone(), true);
            page.dirty = draft;
            let other = core
                .navigate(
                    before.id.clone(),
                    before.navigation_id.clone(),
                    "https://second.example/".into(),
                )
                .unwrap();
            let winner = core
                .navigate(other.id, other.navigation_id, before.url.clone())
                .unwrap();
            assert_ne!(before.navigation_id, winner.navigation_id);
            assert_eq!(page.reconcile(&core), Change::Unchanged);
            assert_eq!(page.navigation_id(), Some(winner.navigation_id.as_str()));
            assert_eq!(page.dirty, draft);
            assert!(!page.detached() && !page.should_follow() && !page.was_replaced());
            let saved = core.sidebar().pending;
            page.title_changed(&core, &winner.url, "Late title".into());
            page.loaded(&core, true);
            assert!(!page.remember_icon(&core, &winner.url, 2, 2, vec![0; 16]));
            assert_eq!(core.sidebar().pending, saved);
            assert!(core.recent().is_empty());

            page.local_action();
            page.committed(&core, "https://third.example/".into(), true);
            assert_eq!(
                core.current_visit(before.id).unwrap().url,
                "https://third.example/"
            );
        }
    }

    #[test]
    fn matching_address_alone_cannot_adopt_an_uncommitted_or_private_document() {
        let dir = tempfile::tempdir().unwrap();
        let core = Session::desktop(dir.path(), None).unwrap();
        for private in [true, false] {
            let mut page = tab(&core);
            let before = page.visit.clone().unwrap();
            if private {
                page.committed(&core, before.url.clone(), false);
            }
            let other = core
                .navigate(
                    before.id,
                    before.navigation_id,
                    "https://second.example/".into(),
                )
                .unwrap();
            core.navigate(other.id, other.navigation_id, before.url)
                .unwrap();
            assert_eq!(
                page.reconcile(&core),
                if private {
                    Change::Preserve
                } else {
                    Change::Retire
                }
            );
            assert!(page.detached());
        }
    }

    #[test]
    fn late_callbacks_after_remote_changes_never_recreate_or_overwrite() {
        let dir = tempfile::tempdir().unwrap();
        let core = Session::desktop(dir.path(), None).unwrap();
        let mut a = tab(&core);
        let mut b = tab(&core);
        a.dirty = true;
        let old = a.visit.clone().unwrap();
        core.navigate(
            old.id.clone(),
            old.navigation_id,
            "https://other.example/".into(),
        )
        .unwrap();
        core.close_tab(b.visit.as_ref().unwrap().id.clone())
            .unwrap();
        assert_eq!(a.reconcile(&core), Change::Preserve);
        assert!(a.detached());
        assert_eq!(b.reconcile(&core), Change::Retire);
        a.committed(&core, "https://old.example/".into(), true);
        a.title_changed(&core, "https://old.example/", "Draft".into());
        a.loaded(&core, true);
        b.committed(&core, "https://late.example/".into(), true);
        assert_eq!(core.sidebar().rows.len(), 1);
        assert_eq!(core.sidebar().rows[0].url, "https://other.example/");
        assert!(core.recent().is_empty());
    }
    #[test]
    fn a_new_address_can_be_followed_even_when_a_draft_needs_saving() {
        let dir = tempfile::tempdir().unwrap();
        let core = Session::desktop(dir.path(), None).unwrap();
        for (loaded, close, dirty) in [
            (true, false, false),
            (true, true, false),
            (false, false, false),
            (true, false, true),
        ] {
            let mut page = tab(&core);
            if loaded {
                page.committed(&core, page.url.clone(), true);
            }
            page.dirty = dirty;
            let v = page.visit.clone().unwrap();
            if close {
                core.close_tab(v.id.clone()).unwrap();
            } else {
                core.navigate(
                    v.id.clone(),
                    v.navigation_id,
                    "https://other.example/".into(),
                )
                .unwrap();
            }
            assert_eq!(
                page.reconcile(&core),
                if dirty {
                    Change::Preserve
                } else {
                    Change::Retire
                }
            );
            assert_eq!(page.should_follow(), !close);
            assert!(!page.was_replaced());
            page.committed(&core, "https://old.example/".into(), true);
            assert_eq!(
                core.current_visit(v.id).map(|v| v.url),
                (!close).then(|| "https://other.example/".into())
            );
        }
    }

    #[test]
    fn renderer_navigation_tracks_only_shareable_documents() {
        let dir = tempfile::tempdir().unwrap();
        let core = Session::desktop(dir.path(), None).unwrap();
        let mut a = tab(&core);
        let initial = core.revision();
        a.committed(&core, "https://first.example/post".into(), false);
        a.title_changed(&core, "https://first.example/post", "Private".into());
        a.loaded(&core, true);
        assert_eq!(core.revision(), initial);
        assert!(core.recent().is_empty());
        a.committed(&core, "https://first.example/article".into(), true);
        a.title_changed(&core, "https://first.example/article", "Article".into());
        a.title_changed(&core, "https://first.example/post", "Old title".into());
        a.loaded(&core, true);
        assert_eq!(core.sidebar().rows[0].title, "Article");
        assert_eq!(core.recent()[0].title, "Article");
        assert_eq!(a.reconcile(&core), Change::Unchanged);
    }

    #[test]
    fn in_page_navigation_keeps_the_form_even_when_the_tab_closes() {
        let dir = tempfile::tempdir().unwrap();
        let core = Session::desktop(dir.path(), None).unwrap();
        let mut a = tab(&core);
        let id = a.visit.as_ref().unwrap().id.clone();
        a.committed(&core, a.url.clone(), true);
        a.title_changed(&core, &a.url.clone(), "Draft".into());
        a.dirty = true;
        for path in ["step/2?draft=1", "step/2?draft=1#notes", "", "step/3"] {
            let url = format!("https://first.example/{path}");
            a.history_changed(&core, url.clone(), true);
            a.loaded(&core, true);
            assert!(a.dirty && !a.private_result);
            assert_eq!(a.reconcile(&core), Change::Unchanged);
            let revision = core.revision();
            a.history_changed(&core, url.clone(), true);
            assert_eq!(core.revision(), revision);
            let row = &core.sidebar().rows[0];
            assert_eq!((&row.url, row.title.as_str()), (&url, "Draft"));
            assert_eq!(core.recent()[0].url, url);
        }
        core.close_tab(id).unwrap();
        assert_eq!(a.reconcile(&core), Change::Preserve);
        assert!(a.dirty && a.detached());
        a.history_changed(&core, "https://first.example/late".into(), true);
        a.loaded(&core, true);
        assert!(core.sidebar().rows.is_empty());
        assert_eq!(core.recent()[0].url, "https://first.example/step/3");
    }

    #[test]
    fn history_never_promotes_a_post_or_an_unproven_document() {
        let dir = tempfile::tempdir().unwrap();
        let core = Session::desktop(dir.path(), None).unwrap();
        let mut a = tab(&core);
        let initial = core.revision();
        for (prior, next, share) in [
            (None, "/unconfirmed", true),
            (Some(false), "/after-post", true),
            (Some(true), "/untrusted", false),
            (Some(true), ":8443/changed-port", true),
            (Some(true), ".example.org/different", true),
        ] {
            if let Some(get) = prior {
                a.committed(&core, "https://first.example/".into(), get);
            }
            a.history_changed(&core, format!("https://first.example{next}"), share);
            a.history_changed(&core, format!("https://first.example{next}#later"), true);
            a.title_changed(&core, &a.url.clone(), "Private".into());
            a.loaded(&core, true);
            assert!(a.private_result);
            assert_eq!(core.revision(), initial);
            assert!(core.recent().is_empty());
        }
        a.dirty = true;
        a.committed(&core, "https://first.example/replaced".into(), true);
        assert!(!a.private_result && !a.dirty);
        a.dirty = true;
        a.committed(&core, a.url.clone(), true);
        assert!(a.dirty);
    }

    #[test]
    fn a_late_history_callback_cannot_undo_a_peer_navigation() {
        let dir = tempfile::tempdir().unwrap();
        let core = Session::desktop(dir.path(), None).unwrap();
        let mut a = tab(&core);
        a.committed(&core, a.url.clone(), true);
        let visit = a.visit.clone().unwrap();
        a.dirty = true;
        core.navigate(
            visit.id,
            visit.navigation_id,
            "https://peer.example/".into(),
        )
        .unwrap();
        a.history_changed(&core, "https://first.example/stale".into(), true);
        a.loaded(&core, true);
        assert_eq!(core.sidebar().rows[0].url, "https://peer.example/");
        assert!(core.recent().is_empty());
        assert_eq!(a.reconcile(&core), Change::Preserve);
    }

    #[test]
    fn hidden_drafts_stay_with_their_last_space_even_if_another_space_is_open() {
        let dir = tempfile::tempdir().unwrap();
        let core = Session::desktop(dir.path(), None).unwrap();
        let home = core.sidebar().space_id;
        let space = core.create_space("Trips".into()).unwrap();
        let mut a = tab(&core);
        let id = a.visit.as_ref().unwrap().id.clone();
        a.viewed_in(&core, &home);
        a.committed(&core, a.url.clone(), true);
        a.dirty = true;
        core.relocate(id.clone(), crate::DropTarget::Space, space.clone())
            .unwrap();
        assert_eq!(a.reconcile(&core), Change::Unchanged);
        assert!(a.recovery_space(&core).is_none());
        core.close_tab(id.clone()).unwrap();
        assert_eq!(a.reconcile(&core), Change::Preserve);
        assert_eq!(a.recovery_space(&core), Some(space.clone()));
        a.viewed_in(&core, &home);
        assert!(
            a.reopen_address(&core, home.clone(), a.url.clone())
                .is_err()
        );
        assert!(
            a.reopen_address(&core, space.clone(), "https://other.example/".into())
                .is_err()
        );
        assert!(core.workspace(space.clone()).rows.is_empty());
        let next = a
            .reopen_address(&core, space.clone(), a.url.clone())
            .unwrap();
        assert_ne!(id, next.id);
        assert!(a.dirty && a.detached());
        assert!(core.current_visit(id).is_none());
        a.committed(&core, "https://never-shared.example/".into(), true);
        assert_eq!(core.workspace(space.clone()).rows[0].url, next.url);
        let other_dir = tempfile::tempdir().unwrap();
        let other = Session::desktop(other_dir.path(), None).unwrap();
        assert!(a.recovery_space(&other).is_none());
        core.close_tab(next.id).unwrap();
        core.remove_space(space).unwrap();
        assert_eq!(a.recovery_space(&core), Some(home));
    }

    #[test]
    fn drafts_go_home_after_a_peer_removes_their_space_but_never_to_an_isolated_one() {
        use crate::peers::{paired, wait_for};

        let dir = tempfile::tempdir().unwrap();
        let (_runtime, task, peer, core) = paired(dir.path());
        let home = HOME.to_string();
        let space = peer.create_space("Trips".into()).unwrap();
        let plan = peer
            .open_url(space.clone(), "https://plan.example/".into())
            .unwrap();
        let mail = peer
            .open_url(space.clone(), "https://mail.example/".into())
            .unwrap();
        peer.relocate(
            mail.id.clone(),
            crate::DropTarget::Essentials,
            String::new(),
        )
        .unwrap();
        wait_for("the Space and its tabs", || {
            core.workspace(space.clone()).rows.len() == 1 && core.sidebar().essentials.len() == 1
        });
        let separate = core.create_isolated("Work".into()).unwrap();
        let own = separate
            .open_url(String::new(), "https://work.example/".into())
            .unwrap();

        let edit = |id: &str| {
            let mut page = Document::new(core.current_visit(id.into()).unwrap(), "Draft".into());
            page.viewed_in(&core, &space);
            page.committed(&core, page.url.clone(), true);
            page.dirty = true;
            assert_eq!(page.reconcile(&core), Change::Unchanged);
            page
        };
        let mut ordinary = edit(&plan.id);
        let mut essential = edit(&mail.id);

        peer.close_tab(plan.id).unwrap();
        peer.remove_space(space.clone()).unwrap();
        wait_for("the removed Space", || {
            core.sidebar().spaces.iter().all(|s| s.id != space)
        });
        assert_eq!(ordinary.reconcile(&core), Change::Preserve);
        // The Essential outlives the Space where it was last viewed.
        assert_eq!(essential.reconcile(&core), Change::Unchanged);
        assert!(essential.recovery_space(&core).is_none());
        peer.close_tab(mail.id).unwrap();
        wait_for("the closed Essential", || {
            core.sidebar().essentials.is_empty()
        });
        assert_eq!(essential.reconcile(&core), Change::Preserve);

        // Every stream uses the same HOME ID, so only the scope separates them.
        assert_eq!(separate.sidebar().space_id, home);
        for page in [&ordinary, &essential] {
            assert!(page.dirty && page.detached());
            assert_eq!(page.recovery_space(&core), Some(home.clone()));
            assert!(page.recovery_space(&separate).is_none());
            for (session, target) in [(&separate, &home), (&core, &space)] {
                assert!(
                    page.reopen_address(session, target.clone(), page.url.clone())
                        .is_err()
                );
            }
            let next = page
                .reopen_address(&core, home.clone(), page.url.clone())
                .unwrap();
            assert_eq!(core.current_visit(next.id).unwrap().url, page.url);
        }
        assert_eq!(core.sidebar().rows.len(), 2);
        let rows = separate.sidebar().rows;
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].id, own.id);
        task.abort();
    }

    #[test]
    fn essentials_recover_in_the_viewed_space_but_private_results_never_reopen() {
        let dir = tempfile::tempdir().unwrap();
        let core = Session::desktop(dir.path(), None).unwrap();
        let space = core.create_space("Reading".into()).unwrap();
        let visit = core
            .open_url(String::new(), "https://article.example/".into())
            .unwrap();
        core.relocate(
            visit.id.clone(),
            crate::DropTarget::Essentials,
            String::new(),
        )
        .unwrap();
        let page = LiveDocument::new(visit.clone(), "News".into());
        page.viewed_in(&core, space.clone());
        assert_eq!(page.change(&core), Change::Unchanged);
        page.commit(&core, visit.url.clone(), false);
        core.close_tab(visit.id).unwrap();
        assert_eq!(page.change(&core), Change::Preserve);
        assert_eq!(page.recovery_space(&core), Some(space.clone()));
        assert!(
            page.reopen_address(&core, space.clone(), visit.url.clone())
                .is_err()
        );
        page.recovered_commit(visit.url.clone(), true);
        page.recovered_commit(visit.url.clone(), false);
        assert!(
            page.reopen_address(&core, space.clone(), visit.url.clone())
                .is_err()
        );
        page.recovered_commit(visit.url.clone(), true);
        assert!(
            page.reopen_address(&core, space.clone(), visit.url.clone())
                .is_ok()
        );
        let mut preview = Document::preview(mellow_address::page(&visit.url).unwrap());
        preview.viewed_in(&core, &space);
        preview.committed(&core, visit.url.clone(), true);
        assert!(preview.reopen_address(&core, space, visit.url).is_err());
    }
}
#[cfg(test)]
mod replay_tests;
