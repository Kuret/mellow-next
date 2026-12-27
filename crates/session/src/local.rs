use crate::{LabError, Session, Visit, navigation::space_id};
use anyhow::Context;
use mellow_model::{Command, Engine, Id, Parent, Placement};
use serde::{Deserialize, Serialize};

const PREFS: u32 = 1;
const HISTORY: u32 = 2;
const CLOSED: u32 = 3;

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

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Closed {
    title: String,
    url: String,
    renamed: bool,
    engine: Option<Engine>,
    at: Placement,
}

impl Session {
    /// Compare the address revision under the database writer lock, in
    /// the same transaction that saves the undo record and removes the tab.
    pub(super) fn close_at(&self, tab: String, revision: Option<Id>) -> Result<(), LabError> {
        let id = tab.parse().map_err(|_| LabError::Tab)?;
        self.client
            .edit_with(CLOSED, |m, list: &mut Vec<Closed>| {
                let tab = m.tab(id).context("This tab is gone.")?;
                anyhow::ensure!(
                    revision.is_none_or(|expected| expected == tab.url.revision),
                    "The address changed."
                );
                let parent = m.nodes[&id].parent.value;
                let siblings = m.children(parent);
                let i = siblings
                    .iter()
                    .position(|v| *v == id)
                    .context("This tab is missing.")?;
                let at = Placement {
                    parent,
                    space: m.space_of(id).context("Missing Space.")?,
                    before: siblings.get(i + 1).copied(),
                    after: i.checked_sub(1).map(|p| siblings[p]),
                };
                list.insert(
                    0,
                    Closed {
                        at,
                        engine: tab.engine.value,
                        renamed: tab.renamed,
                        title: m.label(id).unwrap_or_default().to_owned(),
                        url: tab.url.value.clone(),
                    },
                );
                list.truncate(30);
                Ok(Command::Close { id })
            })
            .map_err(|_| LabError::Save)?;
        Ok(())
    }
}

#[uniffi::export]
impl Session {
    pub fn preferences(&self) -> Preferences {
        self.client
            .read_local::<Preferences>(PREFS)
            .unwrap_or_default()
            .normalized()
    }

    pub fn save_preferences(&self, prefs: Preferences) -> Result<(), LabError> {
        self.client
            .update_local(PREFS, |old| *old = prefs.normalized())
            .map_err(|_| LabError::Save)
    }

    /// The caller records a visit on this device only after the engine has committed it.
    pub fn remember_visit(&self, tab: String, expected: String) -> Result<(), LabError> {
        let id = tab.parse().map_err(|_| LabError::Tab)?;
        let revision: Id = expected.parse().map_err(|_| LabError::Changed)?;
        let snap = self.client.snapshot();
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
        self.client.read_local(HISTORY).unwrap_or_default()
    }

    pub fn clear_history(&self) -> Result<(), LabError> {
        self.client
            .forget_local(HISTORY..=crate::icons::LAST_SLOT)
            .map_err(|_| LabError::Save)
    }

    /// A locally closed tab retains its placement, name and override. The
    /// close and the undo information either both make it to disk or neither does.
    pub fn close_tab(&self, tab: String) -> Result<(), LabError> {
        self.close_at(tab, None)
    }

    /// A fresh ID keeps delayed events for the closed tab from modifying its replacement.
    pub fn reopen(&self, space: String) -> Result<Visit, LabError> {
        let space = space_id(&space)?;
        let id = Id::new_v4();
        let mut url = None;
        let op = self.client.edit_with(CLOSED, |m, list: &mut Vec<Closed>| {
            let pos = list
                .iter()
                .position(|c| c.at.space == space || c.at.parent == Parent::Essentials)
                .context("There is no recently closed tab.")?;
            let entry = list.remove(pos);
            let mut at = entry.at;
            if let Parent::Folder(folder) = at.parent
                && m.space_of(folder) != Some(space)
            {
                at = Placement::end(space);
            }
            url = Some(entry.url.clone());
            Ok(Command::Reopen {
                id,
                at,
                url: entry.url,
                title: entry.title,
                engine: entry.engine,
                renamed: entry.renamed,
            })
        });
        let Some(url) = url else {
            return Err(LabError::NoClosed);
        };
        Ok(Visit {
            id: id.to_string(),
            navigation_id: op.map_err(|_| LabError::Save)?.to_string(),
            url,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Action;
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
