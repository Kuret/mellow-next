use crate::{LabError, Session, organize::EditScope};
use mellow_address::{Destination, page, resolve, unsafe_text};
use mellow_model::{Command, Engine, HOME, Id, Item, Parent, Placement};
use std::{str::FromStr, sync::Arc};

#[derive(Clone, Debug, uniffi::Record)]
pub struct Address {
    pub url: String,
    pub host: String,
    pub search: bool,
}

impl From<Destination> for Address {
    fn from(a: Destination) -> Self {
        Self {
            url: a.url,
            host: a.host,
            search: a.search,
        }
    }
}

/// Use the same ASCII scheme, host and optional port in every site panel
/// and upload review. Paths, credentials, query strings and page titles
/// cannot label a permission request.
#[uniffi::export]
pub fn site_origin(page: String) -> Option<String> {
    mellow_address::dialog_origin(&page)
}

/// Only these display fields cross from an offered attachment into the
/// platform file picker. Never retain a signed URL as download metadata.
#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct DownloadDetails {
    pub origin: String,
    pub name: String,
    pub max_bytes: u64,
}

#[uniffi::export]
pub fn download_details(url: String, suggestion: String) -> Option<DownloadDetails> {
    let source = mellow_address::parse_web(&url)?;
    Some(DownloadDetails {
        origin: source.origin().ascii_serialization(),
        name: mellow_address::download_name(&suggestion),
        max_bytes: mellow_address::DOWNLOAD_LIMIT,
    })
}

#[derive(Clone, Debug, Eq, PartialEq, uniffi::Record)]
pub struct Visit {
    pub id: String,
    pub navigation_id: String,
    pub url: String,
}

#[uniffi::export]
pub fn search_engines() -> Vec<String> {
    mellow_address::SEARCH_ENGINES
        .into_iter()
        .map(String::from)
        .collect()
}

/// Applied locally to subresources. The embedded host list has no network access.
#[uniffi::export]
pub fn blocked_request(url: String) -> bool {
    mellow_address::blocked(&url)
}

/// System WebView does not expose a Chromium resource type. Use its
/// fetch metadata when available and otherwise pass "other".
#[uniffi::export]
pub fn blocked_resource(url: String, document: String, kind: String, method: String) -> bool {
    mellow_blocking::blocked(&url, &document, &kind, &method)
}

#[uniffi::export]
pub fn cosmetic_script(url: String) -> Option<String> {
    mellow_blocking::cosmetic_script(&url)
}

#[uniffi::export]
pub fn filter_domains() -> Vec<String> {
    mellow_address::filter_domains()
        .into_iter()
        .map(String::from)
        .collect()
}

#[uniffi::export]
pub fn address(input: String, provider: String) -> Option<Address> {
    resolve(&input, &provider).map(Into::into)
}

#[uniffi::export]
pub fn web_address(url: String) -> Option<Address> {
    page(&url).map(Into::into)
}

/// A history entry may only inherit information from its own document.
#[uniffi::export]
pub fn same_web_origin(first: String, second: String) -> bool {
    matches!((mellow_address::parse_web(&first), mellow_address::parse_web(&second)),
        (Some(a), Some(b)) if a.origin() == b.origin())
}

pub(crate) fn space_id(space: &str) -> Result<Id, LabError> {
    if space.is_empty() {
        return Ok(HOME);
    }
    Id::from_str(space).map_err(|_| LabError::Space)
}

pub(super) fn clean_title(raw: &str) -> String {
    // Drop direction overrides and control characters without cutting a UTF-8 code point.
    let mut result = String::new();
    for c in raw.trim().chars().filter(|c| !unsafe_text(*c)) {
        if result.len() + c.len_utf8() > 768 {
            break;
        }
        result.push(c);
    }
    result.trim().to_owned()
}

#[uniffi::export]
impl Session {
    /// A live engine may be parked in a different Space. Check the original
    /// tab identity before a renderer event or a resume, even when it is hidden.
    pub fn current_visit(&self, tab: String) -> Option<Visit> {
        let id: Id = tab.parse().ok()?;
        let snap = self.visible_snapshot();
        let data = snap.model.as_ref()?.tab(id)?;
        Some(Visit {
            id: tab,
            navigation_id: data.url.revision.to_string(),
            url: data.url.value.clone(),
        })
    }

    /// A preference can change without a navigation. Check both against
    /// the current tab before letting a replacement publish its first page.
    pub fn engine_for_visit(&self, tab: String, revision: String) -> Option<String> {
        let id: Id = tab.parse().ok()?;
        let snap = self.visible_snapshot();
        let model = snap.model.as_ref()?;
        if model.tab(id)?.url.revision.to_string() != revision {
            return None;
        }
        let requested = if self.vault.is_some() {
            model.requested_with_default(id, self.inherited_engine())
        } else {
            model.requested(id)
        };
        Some(crate::sidebar::name(requested))
    }

    /// The shell opens an engine only in response to a local gesture. Blank targets
    /// create a new tab. An existing tab always supplies the revision it displayed.
    pub fn open_url(&self, space: String, url: String) -> Result<Visit, LabError> {
        self.open_in_folder(space, String::new(), url)
    }

    /// A page link opens beside the tab it came from. An Essential is
    /// shared by ordinary Spaces, so use the visible Space for its links.
    /// Never publish a temporary tab with the wrong engine preference.
    /// A link opened without an engine choice stays in the engine its page
    /// asks for, when a new tab in that place would ask for another one.
    pub fn open_page_link(
        &self,
        space: String,
        source: String,
        revision: String,
        link: String,
        engine: String,
    ) -> Result<Visit, LabError> {
        self.require_unlocked()?;
        let space = space_id(&space)?;
        let source: Id = source.parse().map_err(|_| LabError::Tab)?;
        let revision: Id = revision.parse().map_err(|_| LabError::Changed)?;
        let dest = page(&link).ok_or(LabError::Address)?;
        let engine = match engine.as_str() {
            "Inherit" => None,
            name => Some(Engine::named(name).ok_or(LabError::Tab)?),
        };
        let id = Id::new_v4();
        let mut error = LabError::Changed;
        let vault_default = self.vault.is_some().then(|| self.inherited_engine());
        let operation = self
            .client
            .edit_batch(|model, push| {
                // Validate against the same snapshot used for the write. A
                // delayed menu action cannot follow a tab into another Space.
                anyhow::ensure!(
                    model.spaces.contains_key(&space)
                        && model
                            .tab(source)
                            .is_some_and(|tab| tab.url.revision == revision)
                );
                let parent = model.nodes[&source].parent.value;
                let mut at = Placement::end(space);
                if parent != Parent::Essentials {
                    anyhow::ensure!(model.space_of(source) == Some(space));
                    if !matches!(parent, Parent::Recovered(_)) {
                        at.parent = parent;
                        at.after = Some(source);
                    }
                }
                let engine = engine.or_else(|| {
                    let global = vault_default.unwrap_or(model.global.value);
                    let kept = model.requested_with_default(source, global)?;
                    let fresh = model.spaces[&space].engine.value.or(global);
                    (fresh != Some(kept)).then_some(kept)
                });
                error = LabError::Save;
                push(Command::Reopen {
                    id,
                    at,
                    title: dest.host,
                    url: dest.url.clone(),
                    renamed: false,
                    engine,
                });
                Ok(())
            })
            .map_err(|_| error)?;
        Ok(Visit {
            id: id.to_string(),
            navigation_id: operation.to_string(),
            url: dest.url,
        })
    }

    /// Keep a link by opening just its URL in the chosen destination. No
    /// temporary tab in another Space, preview identifier or engine state.
    pub fn open_in_folder(
        &self,
        space: String,
        folder: String,
        url: String,
    ) -> Result<Visit, LabError> {
        self.new_tab(&space, &folder, &url)?
            .save(|command| self.client.edit(command).map_err(|_| LabError::Save))
    }
}

struct NewTab {
    id: Id,
    at: Placement,
    dest: Destination,
}

impl NewTab {
    fn save(self, write: impl FnOnce(Command) -> Result<Id, LabError>) -> Result<Visit, LabError> {
        // Open inherits the Space and global defaults without pinning a tab override.
        let operation = write(Command::Open {
            id: self.id,
            at: self.at,
            title: self.dest.host,
            url: self.dest.url.clone(),
        })?;
        Ok(Visit {
            id: self.id.to_string(),
            navigation_id: operation.to_string(),
            url: self.dest.url,
        })
    }
}

pub struct PreparedNewTab {
    scope: EditScope,
    tab: NewTab,
}

impl PreparedNewTab {
    pub fn save(self) -> Result<Visit, LabError> {
        self.tab.save(|command| self.scope.save(command))
    }
}

impl Session {
    pub fn prepare_ordinary_new_tab(
        self: &Arc<Self>,
        space: String,
        url: String,
    ) -> Result<PreparedNewTab, LabError> {
        let scope = self.ordinary_edit_scope()?;
        let tab = self.new_tab(&space, "", &url)?;
        Ok(PreparedNewTab { scope, tab })
    }

    fn new_tab(&self, space: &str, folder: &str, url: &str) -> Result<NewTab, LabError> {
        // A delayed Keep callback can run before the first watchdog tick
        // after resume. Recheck access without extending the idle deadline.
        let space = space_id(space)?;
        let snap = self.visible_snapshot();
        let model = snap.model.as_ref().ok_or(LabError::Locked)?;
        if !model.spaces.contains_key(&space) {
            return Err(LabError::Space);
        }
        let mut at = Placement::end(space);
        if !folder.is_empty() {
            let id: Id = folder.parse().map_err(|_| LabError::Destination)?;
            if model.space_of(id) != Some(space)
                || !matches!(
                    model.nodes.get(&id).map(|node| &node.item),
                    Some(Item::Folder(_))
                )
            {
                return Err(LabError::Destination);
            }
            at.parent = Parent::Folder(id);
        }
        Ok(NewTab {
            id: Id::new_v4(),
            at,
            dest: page(url).ok_or(LabError::Address)?,
        })
    }
}

#[uniffi::export]
impl Session {
    /// The app also uses this after a main-frame navigation within the live page.
    /// No-op redirects and stale callbacks must not race a newer navigation.
    pub fn navigate(&self, tab: String, expected: String, url: String) -> Result<Visit, LabError> {
        let id: Id = tab.parse().map_err(|_| LabError::Tab)?;
        let prior: Id = expected.parse().map_err(|_| LabError::Changed)?;
        let url = page(&url).ok_or(LabError::Address)?.url;
        let snap = self.visible_snapshot();
        let current = snap
            .model
            .as_ref()
            .ok_or(LabError::Locked)?
            .tab(id)
            .ok_or(LabError::Changed)?;
        if current.url.revision != prior {
            return Err(LabError::Changed);
        }
        let next = if current.url.value == url {
            prior
        } else {
            self.client
                .edit(Command::Navigate {
                    id,
                    prior,
                    url: url.clone(),
                })
                .map_err(|error| {
                    // A peer may win after the snapshot check, before the writer
                    // takes the lock. Classify that here, while the reason is known.
                    if error.is::<mellow_model::Conflict>() {
                        LabError::Changed
                    } else {
                        LabError::Save
                    }
                })?
        };
        Ok(Visit {
            id: tab,
            navigation_id: next.to_string(),
            url,
        })
    }

    pub fn describe(&self, tab: String, expected: String, title: String) -> Result<bool, LabError> {
        let id = tab.parse().map_err(|_| LabError::Tab)?;
        let navigation = expected.parse().map_err(|_| LabError::Changed)?;
        let snap = self.visible_snapshot();
        let model = snap.model.as_ref().ok_or(LabError::Locked)?;
        let Some(current) = model.tab(id) else {
            return Ok(false);
        };
        let title = clean_title(&title);
        if current.url.revision != navigation
            || current.renamed
            || title.is_empty()
            || model.label(id) == Some(&title)
        {
            return Ok(false);
        }
        self.client
            .edit(Command::DocumentTitle {
                id,
                navigation,
                title,
            })
            .map_err(|_| LabError::Save)?;
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Action;

    #[test]
    fn prepared_new_tab_returns_the_durable_visit_in_the_submitted_space() {
        let dir = tempfile::tempdir().unwrap();
        let s = Arc::new(Session::desktop(dir.path(), None).unwrap());
        let work = s.create_space("Work".into()).unwrap();
        let pending = s.client.snapshot().pending;
        let prepared = s
            .prepare_ordinary_new_tab(work.clone(), "https://STUDY.test:443".into())
            .unwrap();
        assert_eq!(s.client.snapshot().pending, pending);
        assert!(s.workspace(work.clone()).rows.is_empty());

        s.perform(Action::SpaceEngine, work.clone(), "Gecko".into())
            .unwrap();
        let first = s
            .open_url(work.clone(), "https://first.test/".into())
            .unwrap();
        let pending = s.client.snapshot().pending;
        let saved = std::thread::spawn(move || prepared.save())
            .join()
            .unwrap()
            .unwrap();
        assert_eq!(s.client.snapshot().pending, pending + 1);
        assert_eq!(saved.url, "https://study.test/");
        assert!(s.sidebar().rows.is_empty());
        drop(s);

        let reopened = Session::desktop(dir.path(), None).unwrap();
        let rows = reopened.workspace(work).rows;
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].id, first.id);
        let row = &rows[1];
        assert_eq!(row.id, saved.id);
        assert_eq!(row.navigation_id, saved.navigation_id);
        assert_eq!(row.url, saved.url);
        assert_eq!(row.title, "study.test");
        assert_eq!(row.depth, 0);
        assert_eq!(row.tab_engine, "Inherit");
        assert_eq!(row.requested, "Gecko");
    }

    #[test]
    fn a_queued_new_tab_cannot_fall_back_to_home_after_space_deletion() {
        let dir = tempfile::tempdir().unwrap();
        let s = Arc::new(Session::desktop(dir.path(), None).unwrap());
        let space = s.create_space("Work".into()).unwrap();
        let prepare = |url: &str| s.prepare_ordinary_new_tab(space.clone(), url.into());
        assert!(matches!(prepare("file:///notes"), Err(LabError::Address)));
        let queued = prepare("https://study.test/").unwrap();
        s.remove_space(space.clone()).unwrap();
        let pending = s.client.snapshot().pending;
        assert!(matches!(
            prepare("https://study.test/"),
            Err(LabError::Space)
        ));
        assert!(matches!(queued.save(), Err(LabError::Space)));
        assert_eq!(s.client.snapshot().pending, pending);
        assert!(s.sidebar().rows.is_empty());
    }

    #[test]
    fn prepared_new_tabs_are_bound_to_one_unlocked_ordinary_session() {
        let dir = tempfile::tempdir().unwrap();
        let s = Arc::new(Session::desktop(dir.path(), None).unwrap());
        let prepare = |session: &Arc<Session>| {
            session.prepare_ordinary_new_tab(String::new(), "https://study.test/".into())
        };
        let child = s.create_isolated("Private".into()).unwrap();
        assert!(matches!(prepare(&child), Err(LabError::Locked)));
        child
            .open_url(String::new(), "https://private.test/".into())
            .unwrap();
        drop(child);
        let stale = prepare(&s).unwrap();
        s.lock().unwrap();
        assert!(matches!(prepare(&s), Err(LabError::Locked)));
        s.unlock().unwrap();
        assert!(stale.save().is_err());
        let retired = prepare(&s).unwrap();
        drop(s);
        let reopened = Session::desktop(dir.path(), None).unwrap();
        assert!(retired.save().is_err());
        assert!(reopened.sidebar().rows.is_empty());
    }

    #[test]
    fn a_switch_checks_the_current_preference_for_the_same_visit() {
        let dir = tempfile::tempdir().unwrap();
        let s = Session::desktop(dir.path(), None).unwrap();
        let visit = s
            .open_url("".into(), "https://example.test/lake".into())
            .unwrap();
        let requested = || s.engine_for_visit(visit.id.clone(), visit.navigation_id.clone());
        assert_eq!(requested().as_deref(), Some("Inherit"));
        s.perform(Action::GlobalEngine, "".into(), "Gecko".into())
            .unwrap();
        assert_eq!(requested().as_deref(), Some("Gecko"));
        s.perform(Action::SpaceEngine, s.sidebar().space_id, "Chromium".into())
            .unwrap();
        assert_eq!(requested().as_deref(), Some("Chromium"));
        s.perform(Action::TabEngine, visit.id.clone(), "WebKit".into())
            .unwrap();
        assert_eq!(requested().as_deref(), Some("WebKit"));
        let next = s
            .navigate(
                visit.id.clone(),
                visit.navigation_id.clone(),
                "https://example.test/pier".into(),
            )
            .unwrap();
        assert!(requested().is_none());
        s.lock().unwrap();
        assert!(s.engine_for_visit(next.id, next.navigation_id).is_none());
    }

    #[test]
    fn saved_engine_override_survives_restart_and_a_move_to_another_space() {
        let dir = tempfile::tempdir().unwrap();
        let s = Session::desktop(dir.path(), None).unwrap();
        let home = s.sidebar().space_id;
        let other = s.create_space("Other".into()).unwrap();
        s.perform(Action::GlobalEngine, "".into(), "Gecko".into())
            .unwrap();
        s.perform(Action::SpaceEngine, home.clone(), "Chromium".into())
            .unwrap();
        s.perform(Action::SpaceEngine, other.clone(), "Gecko".into())
            .unwrap();
        let visit = s.open_url(home, "https://example.test/".into()).unwrap();
        s.perform(Action::TabEngine, visit.id.clone(), "WebKit".into())
            .unwrap();
        s.checkpoint().unwrap();
        drop(s);

        let s = Session::desktop(dir.path(), None).unwrap();
        let requested = || s.engine_for_visit(visit.id.clone(), visit.navigation_id.clone());
        assert_eq!(requested().as_deref(), Some("WebKit"));
        s.relocate(visit.id.clone(), crate::DropTarget::Space, other)
            .unwrap();
        assert_eq!(requested().as_deref(), Some("WebKit"));
        s.perform(Action::TabEngine, visit.id.clone(), "Inherit".into())
            .unwrap();
        assert_eq!(requested().as_deref(), Some("Gecko"));
    }

    #[test]
    fn page_links_are_new_neighbours_with_one_explicit_engine_choice() {
        let dir = tempfile::tempdir().unwrap();
        let s = Session::desktop(dir.path(), None).unwrap();
        let folder = s
            .perform(Action::NewFolder, "".into(), "Trails".into())
            .unwrap();
        let open = |name: &str| {
            s.open_in_folder(
                "".into(),
                folder.clone(),
                format!("https://example.test/{name}"),
            )
            .unwrap()
        };
        let a = open("lake");
        let b = open("ridge");
        let before = s.client.snapshot().pending;
        let linked = s
            .open_page_link(
                "".into(),
                a.id.clone(),
                a.navigation_id.clone(),
                "https://other.test/map#bridge".into(),
                "Gecko".into(),
            )
            .unwrap();
        let after = s.sidebar();
        assert_eq!(s.client.snapshot().pending, before + 1);
        assert_eq!(
            after.rows.iter().map(|r| &r.id).collect::<Vec<_>>(),
            [&folder, &a.id, &linked.id, &b.id]
        );
        assert_eq!(after.rows[1].tab_engine, "Inherit");
        assert_eq!(after.rows[2].tab_engine, "Gecko");
        assert_eq!(after.rows[2].navigation_id, linked.navigation_id);
        assert_eq!(after.rows[2].url, "https://other.test/map#bridge");
        assert_eq!(after.rows[2].depth, 1);
        s.relocate(a.id.clone(), crate::DropTarget::Essentials, String::new())
            .unwrap();
        let space = s.create_space("Other".into()).unwrap();
        let child = s
            .open_page_link(
                space.clone(),
                a.id,
                a.navigation_id,
                "https://other.test/".into(),
                "Inherit".into(),
            )
            .unwrap();
        let other = s.workspace(space);
        assert_eq!(other.essentials.len(), 1);
        assert_eq!(other.rows.len(), 1);
        assert_eq!(other.rows[0].id, child.id);
        assert_eq!(other.rows[0].tab_engine, "Inherit");
    }

    #[test]
    fn page_links_stay_in_the_engine_of_their_page() {
        let dir = tempfile::tempdir().unwrap();
        let s = Session::desktop(dir.path(), None).unwrap();
        let open = || s.open_url("".into(), "https://a.test/".into()).unwrap();
        let follow = |from: &Visit, space: &str, engine: &str| {
            let link = s
                .open_page_link(
                    space.into(),
                    from.id.clone(),
                    from.navigation_id.clone(),
                    "https://b.test/".into(),
                    engine.into(),
                )
                .unwrap();
            let side = s.workspace(space.into());
            let row = side.rows.iter().find(|r| r.id == link.id).unwrap();
            (link, row.tab_engine.clone(), row.requested.clone())
        };
        let set = |action, id: &str, engine: &str| {
            s.perform(action, id.into(), engine.into()).unwrap();
        };
        let plain = open();
        let other = open();
        set(Action::TabEngine, &other.id, "Gecko");
        assert_eq!(follow(&plain, "", "Inherit").1, "Inherit");
        let (child, pinned, _) = follow(&other, "", "Inherit");
        assert_eq!(pinned, "Gecko");
        // A link from the new tab stays there too. An explicit choice wins.
        assert_eq!(follow(&child, "", "Inherit").1, "Gecko");
        assert_eq!(follow(&other, "", "WebKit").1, "WebKit");
        // The button for a new tab still follows the defaults.
        let fresh = open().id;
        let side = s.sidebar();
        let row = side.rows.iter().find(|r| r.id == fresh).unwrap();
        assert_eq!(row.tab_engine, "Inherit");

        // A tab that names the default needs no copy. It moves with the default.
        set(Action::GlobalEngine, "", "Gecko");
        assert_eq!(follow(&other, "", "Inherit").1, "Inherit");
        set(Action::SpaceEngine, "", "Chromium");
        assert_eq!(follow(&other, "", "Inherit").1, "Gecko");
        let (_, pinned, requested) = follow(&plain, "", "Inherit");
        assert_eq!(
            (pinned.as_str(), requested.as_str()),
            ("Inherit", "Chromium")
        );

        // An Essential ignores the engine of the Space its link opens in.
        s.relocate(plain.id.clone(), crate::DropTarget::Essentials, "".into())
            .unwrap();
        assert_eq!(follow(&plain, "", "Inherit").1, "Gecko");
        let away = s.create_space("Away".into()).unwrap();
        assert_eq!(follow(&plain, &away, "Inherit").1, "Inherit");
        set(Action::SpaceEngine, &away, "WebKit");
        assert_eq!(follow(&plain, &away, "Inherit").1, "Gecko");
    }

    #[test]
    fn page_links_refuse_stale_menus_and_non_web_targets() {
        let dir = tempfile::tempdir().unwrap();
        let s = Session::desktop(dir.path(), None).unwrap();
        let a = s.open_url("".into(), "https://a.test/".into()).unwrap();
        let follow = |url: &str, engine: &str| {
            s.open_page_link(
                "".into(),
                a.id.clone(),
                a.navigation_id.clone(),
                url.into(),
                engine.into(),
            )
        };
        let target = "https://b.test/";
        for bad in [
            "query",
            "file:///tmp/test",
            "javascript:void(0)",
            "https://user@site.test/",
            "https://a.test/#mellow-link-v1:key",
        ] {
            assert!(matches!(follow(bad, "Inherit"), Err(LabError::Address)));
        }
        assert!(matches!(follow(target, "Unknown"), Err(LabError::Tab)));
        let away = s.create_space("Away".into()).unwrap();
        s.relocate(a.id.clone(), crate::DropTarget::Space, away.clone())
            .unwrap();
        assert!(matches!(follow(target, "Chromium"), Err(LabError::Changed)));
        s.relocate(a.id.clone(), crate::DropTarget::Space, HOME.to_string())
            .unwrap();
        s.navigate(a.id.clone(), a.navigation_id.clone(), target.into())
            .unwrap();
        assert!(matches!(follow(target, "Gecko"), Err(LabError::Changed)));
        s.close_tab(a.id.clone()).unwrap();
        assert!(matches!(follow(target, "Inherit"), Err(LabError::Changed)));
        assert!(s.sidebar().rows.is_empty() && s.workspace(away).rows.is_empty());
    }

    #[test]
    fn keeping_a_url_never_transits_another_space() {
        let dir = tempfile::tempdir().unwrap();
        let s = Session::desktop(dir.path(), None).unwrap();
        let space = s.create_space("Reading".into()).unwrap();
        let folder = s
            .perform(Action::NewFolder, space.clone(), "Later".into())
            .unwrap();
        let url = "https://example.test/note".to_owned();
        assert!(
            s.open_in_folder("".into(), folder.clone(), url.clone())
                .is_err()
        );
        assert!(
            s.open_in_folder(space.clone(), folder.clone(), "file:///etc/hosts".into())
                .is_err()
        );
        let tab = s
            .open_in_folder(space.clone(), folder.clone(), url.clone())
            .unwrap();
        assert!(
            s.open_in_folder(space.clone(), tab.id.clone(), url)
                .is_err()
        );
        let rows = s.workspace(space).rows;
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[1].parent_id, folder);
        assert_eq!(rows[1].id, tab.id);
        assert_eq!(rows[1].url, tab.url);
        assert_eq!(rows[1].title, "example.test");
        assert!(s.sidebar().rows.is_empty());
        assert!(s.recent().is_empty());
    }

    #[test]
    fn only_a_live_main_frame_can_advance_the_tab() {
        let dir = tempfile::tempdir().unwrap();
        let s = Session::desktop(dir.path(), None).unwrap();
        for bad in [
            "about:blank",
            "javascript:alert(1)",
            "ordinary search terms",
            "https://user:pass@site.test/",
        ] {
            assert!(s.open_url("".into(), bad.into()).is_err());
        }
        let start = s
            .open_url("".into(), "https://example.test".into())
            .unwrap();
        let id = &start.id;
        let first = &start.navigation_id;
        assert_eq!(s.sidebar().rows[0].host, "example.test");
        assert_eq!(s.current_visit(id.clone()).unwrap().navigation_id, *first);
        s.lock().unwrap();
        assert!(s.current_visit(id.clone()).is_none());
        s.unlock().unwrap();
        let before = s.revision();
        assert_eq!(
            &s.navigate(id.clone(), first.clone(), start.url)
                .unwrap()
                .navigation_id,
            first
        );
        assert_eq!(s.revision(), before);
        let second = s
            .navigate(id.clone(), first.clone(), "https://example.test/new".into())
            .unwrap()
            .navigation_id;
        assert!(
            s.navigate(id.clone(), first.clone(), "https://late.test".into())
                .is_err()
        );
        assert!(
            !s.describe(id.clone(), first.clone(), "Old title".into())
                .unwrap()
        );
        assert!(
            s.describe(id.clone(), second.clone(), "Today\u{202e}\n ".into())
                .unwrap()
        );
        assert_eq!(s.sidebar().rows[0].title, "Today");
        assert_eq!(s.current_visit(id.clone()).unwrap().navigation_id, second);
        assert!(
            !s.describe(id.clone(), second.clone(), "Today".into())
                .unwrap()
        );
        assert!(
            s.describe(id.clone(), second.clone(), "🌛".repeat(900))
                .unwrap()
        );
        assert!(s.sidebar().rows[0].title.len() <= 768);
        s.perform(Action::Rename, id.clone(), "Mine".into())
            .unwrap();
        assert!(
            !s.describe(id.clone(), second.clone(), "Override".into())
                .unwrap()
        );
        s.checkpoint().unwrap();
        s.lock().unwrap();
        let view = s.sidebar();
        assert!(
            view.rows.is_empty()
                && view.spaces.is_empty()
                && view.essentials.is_empty()
                && view.space_name.is_empty()
        );
        assert!(
            s.open_url("".into(), "https://example.test".into())
                .is_err()
        );
        s.unlock().unwrap();
        drop(s);
        let s = Session::desktop(dir.path(), None).unwrap();
        let row = s.sidebar().rows.remove(0);
        assert_eq!(row.navigation_id, second);
        assert_eq!(row.url, "https://example.test/new");
        assert!(row.renamed);
        assert_eq!(row.title, "Mine");
        s.perform(Action::Close, id.clone(), "".into()).unwrap();
        assert!(
            s.navigate(id.clone(), second.clone(), "https://example.test/".into())
                .is_err()
        );
        assert!(!s.describe(id.clone(), second, "Too late".into()).unwrap());
    }
}
