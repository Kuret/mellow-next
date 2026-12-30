use crate::{LabError, Session, Visit, navigation::space_id};
use anyhow::Context;
use mellow_model::{Command, HOME, Id, Model, Pane, Parent, Placement};
use mellow_sync::recovery::{CLOSED, ClosedTab};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

const PREFS: u32 = 1;
const HISTORY: u32 = 2;
// The renderer choice belongs to the desktop profile. It is not part of
// the portable preferences record used by Kotlin and Swift.
const ACCELERATION: u32 = 44;

#[derive(Clone, Debug, Serialize, Deserialize, uniffi::Record)]
#[serde(default)]
pub struct Preferences {
    pub appearance: String,
    pub search: String,
    pub right_side: bool,
    pub sidebar_width: u16,
    pub compact: bool,
    pub remember_history: bool,
    pub wallpaper: bool,
    pub space_id: String,
    pub selected_tab: String,
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            appearance: "System".into(),
            search: "DuckDuckGo".into(),
            right_side: false,
            sidebar_width: 232,
            compact: false,
            remember_history: true,
            wallpaper: true,
            space_id: String::new(),
            selected_tab: String::new(),
        }
    }
}

impl Preferences {
    fn normalized(mut self) -> Self {
        self.sidebar_width = self.sidebar_width.clamp(210, 400);
        if !matches!(
            self.appearance.as_str(),
            "System" | "Mist" | "Dusk" | "Graphite" | "Rose"
        ) {
            self.appearance = "System".into()
        }
        if !mellow_address::SEARCH_ENGINES.contains(&self.search.as_str()) {
            self.search = "DuckDuckGo".into()
        }
        if self.space_id.parse::<Id>().is_err() {
            self.space_id.clear()
        }
        if self.selected_tab.parse::<Id>().is_err() {
            self.selected_tab.clear()
        }
        self
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, uniffi::Record)]
pub struct Recent {
    pub title: String,
    pub url: String,
    pub host: String,
}

#[derive(Clone, Debug, Eq, PartialEq, uniffi::Record)]
pub struct SavedTab {
    pub token: String,
    pub title: String,
    pub url: String,
    pub host: String,
    pub offline: bool,
}

fn available_in(tab: &ClosedTab, space: Id, model: &Model) -> bool {
    model.spaces.contains_key(&space)
        && (tab.at.space == space
            || tab.at.parent == Parent::Essentials
            || (space == HOME && !model.spaces.contains_key(&tab.at.space)))
}

impl Session {
    pub fn acceleration_preference(&self) -> bool {
        !self.is_isolated()
            && self.require_unlocked().is_ok()
            && self.client.read_local(ACCELERATION).unwrap_or(false)
    }

    pub fn save_acceleration_preference(&self, enabled: bool) -> Result<(), LabError> {
        self.require_unlocked()?;
        if self.is_isolated() {
            return Err(LabError::Save);
        }
        self.client
            .replace_local(ACCELERATION, &enabled)
            .map_err(|_| LabError::Save)
    }

    pub(super) fn write_preferences(&self, prefs: Preferences) -> Result<(), LabError> {
        self.client
            .update_local(PREFS, |old| *old = prefs.normalized())
            .map_err(|_| LabError::Save)
    }

    /// Compare the address revision under the database writer lock, in
    /// the same transaction that saves the undo record and removes the tab.
    pub(super) fn close_at(&self, tab: String, revision: Option<Id>) -> Result<(), LabError> {
        self.require_unlocked()?;
        let id = tab.parse().map_err(|_| LabError::Tab)?;
        self.client
            .edit_with(CLOSED, |m, list: &mut Vec<ClosedTab>| {
                let tab = m.tab(id).context("This tab is gone.")?;
                anyhow::ensure!(
                    revision.is_none_or(|expected| expected == tab.url.revision),
                    "The address changed."
                );
                ClosedTab::retain_unrestored(m, list);
                ClosedTab::from_model(m, id)
                    .context("This tab is missing.")?
                    .seated(m)
                    .push(list);
                Ok(Command::close(id))
            })
            .map_err(|_| LabError::Save)?;
        Ok(())
    }
}

#[uniffi::export]
impl Session {
    pub fn preferences(&self) -> Preferences {
        if self.require_unlocked().is_err() {
            return Preferences::default();
        }
        self.client
            .read_local::<Preferences>(PREFS)
            .unwrap_or_default()
            .normalized()
    }

    pub fn save_preferences(&self, prefs: Preferences) -> Result<(), LabError> {
        self.require_unlocked()?;
        self.write_preferences(prefs)
    }

    /// The caller records a visit on this device only after the engine has committed it.
    pub fn remember_visit(&self, tab: String, expected: String) -> Result<(), LabError> {
        let id = tab.parse().map_err(|_| LabError::Tab)?;
        let revision: Id = expected.parse().map_err(|_| LabError::Changed)?;
        let snap = self.visible_snapshot();
        let m = snap.model.as_ref().ok_or(LabError::Locked)?;
        let Some(t) = m.tab(id) else { return Ok(()) };
        if t.url.revision != revision || !self.preferences().remember_history {
            return Ok(());
        }
        let entry = mellow_address::page(&t.url.value).ok_or(LabError::Address)?;
        let title = m.label(id).unwrap_or(&entry.host).to_owned();
        self.client
            .update_local(HISTORY, |history: &mut Vec<Recent>| {
                history.retain(|e| e.url != entry.url);
                history.insert(
                    0,
                    Recent {
                        title,
                        url: entry.url,
                        host: entry.host,
                    },
                );
                history.truncate(250);
            })
            .map_err(|_| LabError::Save)
    }

    pub fn recent(&self) -> Vec<Recent> {
        if self.require_unlocked().is_err() {
            return Vec::new();
        }
        self.client.read_local(HISTORY).unwrap_or_default()
    }

    pub fn clear_history(&self) -> Result<(), LabError> {
        self.require_unlocked()?;
        self.client
            .forget_local(HISTORY..=crate::icons::LAST_SLOT)
            .map_err(|_| LabError::Save)
    }

    /// A locally closed tab retains its placement, name and override. The
    /// close and the undo information either both make it to disk or neither does.
    pub fn close_tab(&self, tab: String) -> Result<(), LabError> {
        self.close_at(tab, None)
    }

    /// Entries are scoped to one encrypted stream. A token selected in a
    /// menu must not resolve to a different address when the list changes.
    pub fn saved_tabs(&self, space: String) -> Vec<SavedTab> {
        let (Ok(space), Some(model)) = (space_id(&space), self.visible_snapshot().model.clone())
        else {
            return vec![];
        };
        let mut saved = self
            .client
            .read_local::<Vec<ClosedTab>>(CLOSED)
            .unwrap_or_default();
        ClosedTab::retain_unrestored(&model, &mut saved);
        saved
            .into_iter()
            .filter(|tab| available_in(tab, space, &model))
            .filter_map(|tab| {
                let address = mellow_address::page(&tab.url)?;
                Some(SavedTab {
                    token: tab.token?.to_string(),
                    title: tab.title,
                    url: address.url,
                    host: address.host,
                    offline: tab.displaced,
                })
            })
            .collect()
    }

    pub fn restore_tab(&self, space: String, token: String) -> Result<Visit, LabError> {
        let token = token.parse().map_err(|_| LabError::Changed)?;
        self.restore_saved(space_id(&space)?, Some(token))
    }

    pub fn reopen(&self, space: String) -> Result<Visit, LabError> {
        self.restore_saved(space_id(&space)?, None)
    }
}

/// A split is safe to restore only when every pane belongs to this undo.
/// Never take back a tab a user has already restored separately.
fn rebind_split(tree: &mut Pane, fresh: &BTreeMap<Id, Id>) -> Option<Id> {
    // Use the restored tab IDs to name this new tree. Concurrent undos
    // have different operation revisions but agree on every pane and
    // divider. Closing these tabs again yields a wholly new set of IDs.
    match tree {
        Pane::Tab { pane, tab } => {
            *tab = *fresh.get(tab)?;
            *pane = Id::new_v5(tab, b"restored-pane-v1");
            Some(*pane)
        }
        Pane::Split {
            divider,
            first,
            second,
            ..
        } => {
            let left = rebind_split(first, fresh)?;
            let right = rebind_split(second, fresh)?;
            *divider = Id::new_v5(&left, right.as_bytes());
            Some(*divider)
        }
    }
}

/// Resolve a closed neighbor through its siblings. Replacing an individual
/// tab from a group rewrites its neighbors' anchors for the next undo.
fn restore_group(
    model: &Model,
    list: &mut Vec<ClosedTab>,
    space: Id,
    token: Option<Id>,
) -> Result<Vec<Command>, LabError> {
    ClosedTab::retain_unrestored(model, list);
    let first = list
        .iter()
        .position(|tab| {
            available_in(tab, space, model)
                && match token {
                    Some(id) => tab.token == Some(id),
                    None => !tab.displaced,
                }
        })
        .ok_or(if token.is_some() {
            LabError::Changed
        } else {
            LabError::NoClosed
        })?;
    let group = list[first].group;
    let mut before = BTreeMap::new();
    let mut after = BTreeMap::new();
    if group.is_some() {
        for entry in list.iter().rev().filter(|v| v.group == group) {
            if let Some(old) = entry.original {
                let next = entry.at.before;
                before.insert(
                    old,
                    next.and_then(|id| before.get(&id).copied()).unwrap_or(next),
                );
            }
        }
    }
    let mut commands = Vec::new();
    let mut fresh = BTreeMap::new();
    let mut splits = Vec::new();
    let mut remain = Vec::new();
    for (index, entry) in list.drain(..).enumerate() {
        let member = group.is_some() && group == entry.group;
        let chosen =
            index == first || (token.is_none() && member && available_in(&entry, space, model));
        let mut at = entry.at;
        if member && let Some(old) = entry.original {
            at.before = before[&old];
            at.after = at
                .after
                .and_then(|id| after.get(&id).copied())
                .unwrap_or(at.after);
            after.insert(old, at.after);
        }
        if !chosen {
            remain.push(entry);
            continue;
        }
        let id = entry.restored_id().unwrap_or_else(Id::new_v4);
        let mut seat = None;
        if !model.spaces.contains_key(&at.space)
            || matches!(at.parent, Parent::Folder(folder) if model.space_of(folder) != Some(space))
        {
            at = Placement::end(space);
        } else if token.is_none() && group.is_none() {
            // Only the plain undo of one close returns to its pane. A choice
            // from History and a tab that lost its place open as tabs.
            seat = entry.reseat(model, id);
        }
        if let Some(old) = entry.original {
            fresh.insert(old, id);
            if member {
                after.insert(old, Some(id));
            }
        }
        if member
            && token.is_none()
            && let Some(tree) = entry.split
        {
            splits.push((at.space, tree));
        }
        commands.push(Command::Reopen {
            id,
            at,
            url: entry.url,
            title: entry.title,
            engine: entry.engine,
            renamed: entry.renamed,
        });
        // A layout the model would refuse must never stop the tab itself.
        if let Some(layout) = seat {
            let mut trial = model.clone();
            if [&commands[commands.len() - 1], &layout]
                .into_iter()
                .all(|command| trial.apply(Id::new_v4(), command).is_ok())
            {
                commands.push(layout);
            }
        }
    }
    ClosedTab::update_neighbors(&mut remain, &fresh);
    for (space, mut tree) in splits {
        if let Some(root) = rebind_split(&mut tree, &fresh) {
            commands.push(Command::Grid {
                id: Id::new_v5(&root, b"restored-grid-v1"),
                space,
                prior: None,
                tree: Some(tree),
            });
        }
    }
    *list = remain;
    Ok(commands)
}

impl Session {
    /// Each reopened tab gets a fresh ID. Only the last one is selected.
    fn restore_saved(&self, space: Id, token: Option<Id>) -> Result<Visit, LabError> {
        self.require_unlocked()?;
        let mut focus = None;
        let committed = self
            .client
            .edit_list_with(CLOSED, |model, list| {
                let commands = restore_group(model, list, space, token)?;
                focus = commands.iter().rev().find_map(|command| match command {
                    Command::Reopen { id, .. } => Some(*id),
                    _ => None,
                });
                Ok(commands)
            })
            .map_err(|e| e.downcast().unwrap_or(LabError::Save))?;
        let id = focus.ok_or(LabError::NoClosed)?;
        let tab = committed.tab(id).ok_or(LabError::Tab)?;
        Ok(Visit {
            id: id.to_string(),
            navigation_id: tab.url.revision.to_string(),
            url: tab.url.value.clone(),
        })
    }
}

#[cfg(test)]
mod seat_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Action;
    #[test]
    fn undo_here_reopens_the_last_local_address_after_an_offline_peer_close() {
        use crate::peers::{paired, wait_for};
        let dir = tempfile::tempdir().unwrap();
        let (_service, task, desk, phone) = paired(dir.path());
        let initial = desk
            .open_url(String::new(), "https://sample.test/old".into())
            .unwrap();
        wait_for("the phone to see the old address", || {
            phone.current_visit(initial.id.clone()).is_some()
        });
        phone.set_online(false);
        wait_for("the phone to disconnect", || !phone.sidebar().connected);
        phone.close_tab(initial.id.clone()).unwrap();
        let mut prefs = desk.preferences();
        prefs.remember_history = false;
        desk.save_preferences(prefs).unwrap();
        let next = desk
            .navigate(
                initial.id.clone(),
                initial.navigation_id,
                "https://sample.test/new".into(),
            )
            .unwrap();
        desk.perform(Action::Rename, next.id.clone(), "Notes".into())
            .unwrap();
        desk.perform(Action::TabEngine, next.id.clone(), "Gecko".into())
            .unwrap();
        wait_for("the newer edits to reach the server first", || {
            desk.sidebar().pending == 0
        });
        phone.set_online(true);
        wait_for("the old close to win", || {
            desk.sidebar().rows.is_empty() && phone.sidebar().pending == 0
        });
        assert!(desk.recent().is_empty() && phone.recent().is_empty());
        desk.lock().unwrap();
        assert!(desk.reopen(String::new()).is_err());
        desk.unlock().unwrap();
        let restored = desk.reopen(String::new()).unwrap();
        assert_ne!(restored.id, initial.id);
        assert_eq!(restored.url, next.url);
        assert!(desk.reopen(String::new()).is_err());
        wait_for("only the new ID to sync", || {
            phone.current_visit(restored.id.clone()).is_some()
        });
        let row = &phone.sidebar().rows[0];
        assert_eq!(row.title, "Notes");
        assert_eq!(row.tab_engine, "Gecko");
        assert!(phone.current_visit(initial.id.clone()).is_none());
        assert_eq!(phone.reopen(String::new()).unwrap().url, initial.url);
        assert!(phone.reopen(String::new()).is_err());
        task.abort();
    }

    #[test]
    fn an_isolated_peer_close_only_leaves_undo_inside_that_partition() {
        use crate::peers::{paired, wait_for};
        let dir = tempfile::tempdir().unwrap();
        let (_service, task, desk, phone) = paired(dir.path());
        let origin = desk.create_isolated("Office".into()).unwrap();
        wait_for("the directory", || phone.isolated_spaces().len() == 1);
        let other = phone.open_isolated(origin.isolated_id().unwrap()).unwrap();
        let visit = origin
            .open_url(String::new(), "https://work-only.test/private".into())
            .unwrap();
        wait_for("the isolated tab", || {
            other.current_visit(visit.id.clone()).is_some()
        });
        other.close_tab(visit.id.clone()).unwrap();
        wait_for("the isolated close", || origin.sidebar().rows.is_empty());
        assert!(desk.reopen(String::new()).is_err());
        assert!(phone.reopen(String::new()).is_err());
        let restored = origin.reopen(String::new()).unwrap();
        assert_eq!(restored.url, visit.url);
        assert_ne!(restored.id, visit.id);
        wait_for("the reopened tab", || {
            other.current_visit(restored.id.clone()).is_some()
        });
        assert!(desk.sidebar().rows.is_empty() && phone.sidebar().rows.is_empty());
        task.abort();
    }

    #[test]
    fn offline_recovery_is_explicit_local_and_survives_reconnection() {
        use crate::peers::{paired, wait_for};
        let dir = tempfile::tempdir().unwrap();
        let (_service, task, desk, phone) = paired(dir.path());
        let tab = phone
            .open_url(String::new(), "https://sample.test/home".into())
            .unwrap();
        wait_for("the first address", || {
            desk.current_visit(tab.id.clone()).is_some()
        });
        desk.set_online(false);
        wait_for("offline", || !desk.sidebar().connected);
        let mut settings = desk.preferences();
        settings.remember_history = false;
        desk.save_preferences(settings).unwrap();
        let change = |session: &Session, visit: &Visit, path: &str| {
            session
                .navigate(
                    visit.id.clone(),
                    visit.navigation_id.clone(),
                    format!("https://sample.test/{path}"),
                )
                .unwrap()
        };
        let latest = change(&desk, &change(&desk, &tab, "first"), "draft");
        let mut local = crate::document::Document::new(latest.clone(), "Draft".into());
        local.committed(&desk, latest.url.clone(), true);
        let winner = change(&phone, &tab, "on-phone");
        wait_for("online navigation", || phone.sidebar().pending == 0);
        desk.set_online(true);
        wait_for("the two stale revisions", || {
            desk.sidebar().pending == 0
                && desk
                    .current_visit(tab.id.clone())
                    .is_some_and(|v| v.url == winner.url)
        });
        assert_eq!(local.reconcile(&desk), crate::document::Change::Retire);
        assert!(local.was_replaced() && !local.should_follow());
        assert!(desk.reopen(String::new()).is_err());
        assert!(desk.recent().is_empty() && phone.saved_tabs(String::new()).is_empty());
        let saved = desk.saved_tabs(String::new());
        assert_eq!(saved.len(), 1);
        assert!(saved[0].offline);
        assert_eq!(saved[0].url, latest.url);
        let key = saved[0].token.clone();
        desk.lock().unwrap();
        assert!(desk.saved_tabs(String::new()).is_empty());
        assert!(desk.restore_tab(String::new(), key.clone()).is_err());
        desk.unlock().unwrap();
        let fresh = desk.restore_tab(String::new(), key.clone()).unwrap();
        assert_eq!(fresh.url, latest.url);
        assert_ne!(fresh.id, tab.id);
        assert!(desk.restore_tab(String::new(), key).is_err());
        assert!(desk.saved_tabs(String::new()).is_empty());
        wait_for("a deliberate restore", || {
            phone
                .current_visit(fresh.id.clone())
                .is_some_and(|v| v.url == latest.url)
        });
        assert_eq!(phone.current_visit(tab.id).unwrap().url, winner.url);
        task.abort();
    }

    #[test]
    fn selecting_an_older_entry_cannot_reopen_a_different_tab() {
        let d = tempfile::tempdir().unwrap();
        let s = Session::desktop(d.path(), None).unwrap();
        let space = s.create_space("Camp".into()).unwrap();
        let closed = |path: &str| {
            let v = s
                .open_url(space.clone(), format!("https://camp.test/{path}"))
                .unwrap();
            s.close_tab(v.id.clone()).unwrap();
            v
        };
        let old = closed("old");
        let saved = s.saved_tabs(space.clone()).remove(0);
        assert!(!saved.offline);
        let new = closed("new");
        assert!(s.saved_tabs(String::new()).is_empty());
        assert!(s.restore_tab(String::new(), saved.token.clone()).is_err());
        assert_eq!(
            s.restore_tab(space.clone(), saved.token.clone())
                .unwrap()
                .url,
            old.url
        );
        assert!(s.restore_tab(space.clone(), saved.token).is_err());
        assert_eq!(s.reopen(space.clone()).unwrap().url, new.url);
        for row in s.workspace(space.clone()).rows {
            s.close_tab(row.id).unwrap();
        }
        s.remove_space(space).unwrap();
        let saved = s.saved_tabs(String::new());
        assert_eq!(saved.len(), 2);
        let v = s
            .restore_tab(String::new(), saved[0].token.clone())
            .unwrap();
        assert_eq!(v.url, saved[0].url);
        s.clear_history().unwrap();
        assert!(
            s.restore_tab(String::new(), saved[1].token.clone())
                .is_err()
        );
        assert!(s.saved_tabs(String::new()).is_empty());
    }

    #[test]
    fn closing_a_stale_revision_cannot_discard_a_new_address() {
        let d = tempfile::tempdir().unwrap();
        let s = Session::desktop(d.path(), None).unwrap();
        let a = s
            .open_url(String::new(), "https://example.test/one".into())
            .unwrap();
        let old = a.navigation_id.parse().unwrap();
        let b = s
            .navigate(a.id, a.navigation_id, "https://example.test/two".into())
            .unwrap();
        assert!(s.close_at(b.id.clone(), Some(old)).is_err());
        assert!(s.reopen(String::new()).is_err());
        assert_eq!(s.sidebar().rows[0].url, b.url);
        s.close_at(b.id, Some(b.navigation_id.parse().unwrap()))
            .unwrap();
        assert_eq!(s.reopen(String::new()).unwrap().url, b.url);
    }

    #[test]
    fn page_acceleration_is_local_to_this_desktop_profile() {
        let d = tempfile::tempdir().unwrap();
        let open = || Session::desktop(d.path(), None).unwrap();
        let s = open();
        assert!(!s.acceleration_preference());
        let revision = s.sidebar().sequence;
        s.save_acceleration_preference(true).unwrap();
        assert_eq!(s.sidebar().sequence, revision);
        s.save_preferences(Preferences::default()).unwrap();
        drop(s);
        let s = open();
        assert!(s.acceleration_preference());
        s.lock().unwrap();
        assert!(!s.acceleration_preference());
        assert!(s.save_acceleration_preference(false).is_err());
        s.unlock().unwrap();
        assert!(s.acceleration_preference());
        s.save_acceleration_preference(false).unwrap();
        drop(s);
        assert!(!open().acceleration_preference());
    }

    #[test]
    fn history_and_undo_survive_restart_but_never_show_while_locked() {
        let d = tempfile::tempdir().unwrap();
        let open = || Session::desktop(d.path(), None).unwrap();
        let s = open();
        let empty = String::new();
        let a = s
            .open_url(empty.clone(), "https://example.test/one".into())
            .unwrap();
        s.perform(Action::Rename, a.id.clone(), "Archive".into())
            .unwrap();
        s.perform(Action::TabEngine, a.id.clone(), "Gecko".into())
            .unwrap();
        let b = s
            .open_url(empty.clone(), "https://example.test/two".into())
            .unwrap();
        assert!(s.recent().is_empty());
        for _ in 0..2 {
            s.remember_visit(a.id.clone(), a.navigation_id.clone())
                .unwrap();
        }
        let prefs = Preferences {
            sidebar_width: 0,
            appearance: "Dusk".into(),
            remember_history: false,
            ..Default::default()
        };
        s.save_preferences(prefs).unwrap();
        s.remember_visit(b.id.clone(), b.navigation_id).unwrap();
        assert_eq!(s.recent().len(), 1);
        s.close_tab(a.id.clone()).unwrap();
        drop(s);
        let s = open();
        assert_eq!(s.preferences().sidebar_width, 210);
        assert_eq!(s.preferences().appearance, "Dusk");
        assert_eq!(s.recent()[0].title, "Archive");
        s.lock().unwrap();
        assert!(s.recent().is_empty());
        assert!(s.reopen(empty.clone()).is_err());
        s.unlock().unwrap();
        let fresh = s.reopen(empty.clone()).unwrap();
        assert_ne!(fresh.id, a.id);
        let rows = s.sidebar().rows;
        assert_eq!(rows[0].id, fresh.id);
        assert_eq!(rows[0].tab_engine, "Gecko");
        assert_eq!(rows[0].title, "Archive");
        assert!(rows[0].renamed);
        assert_eq!(rows[1].id, b.id);
        assert!(s.reopen(empty.clone()).is_err());
        s.close_tab(b.id).unwrap();
        s.clear_history().unwrap();
        assert!(s.recent().is_empty());
        assert!(s.reopen(empty).is_err());
    }
}
