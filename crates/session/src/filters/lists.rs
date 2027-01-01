//! Lists belong to the ordinary stream. Their downloads, counts and errors
//! stay on this device, in the manager that the shell attaches.
use super::{FilterEdit, FilterList, Model, mobile};
use crate::{LabError, Session, navigation::clean_title};
use mellow_filters::{Entry, FetchError, Group, ListStatus, Manager, Selection, catalog};
use mellow_model::{Command, Id, ListSource};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, Weak},
    time::Duration,
};

/// Device-only answer to the question about cookie notices.
const COOKIES: u32 = 48;
const LIMIT: usize = 64;
const NAMESPACE: Id = Id::from_u128(0x6d656c6c_6f77_4e78_9c1a_66696c746572);

/// The two lists behind the first-use question, by catalogue id.
const COOKIE_LISTS: [&str; 2] = ["easylist-cookies", "ubo-cookies"];

fn is_on(model: &Model, entry: &Entry) -> bool {
    (model.filters.lists.get(&entry.id)).map_or(entry.on, |field| field.value)
}

pub(super) fn selection(model: &Model, catalog: &[Entry]) -> Selection {
    Selection {
        lists: catalog
            .iter()
            .filter(|entry| is_on(model, entry))
            .map(|entry| entry.id.clone())
            .collect(),
        sources: (model.filters.sources.iter())
            .filter_map(|(id, field)| Some((*id, field.value.clone().filter(|s| s.on)?)))
            .collect(),
    }
}

fn switch_list(
    model: &Model,
    catalog: &[Entry],
    id: &str,
    on: bool,
) -> Result<Option<FilterEdit>, LabError> {
    if let Ok(id) = id.parse::<Id>() {
        let field = model.filters.sources.get(&id);
        let (field, mut source) = field
            .and_then(|field| Some((field, field.value.clone()?)))
            .ok_or(LabError::FilterList)?;
        if source.on == on {
            return Ok(None);
        }
        source.on = on;
        return Ok(Some(FilterEdit::Source {
            id,
            prior: Some(field.revision),
            source: Some(source),
        }));
    }
    let entry = (catalog.iter().find(|entry| entry.id == id)).ok_or(LabError::FilterList)?;
    Ok((is_on(model, entry) != on).then(|| FilterEdit::List {
        id: id.into(),
        prior: model.filters.lists.get(id).map(|field| field.revision),
        on,
    }))
}

/// The phones receive this text, never the variant. So a new kind of error
/// cannot break an app, and one with a line number can say so here.
pub(super) fn fetch_error(error: FetchError) -> String {
    match error {
        FetchError::Offline => "Couldn’t download the list. Check your connection and try again.",
        FetchError::Address => "This address can’t be used for a list.",
        FetchError::Refused => "The server didn’t return the list.",
        FetchError::TooLarge => "This list is too large, or your lists together are.",
        FetchError::NotAList => "This address doesn’t contain a filter list.",
        FetchError::Shrunk => {
            "This list lost more than half its rules, so the previous copy stays in use."
        }
        #[allow(
            unreachable_patterns,
            reason = "the list manager can gain an error first"
        )]
        _ => "This list couldn’t be updated, so the previous copy stays in use.",
    }
    .into()
}

/// A list store and what it was last asked to hold. Two sessions of one
/// process can share it: the phone opens synced tabs while the session with
/// the local ones is still there. The one that loads a page decides.
pub(crate) struct Lists {
    pub manager: Arc<Manager>,
    selected: Mutex<Option<Selection>>,
}

impl Lists {
    fn new(manager: Arc<Manager>) -> Self {
        Self {
            manager,
            selected: Mutex::default(),
        }
    }

    pub fn select(&self, next: Selection) {
        let mut selected = self.selected.lock().unwrap_or_else(|e| e.into_inner());
        if selected.as_ref() != Some(&next) {
            self.manager.select(next.clone());
            *selected = Some(next);
        }
    }

    /// The store of this folder, opened by the first session that needs it
    /// and closed with the last. Its files allow only one owner.
    pub fn open(data: &Path, seed: &Path) -> Result<Arc<Self>, LabError> {
        static OPEN: Folders<Lists> = Mutex::new(BTreeMap::new());
        shared(&OPEN, data, || {
            // A test has no main program that can compile in a process.
            #[cfg(test)]
            let manager = Manager::open_on_thread(data, seed);
            #[cfg(not(test))]
            let manager = Manager::open(data, seed);
            let manager = manager.map_err(|_| LabError::Filters)?;
            Ok(Arc::new(Self::new(manager)))
        })
    }
}

type Folders<T> = Mutex<BTreeMap<PathBuf, Weak<T>>>;

fn shared<T>(
    folders: &Folders<T>,
    data: &Path,
    open: impl Fn() -> Result<Arc<T>, LabError>,
) -> Result<Arc<T>, LabError> {
    crate::private_directory(data).map_err(|_| LabError::Filters)?;
    // One folder can have several names, such as Android's /data/user/0.
    let data = data.canonicalize().map_err(|_| LabError::Filters)?;
    let mut folders = folders.lock().unwrap_or_else(|e| e.into_inner());
    let known = folders.get(&data);
    if let Some(open) = known.and_then(Weak::upgrade) {
        return Ok(open);
    }
    // The last owner may still be closing its files on another thread.
    let mut tries = if known.is_some() { 20 } else { 1 };
    let value = loop {
        tries -= 1;
        match open() {
            Ok(value) => break value,
            Err(error) if tries == 0 => return Err(error),
            Err(_) => std::thread::sleep(Duration::from_millis(50)),
        }
    };
    folders.retain(|_, entry| entry.strong_count() > 0);
    folders.insert(data, Arc::downgrade(&value));
    Ok(value)
}

impl Session {
    pub(super) fn list_store(&self) -> Option<Arc<Lists>> {
        let directory = match &self.access {
            crate::protected::Access::Ordinary(directory) => Arc::clone(directory),
            _ => self.siblings.upgrade()?,
        };
        directory.lock().ok()?.lists.clone()
    }

    /// Show this manager's counts and errors in `filter_settings`, and give
    /// it every change of the chosen lists, from this device or another.
    /// Call once per session, on the ordinary one.
    pub fn attach_filter_lists(&self, manager: Arc<Manager>) -> Result<(), LabError> {
        self.attach_lists(Arc::new(Lists::new(manager)))
    }

    pub(super) fn attach_lists(&self, lists: Arc<Lists>) -> Result<(), LabError> {
        let crate::protected::Access::Ordinary(directory) = &self.access else {
            return Err(LabError::FilterScope);
        };
        let mut updates = self.client.subscribe();
        // Choose before anyone can ask for the first file.
        let chosen = |model: &Model| selection(model, catalog());
        let mut last = updates.borrow_and_update().model.as_deref().map(chosen);
        if let Some(first) = &last {
            lists.select(first.clone());
        }
        let target = Arc::downgrade(&lists);
        directory.lock().map_err(|_| LabError::Filters)?.lists = Some(lists);
        self._runtime.spawn(async move {
            loop {
                if updates.changed().await.is_err() {
                    return;
                }
                let model = updates.borrow_and_update().model.clone();
                // A locked browser keeps the lists it had.
                if let Some(next) = model.as_deref().map(chosen)
                    && last.as_ref() != Some(&next)
                {
                    let Some(lists) = target.upgrade() else {
                        return;
                    };
                    lists.select(next.clone());
                    last = Some(next);
                }
            }
        });
        Ok(())
    }

    /// Return the ordinary stream’s selected lists without private Space data.
    pub fn filter_selection(&self) -> Result<Selection, LabError> {
        let (own, shared) = self.filter_models()?;
        Ok(selection(shared.as_ref().unwrap_or(&own), catalog()))
    }

    pub(super) fn filter_rows(&self, model: &Model) -> Vec<FilterList> {
        let mut status: BTreeMap<String, ListStatus> = self
            .list_store()
            .map(|lists| lists.manager.status())
            .unwrap_or_default()
            .into_iter()
            .map(|status| (status.id.clone(), status))
            .collect();
        let mut rows: Vec<_> = catalog()
            .iter()
            .map(|entry| FilterList {
                id: entry.id.clone(),
                group: format!("{:?}", entry.group),
                name: entry.name.clone(),
                url: entry.url.clone(),
                home: entry.home.clone(),
                on: is_on(model, entry),
                trusted: entry.trusted,
                rules: 0,
                updated: None,
                updating: false,
                error: None,
            })
            .collect();
        for (id, field) in &model.filters.sources {
            let Some(source) = &field.value else {
                continue;
            };
            rows.push(FilterList {
                id: id.to_string(),
                group: "Custom".into(),
                name: source.title.clone(),
                url: source.url.clone(),
                home: String::new(),
                on: source.on,
                trusted: source.trusted,
                rules: 0,
                updated: None,
                updating: false,
                error: None,
            });
        }
        for row in &mut rows {
            if let Some(status) = status.remove(&row.id) {
                row.rules = status.rules;
                row.updated = status.updated;
                row.updating = status.updating;
                row.error = status.error.map(fetch_error);
            }
        }
        rows
    }

    pub(super) fn offer_cookie_lists(&self, model: &Model) -> bool {
        let lists: Vec<_> = cookie_lists(catalog()).collect();
        !lists.is_empty()
            && !lists.iter().any(|entry| is_on(model, entry))
            && !self.client.read_local::<bool>(COOKIES).unwrap_or(true)
    }
}

fn cookie_lists(catalog: &[Entry]) -> impl Iterator<Item = &Entry> {
    catalog
        .iter()
        .filter(|entry| entry.group == Group::Cookies && COOKIE_LISTS.contains(&entry.id.as_str()))
}

#[uniffi::export]
impl Session {
    /// Change a catalogue list, or one of the owner's own, in the ordinary stream.
    pub fn set_filter_list(&self, id: String, on: bool) -> Result<(), LabError> {
        self.shared_filters_only()?;
        self.edit_filters(|model| {
            Ok(switch_list(model, catalog(), &id, on)?
                .into_iter()
                .collect())
        })
    }

    /// Add an HTTPS source at the chosen trust level in the ordinary stream.
    pub fn add_filter_list(
        &self,
        url: String,
        title: String,
        trusted: bool,
    ) -> Result<(), LabError> {
        self.shared_filters_only()?;
        let page = mellow_address::page(url.trim())
            .filter(|page| page.url.starts_with("https://"))
            .ok_or(LabError::ListAddress)?;
        let title = match clean_title(&title) {
            title if title.is_empty() => page.host.clone(),
            title => title,
        };
        // The same address is the same list on every device. Two devices
        // that add it at once agree, unless they differ about its trust.
        let id = Id::new_v5(&NAMESPACE, page.url.as_bytes());
        self.edit_filters(|model| {
            let sources = &model.filters.sources;
            if catalog().iter().any(|entry| entry.url == page.url)
                || (sources.values()).any(|f| f.value.as_ref().is_some_and(|s| s.url == page.url))
            {
                return Err(LabError::ListExists);
            }
            if sources.values().filter(|f| f.value.is_some()).count() >= LIMIT {
                return Err(LabError::TooManyLists);
            }
            Ok(vec![FilterEdit::Source {
                id,
                prior: sources.get(&id).map(|field| field.revision),
                source: Some(ListSource {
                    url: page.url,
                    title,
                    trusted,
                    on: true,
                }),
            }])
        })
    }

    /// Clear a custom source while retaining its revision.
    pub fn remove_filter_list(&self, id: String) -> Result<(), LabError> {
        self.shared_filters_only()?;
        let id: Id = id.parse().map_err(|_| LabError::FilterList)?;
        self.edit_filters(|model| {
            let field = (model.filters.sources.get(&id))
                .filter(|field| field.value.is_some())
                .ok_or(LabError::FilterList)?;
            Ok(vec![FilterEdit::Source {
                id,
                prior: Some(field.revision),
                source: None,
            }])
        })
    }

    /// The answer stays on this device. True also switches the lists on.
    pub fn answer_cookie_lists(&self, hide: bool) -> Result<(), LabError> {
        self.shared_filters_only()?;
        self.require_unlocked()?;
        self.answer_cookies(catalog(), hide)
    }
}

impl Session {
    fn answer_cookies(&self, catalog: &[Entry], hide: bool) -> Result<(), LabError> {
        let mut edits = Vec::new();
        if hide {
            let snapshot = self.visible_snapshot();
            let model = snapshot.model.as_ref().ok_or(LabError::Locked)?;
            let lists: Vec<_> = cookie_lists(catalog).collect();
            if lists.is_empty() {
                return Err(LabError::FilterList);
            }
            edits = lists
                .into_iter()
                .filter(|entry| !is_on(model, entry))
                .collect();
        }
        if edits.is_empty() {
            return (self.client.replace_local(COOKIES, &true)).map_err(|_| LabError::Save);
        }
        // The lists and the answer are saved together or not at all.
        self.client
            .edit_group_with(COOKIES, |model| {
                let commands = edits
                    .into_iter()
                    .filter_map(|entry| switch_list(model, catalog, &entry.id, true).transpose())
                    .map(|edit| edit.map(Command::Filter))
                    .collect::<Result<_, _>>()?;
                Ok((commands, true))
            })
            .map_err(|_| LabError::Save)?;
        Ok(())
    }
}

/// A preview for the owner, in the words of the screens.
pub(super) fn preview(result: Result<mellow_filters::Preview, FetchError>) -> mobile::Previewed {
    let preview = result.map_err(|error| LabError::ListPreview(fetch_error(error)))?;
    Ok(super::FilterPreview {
        url: preview.url,
        title: preview.title,
        home: preview.home,
        bytes: preview.bytes,
        network: preview.summary.network,
        cosmetic: preview.summary.cosmetic,
        scriptlets: preview.summary.scriptlets,
        needs_trust: preview.summary.needs_trust,
        unsupported: preview.summary.unsupported,
        sample: preview.sample,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use mellow_model::Filters;

    fn entry(id: &str, group: Group, on: bool) -> Entry {
        Entry {
            id: id.into(),
            group,
            name: id.to_uppercase(),
            url: format!("https://lists.test/{id}"),
            home: String::new(),
            licence: "unconfirmed".into(),
            hours: 24,
            on,
            trusted: false,
            stop: false,
            seed: false,
        }
    }

    #[test]
    fn sessions_on_one_folder_share_its_store_until_the_last_one_goes() {
        let dir = tempfile::tempdir().unwrap();
        let (first, other) = (dir.path().join("a"), dir.path().join("b"));
        let folders = Mutex::default();
        let owner = Mutex::new(Weak::new());
        let opened = std::cell::Cell::new(0);
        // Like the real store, this refuses a second owner.
        let open = |path: &Path| {
            shared(&folders, path, || {
                let mut owner = owner.lock().unwrap();
                if path.starts_with(&first) && owner.strong_count() > 0 {
                    return Err(LabError::Filters);
                }
                opened.set(opened.get() + 1);
                let value = Arc::new(opened.get());
                if path.starts_with(&first) {
                    *owner = Arc::downgrade(&value);
                }
                Ok(value)
            })
        };
        let one = open(&first).unwrap();
        let two = open(&first.join("../a/.")).unwrap();
        assert!(Arc::ptr_eq(&one, &two));
        assert!(!Arc::ptr_eq(&one, &open(&other).unwrap()));
        drop(one);
        assert!(Arc::ptr_eq(&two, &open(&first).unwrap()));
        drop(two);
        assert_eq!(*open(&first).unwrap(), 3);
        // A failure leaves nothing behind that blocks the next attempt.
        let folder = dir.path().join("c");
        assert!(shared(&folders, &folder, || Err(LabError::Filters)).is_err());
        assert_eq!(*open(&folder).unwrap(), 4);
    }

    #[test]
    fn only_a_difference_from_the_catalogue_is_stored() {
        let catalog = [
            entry("ads", Group::Ads, true),
            entry("extra", Group::Ads, false),
        ];
        let mut model = Model::default();
        assert_eq!(selection(&model, &catalog).lists, ["ads"]);
        assert!(
            switch_list(&model, &catalog, "ads", true)
                .unwrap()
                .is_none()
        );
        for (id, on) in [("ads", false), ("extra", true), ("ads", true)] {
            let edit = switch_list(&model, &catalog, id, on).unwrap().unwrap();
            model.apply(Id::new_v4(), &Command::Filter(edit)).unwrap();
            assert!(switch_list(&model, &catalog, id, on).unwrap().is_none());
        }
        assert_eq!(selection(&model, &catalog).lists, ["ads", "extra"]);
        // A list that left the catalogue is ignored, and returns with it.
        assert!(selection(&model, &[]).lists.is_empty());
        assert_ne!(model.filters, Filters::default());
    }

    #[test]
    fn the_cookie_answer_stays_here_and_switches_two_lists_on() {
        let dir = tempfile::tempdir().unwrap();
        let s = Session::from_path(dir.path(), None).unwrap();
        let catalog = [
            entry("easylist-cookies", Group::Cookies, false),
            entry("adguard-cookies", Group::Cookies, false),
            entry("ubo-cookies", Group::Cookies, false),
        ];
        let answered = || s.client.read_local::<bool>(COOKIES).unwrap();
        assert!(s.answer_cookies(&[], true).is_err() && !answered());
        s.answer_cookies(&catalog, false).unwrap();
        assert!(answered());
        assert_eq!(s.client.snapshot().pending, 0);
        s.answer_cookies(&catalog, true).unwrap();
        let model = s.client.snapshot().model.clone().unwrap();
        assert_eq!(
            selection(&model, &catalog).lists,
            ["easylist-cookies", "ubo-cookies"]
        );
        s.answer_cookies(&catalog, true).unwrap();
        assert_eq!(s.client.snapshot().pending, 2);
    }
}
