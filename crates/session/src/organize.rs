mod group;
mod rename;
use crate::{Action, LabError, Session, navigation::space_id};
pub use group::TabPick;
pub(crate) use group::ordered_tabs;
use mellow_address::unsafe_text;
use mellow_model::{Command, HOME, Id, Item, Model, Parent, Placement};
pub use rename::RenameTicket;
pub(crate) use rename::Renames;
use std::{
    collections::BTreeSet,
    sync::{Arc, Weak},
};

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

fn rename_space(model: &Model, id: Id, title: &str) -> Result<Command, LabError> {
    let prior = model.spaces.get(&id).ok_or(LabError::Space)?.name.revision;
    Ok(Command::RenameSpace {
        id,
        prior,
        name: name(title)?,
    })
}

pub(super) struct EditScope {
    // The session owns the client and the exclusive writer lease together.
    session: Weak<Session>,
    scope: tokio::sync::watch::Receiver<()>,
}

impl EditScope {
    pub(super) fn save(self, command: Command) -> Result<Id, LabError> {
        let session = self.session.upgrade().ok_or(LabError::Locked)?;
        session
            .client
            .edit_batch(|model, push| {
                anyhow::ensure!(matches!(self.scope.has_changed(), Ok(false)));
                if let Command::Open { at, .. } = &command {
                    anyhow::ensure!(model.spaces.contains_key(&at.space), LabError::Space);
                }
                push(command);
                Ok(())
            })
            .map_err(|error| error.downcast().unwrap_or(LabError::Save))
    }
}

impl Session {
    pub(super) fn ordinary_edit_scope(self: &Arc<Self>) -> Result<EditScope, LabError> {
        if self.is_isolated() {
            return Err(LabError::Locked);
        }
        Ok(EditScope {
            session: Arc::downgrade(self),
            scope: self.client.edit_scope(),
        })
    }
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
        let model = snap.model.as_ref().ok_or(LabError::Locked)?;
        self.client
            .edit(rename_space(model, id, &title)?)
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

    // Resolve siblings under the writer lock, only at the position the menu showed.
    pub fn move_relative(
        &self,
        action: Action,
        item: String,
        position: String,
        source_space: String,
    ) -> Result<(), LabError> {
        self.require_unlocked()?;
        if !matches!(action, Action::MoveUp | Action::MoveDown | Action::Outdent) {
            return Err(LabError::Select);
        }
        let from = space_id(&source_space)?;
        let id: Id = item.parse().map_err(|_| LabError::Changed)?;
        let expected: Id = position.parse().map_err(|_| LabError::Changed)?;
        self.client
            .edit_batch(|model, push| {
                if !in_source(model, from, id)
                    || model.nodes.get(&id).map(|node| node.parent.revision) != Some(expected)
                {
                    return Err(LabError::Changed.into());
                }
                let (_, command) = crate::sidebar::build(model, action, &item, String::new())?;
                push(command);
                Ok(())
            })
            .map(|_| ())
            .map_err(|error| error.downcast().unwrap_or(LabError::Save))
    }

    /// Convert a user gesture into one placement with stable neighbor IDs.
    /// The model enforces cycle, membership and split invariants on every replay.
    pub fn relocate(
        &self,
        item: String,
        placement: DropTarget,
        anchor: String,
    ) -> Result<(), LabError> {
        self.place(item, placement, anchor, None, None)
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
            None,
        )
    }

    /// A move may remove a pane only from a split shown at pickup.
    pub fn place_seen_row(
        &self,
        source: TabPick,
        source_space: String,
        placement: DropTarget,
        anchor: String,
    ) -> Result<(), LabError> {
        let expected = source.position_id.parse().map_err(|_| LabError::Changed)?;
        let seen = SeenSplits::parse(&source.grid_ids)?;
        self.place(
            source.id,
            placement,
            anchor,
            Some((expected, space_id(&source_space)?)),
            Some(seen),
        )
    }

    /// The folder menu can name a folder in another Space. Validate both
    /// ends together so a stale destination cannot leave the tab at its root.
    pub fn place_seen_in_folder(
        &self,
        source: TabPick,
        source_space: String,
        destination_space: String,
        folder: TabPick,
    ) -> Result<(), LabError> {
        self.require_unlocked()?;
        let from = space_id(&source_space)?;
        let to = space_id(&destination_space)?;
        let id = source.id.parse().map_err(|_| LabError::Changed)?;
        let target = folder.id.parse().map_err(|_| LabError::Changed)?;
        let prior = source.position_id.parse().map_err(|_| LabError::Changed)?;
        let expected: Id = folder.position_id.parse().map_err(|_| LabError::Changed)?;
        let seen = SeenSplits::parse(&source.grid_ids)?;
        let at = Placement {
            parent: Parent::Folder(target),
            ..Placement::end(to)
        };
        let valid = |model: &Model| {
            in_source(model, from, id)
                && model.nodes[&id].parent.revision == prior
                && model.space_of(target) == Some(to)
                && model.nodes.get(&target).is_some_and(|node| {
                    matches!(node.item, Item::Folder(_)) && node.parent.revision == expected
                })
        };
        let snapshot = self.visible_snapshot();
        let model = snapshot.model.as_ref().ok_or(LabError::Locked)?;
        if !valid(model) {
            return Err(LabError::Changed);
        }
        if model.children(at.parent).last() == Some(&id) {
            return Ok(());
        }
        self.client
            .edit_batch(|model, push| {
                if !valid(model) || !seen.allows(model, id, prior, at) {
                    return Err(LabError::Changed.into());
                }
                push(Command::Move { id, prior, at });
                Ok(())
            })
            .map(|_| ())
            .map_err(|error| error.downcast().unwrap_or(LabError::Destination))
    }
}

struct SeenSplits(BTreeSet<Id>);

impl SeenSplits {
    fn parse(values: &[String]) -> Result<Self, LabError> {
        values
            .iter()
            .map(|value| value.parse().map_err(|_| LabError::Changed))
            .collect::<Result<_, _>>()
            .map(Self)
    }

    /// Resizing a split should not cancel a move the user chose from that split.
    fn allows(&self, model: &Model, id: Id, prior: Id, at: Placement) -> bool {
        if model.grids.is_empty() {
            return true;
        }
        // Keep ordinary validation errors (such as a cycle) on the normal edit path.
        !model.preview_move(id, prior, at).is_ok_and(|preview| {
            preview
                .affected_splits
                .iter()
                .any(|grid| !self.0.contains(grid))
        })
    }
}

impl Session {
    fn place(
        &self,
        item: String,
        placement: DropTarget,
        anchor: String,
        origin: Option<(Id, Id)>,
        seen: Option<SeenSplits>,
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
        let prior = node.parent.revision;
        // Check under the writer lock. A peer's split may have arrived after
        // the snapshot above.
        self.client
            .edit_batch(|current, push| {
                if let Some((_, space)) = origin
                    && (!in_source(current, space, id)
                        || current.nodes[&id].parent.revision != prior
                        || destination(
                            current,
                            Some(space),
                            &BTreeSet::from([id]),
                            placement,
                            &anchor,
                        )? != at)
                {
                    return Err(LabError::Changed.into());
                }
                if seen.is_some_and(|split| !split.allows(current, id, prior, at)) {
                    return Err(LabError::Changed.into());
                }
                push(Command::Move { id, prior, at });
                Ok(())
            })
            .map_err(|error| error.downcast().unwrap_or(LabError::Destination))?;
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
    use crate::{Action, Row};

    #[test]
    fn editor_renames_use_the_opening_field_revision() {
        let dir = tempfile::tempdir().unwrap();
        let s = Arc::new(Session::desktop(dir.path(), None).unwrap());
        let home = s.sidebar().space_id;
        let folder = s
            .perform(Action::NewFolder, home.clone(), "Folder".into())
            .unwrap();
        let tab = s.open_url(home, "https://study.test/".into()).unwrap().id;
        let space = s.create_space("Work".into()).unwrap();
        for (is_space, id) in [(false, folder), (false, tab), (true, space)] {
            let (stale, original) = s.rename_field(is_space, &id).unwrap();
            let (current, name) = s.rename_field(is_space, &id).unwrap();
            assert_eq!(name, original);
            s.create_space("Unrelated".into()).unwrap();
            current.save("  Submitted  ".into()).unwrap();
            assert_eq!(s.rename_field(is_space, &id).unwrap().1, "Submitted");
            let snap = s.client.snapshot();
            let model = snap.model.as_ref().unwrap();
            let id: Id = id.parse().unwrap();
            let title = if is_space {
                &model.spaces[&id].name.value
            } else {
                &model.nodes[&id].title.value
            };
            assert_eq!(title, "Submitted");
            assert!(matches!(
                stale.save("Old".into()),
                Err(LabError::NameChanged)
            ));
            let after = s.client.snapshot();
            assert_eq!(after.pending, snap.pending);
            assert_eq!(after.last_edit, snap.last_edit);
            assert_eq!(after.conflicts, snap.conflicts);
        }
    }

    #[test]
    fn prepared_renames_do_not_save_after_the_target_is_deleted() {
        let dir = tempfile::tempdir().unwrap();
        let s = Arc::new(Session::desktop(dir.path(), None).unwrap());
        let home = s.sidebar().space_id;
        let folder = s
            .perform(Action::NewFolder, home.clone(), "Folder".into())
            .unwrap();
        let tab = s.open_url(home, "https://study.test/".into()).unwrap().id;
        let space = s.create_space("Work".into()).unwrap();
        let db = rusqlite::Connection::open(s.files.database()).unwrap();
        let journal_rows = || {
            db.query_row("SELECT count(*) FROM journal", [], |row| {
                row.get::<_, i64>(0)
            })
            .unwrap()
        };

        for (is_space, id) in [(false, folder), (false, tab), (true, space)] {
            let prepare = || s.rename_field(is_space, &id);
            let (queued, _) = prepare().unwrap();
            if is_space {
                s.remove_space(id.clone()).unwrap();
                assert!(matches!(
                    s.rename_space(id.clone(), "Later".into()),
                    Err(LabError::Space)
                ));
                assert!(matches!(prepare(), Err(LabError::Space)));
            } else {
                s.perform(Action::Close, id.clone(), String::new()).unwrap();
                assert!(matches!(
                    s.perform(Action::Rename, id.clone(), "Later".into()),
                    Err(LabError::Select)
                ));
                assert!(matches!(prepare(), Err(LabError::Select)));
            }
            let saved = journal_rows();
            let before = s.client.snapshot();
            let error = queued.save("Later".into()).unwrap_err();
            assert!(matches!(
                (is_space, error),
                (true, LabError::Space) | (false, LabError::Select)
            ));
            let after = s.client.snapshot();
            assert_eq!(journal_rows(), saved);
            assert_eq!(after.pending, before.pending);
            assert_eq!(after.conflicts, before.conflicts);
        }
    }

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
    fn a_selected_folder_must_still_be_in_place_before_a_single_move() {
        let dir = tempfile::tempdir().unwrap();
        let s = Session::desktop(dir.path(), None).unwrap();
        let home = s.sidebar().space_id;
        let work = s.create_space("Work".into()).unwrap();
        let outer = s
            .perform(Action::NewFolder, work.clone(), "Projects".into())
            .unwrap();
        let folder = s
            .perform(Action::NewFolder, work.clone(), "Trips".into())
            .unwrap();
        let tab = s
            .open_url(home.clone(), "https://lake.test/".into())
            .unwrap()
            .id;
        let source = s.sidebar().rows.into_iter().find(|r| r.id == tab).unwrap();
        let select = || {
            let side = s.workspace(work.clone());
            TabPick::from(side.rows.iter().find(|r| r.id == folder).unwrap())
        };
        let place = |target: &TabPick| {
            s.place_seen_in_folder(
                TabPick::from(&source),
                home.clone(),
                work.clone(),
                target.clone(),
            )
        };
        let db = rusqlite::Connection::open(s.files.database()).unwrap();
        let journal_rows = || {
            db.query_row("SELECT count(*) FROM journal", [], |row| {
                row.get::<_, i64>(0)
            })
            .unwrap()
        };
        let reject = |target: &TabPick| {
            let before = s.client.snapshot();
            let count = journal_rows();
            assert!(matches!(place(target), Err(LabError::Changed)));
            let after = s.client.snapshot();
            assert_eq!(after.model, before.model);
            assert_eq!(after.pending, before.pending);
            assert_eq!(journal_rows(), count);
        };

        // The folder moved, but its Space did not change.
        let original = select();
        s.relocate(folder.clone(), DropTarget::Inside, outer.clone())
            .unwrap();
        reject(&original);

        // Moving an ancestor changes the Space without changing the folder revision.
        let nested = select();
        s.relocate(outer.clone(), DropTarget::Space, home.clone())
            .unwrap();
        reject(&nested);

        s.relocate(outer, DropTarget::Space, work.clone()).unwrap();
        let current = select();
        s.perform(Action::Rename, folder.clone(), "Lakes".into())
            .unwrap();
        let count = journal_rows();
        place(&current).unwrap();
        assert_eq!(journal_rows(), count + 1);
        let side = s.workspace(work.clone());
        let placed = side.rows.iter().find(|r| r.id == tab).unwrap();
        assert_eq!(placed.parent_id, folder);

        // Choosing the current folder again is a no-op, not an empty edit.
        let pending = s.client.snapshot().pending;
        s.place_seen_in_folder(TabPick::from(placed), work.clone(), work.clone(), current)
            .unwrap();
        assert_eq!(s.workspace(work).rows, side.rows);
        assert_eq!(journal_rows(), count + 1);
        assert_eq!(s.client.snapshot().pending, pending);
    }

    fn place_seen(s: &Session, row: &Row, to: DropTarget, anchor: &str) -> Result<(), LabError> {
        s.place_seen_row(TabPick::from(row), String::new(), to, anchor.into())
    }

    fn row(s: &Session, id: &str) -> Row {
        let rows = s.sidebar().rows;
        rows.into_iter().find(|row| row.id == id).unwrap()
    }

    fn open(s: &Session, name: &str) -> String {
        s.open_url(String::new(), format!("https://{name}.test/"))
            .unwrap()
            .id
    }

    #[test]
    fn reorder_does_not_follow_the_parent_folder_into_another_space() {
        let dir = tempfile::tempdir().unwrap();
        let s = Session::desktop(dir.path(), None).unwrap();
        let home = s.sidebar().space_id;
        let work = s.create_space("Work".into()).unwrap();
        let folder = s
            .perform(Action::NewFolder, home.clone(), "Folder".into())
            .unwrap();
        let tab = open(&s, "maps");
        s.relocate(tab.clone(), DropTarget::Inside, folder.clone())
            .unwrap();
        let position = row(&s, &tab).position_id;
        s.relocate(folder, DropTarget::Space, work.clone()).unwrap();
        let pending = s.sidebar().pending;
        assert!(matches!(
            s.move_relative(Action::Outdent, tab.clone(), position.clone(), home),
            Err(LabError::Changed)
        ));
        assert_eq!(s.sidebar().pending, pending);
        s.move_relative(Action::Outdent, tab.clone(), position, work.clone())
            .unwrap();
        let rows = s.workspace(work).rows;
        assert!(
            rows.iter()
                .find(|r| r.id == tab)
                .unwrap()
                .parent_id
                .is_empty()
        );
    }

    #[test]
    fn a_seen_folder_does_not_take_a_tab_out_of_a_split_created_after_pickup() {
        let dir = tempfile::tempdir().unwrap();
        let s = Session::desktop(dir.path(), None).unwrap();
        let home = s.sidebar().space_id;
        let work = s.create_space("Work".into()).unwrap();
        let folder = s
            .perform(Action::NewFolder, home.clone(), "Folder".into())
            .unwrap();
        let trips = s
            .perform(Action::NewFolder, work.clone(), "Trips".into())
            .unwrap();
        let [a, b] = ["a", "b"].map(|name| open(&s, name));
        s.relocate(a.clone(), DropTarget::Inside, folder.clone())
            .unwrap();

        let seen = row(&s, &folder);
        assert!(seen.grid_id.is_empty());
        s.split_tabs(a.clone(), b.clone(), false).unwrap();
        // The split does not touch the folder's position, so that check passes.
        assert_eq!(row(&s, &folder).position_id, seen.position_id);
        let grid = s.layout(a.clone()).unwrap();
        let before = s.client.snapshot();

        // "Move to this Space" from the folder's menu.
        assert!(matches!(
            place_seen(&s, &seen, DropTarget::Space, &work),
            Err(LabError::Changed)
        ));
        // A folder in the other Space from the same menu.
        let side = s.workspace(work.clone());
        let target = TabPick::from(side.rows.iter().find(|r| r.id == trips).unwrap());
        assert!(matches!(
            s.place_seen_in_folder(
                TabPick::from(&seen),
                home.clone(),
                work.clone(),
                target.clone()
            ),
            Err(LabError::Changed)
        ));

        let after = s.client.snapshot();
        assert_eq!(after.model, before.model);
        assert_eq!(after.pending, before.pending);
        assert_eq!(s.layout(a.clone()).unwrap().revision, grid.revision);

        let side = s.sidebar();
        let refreshed = TabPick::in_sidebar(&row(&s, &folder), &side);
        assert_eq!(refreshed.grid_ids, [grid.grid_id]);
        s.place_seen_in_folder(refreshed, home, work.clone(), target)
            .unwrap();
        assert!(s.layout(a.clone()).is_none());
        assert!(s.workspace(work).rows.iter().any(|r| r.id == a));
    }

    #[test]
    fn a_seen_row_does_not_leave_a_split_created_after_pickup() {
        let dir = tempfile::tempdir().unwrap();
        let s = Session::desktop(dir.path(), None).unwrap();
        let work = s.create_space("Work".into()).unwrap();
        let [a, b] = ["a", "b"].map(|name| open(&s, name));
        let seen = row(&s, &a);
        assert!(seen.grid_id.is_empty());
        s.split_tabs(a.clone(), b.clone(), false).unwrap();
        // A split does not change the position, so that check cannot see it.
        assert_eq!(row(&s, &a).position_id, seen.position_id);

        let before = s.client.snapshot();
        for (to, anchor) in [
            (DropTarget::Space, work.as_str()),
            (DropTarget::Essentials, ""),
        ] {
            assert!(matches!(
                place_seen(&s, &seen, to, anchor),
                Err(LabError::Changed)
            ));
        }
        let after = s.client.snapshot();
        assert_eq!(after.model, before.model);
        assert_eq!(after.pending, before.pending);

        // Existing callers keep their behavior until they pass the split.
        s.place_row(
            a.clone(),
            seen.position_id,
            String::new(),
            DropTarget::Space,
            work.clone(),
        )
        .unwrap();
        assert!(s.layout(b).is_none());
        assert_eq!(s.workspace(work).rows[0].id, a);
    }

    #[test]
    fn a_seen_row_ignores_split_changes_that_the_move_would_not_undo() {
        let dir = tempfile::tempdir().unwrap();
        let s = Session::desktop(dir.path(), None).unwrap();
        let home = s.sidebar().space_id;
        let work = s.create_space("Work".into()).unwrap();
        let folder = s.perform(Action::NewFolder, home, "Folder".into()).unwrap();
        let [a, b, c, d] = ["a", "b", "c", "d"].map(|name| open(&s, name));

        // Reorders and folder moves keep even an unseen split together.
        let seen = row(&s, &a);
        s.split_tabs(a.clone(), b.clone(), false).unwrap();
        let grid = s.layout(a.clone()).unwrap();
        place_seen(&s, &seen, DropTarget::After, &b).unwrap();
        let unseen = Row {
            grid_id: String::new(),
            ..row(&s, &a)
        };
        place_seen(&s, &unseen, DropTarget::Inside, &folder).unwrap();
        assert_eq!(row(&s, &a).parent_id, folder);
        assert_eq!(s.layout(a.clone()).unwrap().revision, grid.revision);

        // The user saw this split. A resize and a new pane do not matter.
        let seen = row(&s, &a);
        assert_eq!(seen.grid_id, grid.grid_id);
        s.set_divider(
            grid.grid_id,
            grid.revision,
            grid.dividers[0].id.clone(),
            35,
            false,
        )
        .unwrap();
        s.split_tabs(b.clone(), c.clone(), true).unwrap();
        place_seen(&s, &seen, DropTarget::Space, &work).unwrap();
        assert!(s.layout(a).is_none());
        let rest = s.layout(b.clone()).unwrap();
        assert_eq!(rest.panes.len(), 2);

        // Nor does it matter if the split is already gone.
        let seen = row(&s, &b);
        s.remove_split(rest.grid_id, rest.revision).unwrap();
        place_seen(&s, &seen, DropTarget::Space, &work).unwrap();

        // A different split with the same tabs is still a new layout.
        s.split_tabs(c.clone(), d.clone(), false).unwrap();
        let seen = row(&s, &c);
        let old = s.layout(c.clone()).unwrap();
        s.remove_split(old.grid_id, old.revision).unwrap();
        s.split_tabs(c.clone(), d, false).unwrap();
        assert!(matches!(
            place_seen(&s, &seen, DropTarget::Space, &work),
            Err(LabError::Changed)
        ));
        assert_eq!(s.layout(c).unwrap().panes.len(), 2);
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
