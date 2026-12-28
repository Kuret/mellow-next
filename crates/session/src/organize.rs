mod group;
use crate::{LabError, Session, navigation::space_id};
pub use group::TabPick;
pub(crate) use group::ordered_tabs;
use mellow_address::unsafe_text;
use mellow_model::{Command, HOME, Id, Item, Model, Parent, Placement};
use std::collections::BTreeSet;

#[derive(Debug, Copy, Clone, uniffi::Enum)]
pub enum DropTarget {
    Before,
    After,
    Inside,
    Space,
    Essentials,
}

#[derive(Clone, Debug, uniffi::Record)]
pub struct TabMatch {
    pub id: String,
    pub space_id: String,
    pub space_name: String,
    pub title: String,
    pub url: String,
    pub host: String,
    pub essential: bool,
}

pub(super) fn name(raw: &str) -> Result<String, LabError> {
    let name = raw.trim();
    if name.is_empty() || name.chars().any(unsafe_text) {
        return Err(LabError::Name);
    }
    if name.len() > 128 {
        return Err(LabError::LongSpace);
    }
    Ok(name.into())
}

#[uniffi::export]
impl Session {
    pub fn create_space(&self, title: String) -> Result<String, LabError> {
        if self.is_isolated() {
            return Err(LabError::Locked);
        }
        let id = Id::new_v4();
        self.client
            .edit(Command::CreateSpace {
                id,
                name: name(&title)?,
            })
            .map_err(|_| LabError::Save)?;
        Ok(id.to_string())
    }

    pub fn rename_space(&self, space: String, title: String) -> Result<(), LabError> {
        let id = space_id(&space)?;
        let snap = self.visible_snapshot();
        let prior = snap
            .model
            .as_ref()
            .ok_or(LabError::Locked)?
            .spaces
            .get(&id)
            .ok_or(LabError::Space)?
            .name
            .revision;
        self.client
            .edit(Command::RenameSpace {
                id,
                prior,
                name: name(&title)?,
            })
            .map_err(|_| LabError::Save)?;
        Ok(())
    }

    pub fn remove_space(&self, space: String) -> Result<(), LabError> {
        let id = space_id(&space)?;
        let snap = self.visible_snapshot();
        let target = snap
            .model
            .as_ref()
            .ok_or(LabError::Locked)?
            .spaces
            .get(&id)
            .ok_or(LabError::Space)?;
        if id == HOME {
            return Err(LabError::Destination);
        }
        if !target.roots.is_empty() || !target.recovered.is_empty() {
            return Err(LabError::NotEmpty);
        }
        self.client
            .edit(Command::RemoveEmptySpace {
                id,
                prior: target.name.revision,
            })
            .map_err(|_| LabError::Save)?;
        Ok(())
    }

    /// Convert a user gesture into one placement with stable neighbor IDs.
    /// The model enforces cycle, membership and split invariants on every replay.
    pub fn relocate(
        &self,
        item: String,
        placement: DropTarget,
        anchor: String,
    ) -> Result<(), LabError> {
        self.place(item, placement, anchor, None)
    }

    /// The release of a drag or a precise placement uses the position seen
    /// at pickup. A concurrent rename is harmless. A move ends this drag.
    pub fn place_row(
        &self,
        item: String,
        position_id: String,
        source_space: String,
        placement: DropTarget,
        anchor: String,
    ) -> Result<(), LabError> {
        let expected = position_id.parse().map_err(|_| LabError::Changed)?;
        self.place(
            item,
            placement,
            anchor,
            Some((expected, space_id(&source_space)?)),
        )
    }
}

impl Session {
    fn place(
        &self,
        item: String,
        placement: DropTarget,
        anchor: String,
        origin: Option<(Id, Id)>,
    ) -> Result<(), LabError> {
        let snap = self.visible_snapshot();
        let model = snap.model.as_ref().ok_or(LabError::Locked)?;
        let id: Id = item.parse().map_err(|_| LabError::Select)?;
        let node = model.nodes.get(&id).ok_or(LabError::Select)?;
        if origin.is_some_and(|(revision, _)| revision != node.parent.revision)
            || origin.is_some_and(|(_, space)| !in_source(model, space, id))
        {
            return Err(LabError::Changed);
        }
        let at = destination(
            model,
            origin.map(|(_, space)| space),
            &BTreeSet::from([id]),
            placement,
            &anchor,
        )?;
        if origin.is_some() && node.parent.value == at.parent {
            // Merely lifting and dropping a row next to the same neighbor
            // should not invalidate another device's in-progress gesture.
            let siblings = model.children(at.parent);
            if let Some(i) = siblings.iter().position(|v| *v == id)
                && siblings.get(i + 1).copied() == at.before
            {
                return Ok(());
            }
        }
        self.client
            .edit(Command::Move {
                id,
                prior: node.parent.revision,
                at,
            })
            .map_err(|_| LabError::Destination)?;
        Ok(())
    }
}

fn destination(
    model: &Model,
    origin: Option<Id>,
    moving: &BTreeSet<Id>,
    placement: DropTarget,
    anchor: &str,
) -> Result<Placement, LabError> {
    let at = match placement {
        DropTarget::Essentials => Placement {
            parent: Parent::Essentials,
            ..Placement::end(HOME)
        },
        DropTarget::Space => Placement::end(space_id(anchor)?),
        DropTarget::Inside | DropTarget::Before | DropTarget::After => {
            let other: Id = anchor.parse().map_err(|_| LabError::Destination)?;
            if moving.contains(&other) {
                return Err(LabError::Destination);
            }
            let target = model.nodes.get(&other).ok_or(LabError::Destination)?;
            if origin.is_some_and(|space| !in_source(model, space, other)) {
                return Err(LabError::Changed);
            }
            let space = model.space_of(other).ok_or(LabError::Destination)?;
            if matches!(placement, DropTarget::Inside) {
                if !matches!(target.item, Item::Folder(_)) {
                    return Err(LabError::Destination);
                }
                Placement {
                    parent: Parent::Folder(other),
                    ..Placement::end(space)
                }
            } else {
                let parent = target.parent.value;
                let neighbors = model.children(parent);
                let index = neighbors
                    .iter()
                    .position(|v| *v == other)
                    .ok_or(LabError::Destination)?
                    + usize::from(matches!(placement, DropTarget::After));
                let after = neighbors[..index]
                    .iter()
                    .rev()
                    .find(|v| !moving.contains(*v))
                    .copied();
                let before = neighbors[index..]
                    .iter()
                    .find(|v| !moving.contains(*v))
                    .copied();
                Placement {
                    space,
                    parent,
                    after,
                    before,
                }
            }
        }
    };

    Ok(at)
}

fn in_source(model: &Model, space: Id, id: Id) -> bool {
    model.spaces.contains_key(&space)
        && model.nodes.get(&id).is_some_and(|node| {
            node.parent.value == Parent::Essentials || model.space_of(id) == Some(space)
        })
}

#[uniffi::export]
impl Session {
    /// Finder only inspects the unlocked projection. A typed query never triggers a network request.
    pub fn find_tabs(&self, space: String, query: String, limit: u32) -> Vec<TabMatch> {
        let snap = self.visible_snapshot();
        let Some(model) = snap.model.as_ref() else {
            return vec![];
        };
        let current = space_id(&space).unwrap_or(HOME);
        let q = query.trim().to_lowercase();
        let words: Vec<_> = q.split_whitespace().collect();
        let mut matches = Vec::new();
        for (&id, node) in &model.nodes {
            let Item::Tab(tab) = &node.item else { continue };
            let essential = node.parent.value == Parent::Essentials;
            let Some(owner) = model.space_of(id) else {
                continue;
            };
            let sid = if essential && model.spaces.contains_key(&current) {
                current
            } else {
                owner
            };
            let space = &model.spaces[&sid].name.value;
            let title = model.label(id).unwrap_or_default();
            let url = &tab.url.value;
            let haystack = format!("{title} {url} {space}").to_lowercase();
            if !words.iter().all(|w| haystack.contains(w)) {
                continue;
            }
            let Some(dest) = mellow_address::page(url) else {
                continue;
            };
            let prefix = title.to_lowercase().starts_with(&q) || dest.host.starts_with(&q);
            let exact = !q.is_empty() && (url == &q || dest.host == q);
            let score = (
                !exact,
                !prefix,
                sid != current,
                !essential,
                title.to_lowercase(),
            );
            matches.push((
                score,
                TabMatch {
                    id: id.to_string(),
                    space_id: sid.to_string(),
                    space_name: space.clone(),
                    title: title.into(),
                    url: url.clone(),
                    host: dest.host,
                    essential,
                },
            ));
        }
        matches.sort_by(|a, b| a.0.cmp(&b.0));
        matches
            .into_iter()
            .take(limit.min(100) as usize)
            .map(|p| p.1)
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Action;
    #[test]
    fn a_drag_accepts_renames_but_will_not_overwrite_a_concurrent_move() {
        let dir = tempfile::tempdir().unwrap();
        let s = Session::desktop(dir.path(), None).unwrap();
        let home = s.sidebar().space_id;
        let folder = s
            .perform(Action::NewFolder, home.clone(), "Fieldwork".into())
            .unwrap();
        let id = s
            .open_url(home.clone(), "https://study.test/".into())
            .unwrap()
            .id;
        let first = s
            .sidebar()
            .rows
            .iter()
            .find(|row| row.id == id)
            .unwrap()
            .clone();
        let place = |to: DropTarget, anchor: &str| {
            s.place_row(
                id.clone(),
                first.position_id.clone(),
                home.clone(),
                to,
                anchor.into(),
            )
        };
        s.perform(Action::Rename, id.clone(), "Kingfishers".into())
            .unwrap();
        let count = s.client.snapshot().pending;
        place(DropTarget::After, &folder).unwrap();
        assert_eq!(s.client.snapshot().pending, count);
        place(DropTarget::Inside, &folder).unwrap();
        assert_eq!(s.client.snapshot().pending, count + 1);
        assert!(place(DropTarget::Before, &folder).is_err());
        assert!(place(DropTarget::Essentials, "").is_err());
        let current = &s.sidebar().rows[1];
        assert_eq!(current.parent_id, folder);
        assert_eq!(current.title, "Kingfishers");
        assert_ne!(current.position_id, first.position_id);
        assert_eq!(s.client.snapshot().pending, count + 1);
    }

    #[test]
    fn a_drop_cannot_follow_a_moved_anchor_into_a_different_space() {
        let dir = tempfile::tempdir().unwrap();
        let s = Session::desktop(dir.path(), None).unwrap();
        let home = s.sidebar().space_id;
        let work = s.create_space("Work".into()).unwrap();
        let id = s
            .open_url(home.clone(), "https://study.test/".into())
            .unwrap()
            .id;
        let anchor = s
            .perform(Action::NewFolder, home.clone(), "Folders".into())
            .unwrap();
        let item = s
            .sidebar()
            .rows
            .iter()
            .find(|row| row.id == id)
            .unwrap()
            .clone();
        s.relocate(anchor.clone(), DropTarget::Space, work.clone())
            .unwrap();
        for dest in [DropTarget::Before, DropTarget::Inside, DropTarget::After] {
            assert!(
                s.place_row(
                    item.id.clone(),
                    item.position_id.clone(),
                    home.clone(),
                    dest,
                    anchor.clone()
                )
                .is_err()
            );
        }
        assert_eq!(s.sidebar().rows[0].id, id);
        s.place_row(
            item.id,
            item.position_id,
            home,
            DropTarget::Space,
            work.clone(),
        )
        .unwrap();
        assert_eq!(s.workspace(work).rows[1].id, id);
    }

    #[test]
    fn move_a_tree_through_spaces_without_losing_tabs_or_focus_targets() {
        let dir = tempfile::tempdir().unwrap();
        let s = Session::desktop(dir.path(), None).unwrap();
        let home = s.sidebar().space_id;
        let work = s.create_space("Work".into()).unwrap();
        let folder = s
            .perform(Action::NewFolder, work.clone(), "Manuals".into())
            .unwrap();
        let a = s
            .open_url(home.clone(), "https://docs.example.test/".into())
            .unwrap()
            .id;
        let b = s
            .open_url(home.clone(), "https://example.test/".into())
            .unwrap()
            .id;
        s.relocate(a.clone(), DropTarget::Inside, folder.clone())
            .unwrap();
        assert_eq!(s.workspace(work.clone()).rows[1].depth, 1);
        assert!(
            s.relocate(folder.clone(), DropTarget::Inside, folder.clone())
                .is_err()
        );
        assert!(
            s.relocate(folder.clone(), DropTarget::Essentials, "".into())
                .is_err()
        );
        assert!(s.remove_space(work.clone()).is_err());
        let hit = s.find_tabs(home.clone(), "docs woRk".into(), 10);
        assert_eq!(hit[0].space_id, work);
        s.relocate(folder.clone(), DropTarget::Before, b.clone())
            .unwrap();
        assert_eq!(s.sidebar().rows[0].title, "Manuals");
        assert_eq!(s.sidebar().rows[1].id, a);
        s.relocate(a.clone(), DropTarget::Essentials, "".into())
            .unwrap();
        assert_eq!(s.workspace(work.clone()).essentials[0].id, a);
        assert_eq!(
            s.find_tabs(work.clone(), "docs".into(), 1)[0].space_id,
            work
        );
        s.relocate(a.clone(), DropTarget::After, b.clone()).unwrap();
        assert_eq!(s.sidebar().rows[2].id, a);
        s.rename_space(work.clone(), "Studio".into()).unwrap();
        assert_eq!(s.workspace(work.clone()).space_name, "Studio");
        s.remove_space(work.clone()).unwrap();
        assert_eq!(s.workspace(work).space_id, home);
        s.lock().unwrap();
        assert!(s.find_tabs(home, "".into(), 5).is_empty());
    }
}
