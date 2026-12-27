//! One live top-level document. Its renderer can describe only the tab revision
//! it was opened for. Detaching preserves unsaved input without restoring a
//! deleted ID or sending any more changes to peers.
use crate::{Session, Visit};
use std::sync::Mutex;

#[derive(Debug, PartialEq, Eq, uniffi::Enum)]
pub enum Change {
    Unchanged,
    Retire,
    Preserve,
}
pub struct Document {
    visit: Option<Visit>,
    pub url: String,
    pub title: String,
    pub dirty: bool,
    pub private_result: bool,
    record: bool,
    may_cache_icon: bool,
}

impl Document {
    pub fn new(visit: Visit, title: String) -> Self {
        Self {
            url: visit.url.clone(),
            title,
            visit: Some(visit),
            dirty: false,
            private_result: false,
            record: false,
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
            private_result: true,
            record: false,
            may_cache_icon: false,
        }
    }

    pub fn navigation_id(&self) -> Option<&str> {
        self.visit
            .as_ref()
            .map(|visit| visit.navigation_id.as_str())
    }
    pub fn detached(&self) -> bool {
        self.visit.is_none()
    }
    pub fn reconcile(&mut self, core: &Session) -> Change {
        let Some(visit) = &self.visit else {
            return Change::Unchanged;
        };
        if core
            .current_visit(visit.id.clone())
            .is_some_and(|v| v.navigation_id == visit.navigation_id)
        {
            return Change::Unchanged;
        }
        self.detach();
        if self.dirty {
            Change::Preserve
        } else {
            Change::Retire
        }
    }
    pub fn detach(&mut self) {
        self.visit = None;
        self.record = false;
        self.may_cache_icon = false;
    }
    /// The browser reports the final main-frame address, including redirects.
    /// No session history, POST destination or private title crosses this boundary.
    pub fn committed(&mut self, core: &Session, url: String, share: bool) {
        let Some(dest) = mellow_address::page(&url) else {
            return;
        };
        if self.url != url {
            if self.url.split('#').next() != url.split('#').next() {
                self.dirty = false;
            }
            self.title = dest.host;
            self.url = url;
        }
        self.private_result = !share;
        self.record = false;
        self.may_cache_icon = false;
        if !share {
            return;
        }
        if let Some(v) = &self.visit
            && let Ok(next) = core.navigate(v.id.clone(), v.navigation_id.clone(), self.url.clone())
        {
            self.visit = Some(next);
            self.record = true;
            self.may_cache_icon = true;
        }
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
            && v.url == url
        {
            let _ = core.describe(v.id.clone(), v.navigation_id.clone(), self.title.clone());
        }
    }
    pub fn loaded(&mut self, core: &Session, success: bool) {
        if std::mem::take(&mut self.record)
            && success
            && let Some(v) = &self.visit
        {
            let _ = core.remember_visit(v.id.clone(), v.navigation_id.clone());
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
    pub fn user_input(&self) {
        self.0.lock().unwrap().dirty = true;
    }
    pub fn change(&self, session: &Session) -> Change {
        self.0.lock().unwrap().reconcile(session)
    }
    pub fn commit(&self, session: &Session, url: String, share: bool) {
        self.0.lock().unwrap().committed(session, url, share);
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
}
