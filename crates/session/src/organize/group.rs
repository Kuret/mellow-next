use super::{DropTarget, SeenSplits, destination, in_source, name};
use crate::{LabError, Row, Session, navigation::space_id};
use mellow_model::{Command, Id, Item, Model, Parent, Placement};
use std::collections::BTreeSet;

/// Position at pickup. A title or a page load may change during a gesture.
#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct TabPick {
    pub id: String,
    pub position_id: String,
    /// A tab's split or all splits under a picked folder, including folded rows.
    pub grid_ids: Vec<String>,
}

impl From<&Row> for TabPick {
    fn from(row: &Row) -> Self {
        Self {
            id: row.id.clone(),
            position_id: row.position_id.clone(),
            grid_ids: if !row.grid_id.is_empty() {
                vec![row.grid_id.clone()]
            } else {
                Vec::new()
            },
        }
    }
}

impl TabPick {
    /// Capture the sidebar the user picked from, without a second model read.
    pub fn in_sidebar(row: &Row, side: &crate::Sidebar) -> Self {
        let mut pick = Self::from(row);
        if row.folder
            && let Some(index) = side.rows.iter().position(|r| r.id == row.id)
        {
            pick.grid_ids = side.rows[index + 1..]
                .iter()
                .take_while(|r| r.depth > row.depth)
                .filter(|r| !r.grid_id.is_empty())
                .map(|r| r.grid_id.clone())
                .collect::<BTreeSet<_>>()
                .into_iter()
                .collect();
        }
        pick
    }
}

/// All shells use the order in the sidebar, even when the last tab was picked first.
pub(crate) fn ordered_tabs(
    model: &Model,
    source: Id,
    picks: &[TabPick],
) -> Result<Vec<Id>, LabError> {
    if picks.is_empty() {
        return Err(LabError::Tab);
    }
    let mut wanted = BTreeSet::new();
    for pick in picks {
        let id = pick.id.parse().map_err(|_| LabError::Tab)?;
        if !wanted.insert(id)
            || model.tab(id).is_none()
            || pick.position_id.parse::<Id>().ok() != Some(model.nodes[&id].parent.revision)
        {
            return Err(LabError::Changed);
        }
    }
    let mut stack = Vec::new();
    for parent in [
        Parent::Recovered(source),
        Parent::Root(source),
        Parent::Essentials,
    ] {
        stack.extend(model.children(parent).iter().rev().copied());
    }
    let mut ordered = Vec::with_capacity(wanted.len());
    while let Some(id) = stack.pop() {
        if wanted.remove(&id) {
            ordered.push(id);
            if wanted.is_empty() {
                break;
            }
        } else if let Item::Folder(children) = &model.nodes[&id].item {
            stack.extend(children.iter().rev().copied());
        }
    }
    if !wanted.is_empty() || !model.spaces.contains_key(&source) {
        return Err(LabError::Changed);
    }
    Ok(ordered)
}

fn moves(model: &Model, tabs: &[Id], mut at: Placement, push: &mut dyn FnMut(Command) -> Id) {
    for &id in tabs {
        push(Command::Move {
            id,
            prior: model.nodes[&id].parent.revision,
            at,
        });
        // The next command still targets the same stable successor. The
        // preceding selected tab anchors it if that successor disappears.
        at.after = Some(id);
    }
}

fn already_in_place(model: &Model, tabs: &[Id], at: Placement) -> bool {
    let siblings = model.children(at.parent);
    let Some(start) = siblings.iter().position(|id| id == &tabs[0]) else {
        return false;
    };
    let end = start + tabs.len();
    siblings.get(start..end) == Some(tabs) && siblings.get(end).copied() == at.before
}

#[uniffi::export]
impl Session {
    /// Move all selected tabs in one local journal transaction. The existing
    /// Move operations keep the same conflict rules on older peers.
    pub fn place_tabs(
        &self,
        source_space: String,
        picks: Vec<TabPick>,
        placement: DropTarget,
        anchor: String,
    ) -> Result<(), LabError> {
        let source = space_id(&source_space)?;
        let snap = self.visible_snapshot();
        let model = snap.model.as_ref().ok_or(LabError::Locked)?;
        let tabs = ordered_tabs(model, source, &picks)?;
        let moving = tabs.iter().copied().collect();
        let at = destination(model, Some(source), &moving, placement, &anchor)?;
        if already_in_place(model, &tabs, at) {
            return Ok(());
        }

        let layouts = picks
            .iter()
            .map(|pick| {
                let id = pick.id.parse().map_err(|_| LabError::Tab)?;
                Ok((id, SeenSplits::parse(&pick.grid_ids)?))
            })
            .collect::<Result<Vec<_>, LabError>>()?;
        self.client
            .edit_batch(|current, push| {
                if ordered_tabs(current, source, &picks)? != tabs
                    || destination(current, Some(source), &moving, placement, &anchor)? != at
                    || layouts.iter().any(|(id, seen)| {
                        !seen.allows(current, *id, current.nodes[id].parent.revision, at)
                    })
                {
                    return Err(LabError::Changed.into());
                }
                moves(current, &tabs, at, push);
                Ok(())
            })
            .map(|_| ())
            .map_err(|e| e.downcast().unwrap_or(LabError::Destination))
    }

    /// Create a folder without briefly placing it at the root. When grouping
    /// siblings, the folder takes the first selected tab's place.
    pub fn folder_with_tabs(
        &self,
        space: String,
        parent: String,
        title: String,
        picks: Vec<TabPick>,
    ) -> Result<String, LabError> {
        let space = space_id(&space)?;
        let title = name(&title)?;
        self.require_unlocked()?;
        let folder = Id::new_v4();
        self.client
            .edit_batch(|model, push| {
                if !model.spaces.contains_key(&space) {
                    return Err(LabError::Space.into());
                }
                let mut at = Placement::end(space);
                if !parent.is_empty() {
                    let id = parent.parse().map_err(|_| LabError::Folder)?;
                    if !in_source(model, space, id)
                        || !matches!(model.nodes[&id].item, Item::Folder(_))
                    {
                        return Err(LabError::Changed.into());
                    }
                    at.parent = Parent::Folder(id);
                }
                let tabs = if picks.is_empty() {
                    vec![]
                } else {
                    ordered_tabs(model, space, &picks)?
                };
                at.before = tabs
                    .iter()
                    .copied()
                    .find(|id| model.nodes[id].parent.value == at.parent);
                push(Command::Folder {
                    id: folder,
                    title,
                    at,
                });
                moves(
                    model,
                    &tabs,
                    Placement {
                        parent: Parent::Folder(folder),
                        ..Placement::end(space)
                    },
                    push,
                );
                Ok(())
            })
            .map_err(|e| e.downcast().unwrap_or(LabError::Save))?;
        Ok(folder.to_string())
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        Action, Sidebar,
        peers::{paired, wait_for},
    };
    fn populate(session: &Session) -> Sidebar {
        for slug in ["one", "two", "three", "four", "five"] {
            session
                .open_url(String::new(), format!("https://example.test/{slug}"))
                .unwrap();
        }
        session.sidebar()
    }
    fn order(s: &Session) -> Vec<String> {
        s.sidebar().rows.into_iter().map(|r| r.id).collect()
    }
    fn picked(s: &Sidebar, indexes: &[usize]) -> Vec<TabPick> {
        indexes.iter().map(|i| (&s.rows[*i]).into()).collect()
    }

    #[test]
    fn drag_nonadjacent_tabs_in_tree_order_on_either_side_of_a_neighbor() {
        let d = tempfile::tempdir().unwrap();
        let s = Session::desktop(d.path(), None).unwrap();
        let initial = populate(&s);
        let id = |i: usize| initial.rows[i].id.clone();
        let drop = |board: &Sidebar, ids: &[usize], kind, target| {
            s.place_tabs(
                initial.space_id.clone(),
                picked(board, ids),
                kind,
                id(target),
            )
        };
        drop(&initial, &[4, 0, 2], DropTarget::Before, 3).unwrap();
        assert_eq!(order(&s), [id(1), id(0), id(2), id(4), id(3)]);
        let board = s.sidebar();
        drop(&board, &[1, 2, 3], DropTarget::After, 1).unwrap();
        assert_eq!(picked(&board, &[1, 2, 3]), picked(&s.sidebar(), &[1, 2, 3]));
        drop(&board, &[4, 2], DropTarget::After, 0).unwrap();
        assert_eq!(order(&s), [id(1), id(0), id(2), id(3), id(4)]);
        assert!(drop(&board, &[0, 1, 2], DropTarget::After, 4).is_err());
        assert_eq!(order(&s), [id(1), id(0), id(2), id(3), id(4)]);
    }

    #[test]
    fn create_nested_groups_without_changing_their_split_or_shuffling_tabs() {
        let d = tempfile::tempdir().unwrap();
        let s = Session::desktop(d.path(), None).unwrap();
        let initial = populate(&s);
        let pick = picked(&initial, &[3, 1]);
        let id = |i: usize| initial.rows[i].id.clone();
        s.split_tabs(id(1), id(3), false).unwrap();
        let grid = s.layout(id(1)).unwrap().grid_id;
        let space = &initial.space_id;
        let title = "Trip";
        let parent = s
            .folder_with_tabs(space.clone(), String::new(), title.into(), pick.clone())
            .unwrap();
        assert_eq!(
            order(&s),
            [id(0), parent.clone(), id(1), id(3), id(2), id(4)]
        );
        let nested = s
            .folder_with_tabs(space.clone(), parent.clone(), "Hotels".into(), vec![])
            .unwrap();
        assert!(
            s.folder_with_tabs(space.clone(), nested.clone(), "Stale".into(), pick)
                .is_err()
        );
        let next = s.sidebar();
        assert_eq!(next.rows.len(), 7);
        assert_eq!(next.rows[4].parent_id, parent);
        assert!(
            s.folder_with_tabs(space.clone(), id(2), "Cannot nest here".into(), vec![])
                .is_err()
        );
        s.place_tabs(
            space.clone(),
            picked(&next, &[3, 2]),
            DropTarget::Inside,
            nested.clone(),
        )
        .unwrap();
        let next = s.sidebar();
        assert_eq!(next.rows[3].depth, 2);
        assert_eq!(next.rows[4].parent_id, nested);
        assert_eq!(next.rows[4].grid_id, grid);
        drop(s);
        let reopened = Session::desktop(d.path(), None).unwrap();
        assert_eq!(
            order(&reopened),
            [id(0), parent, nested, id(1), id(3), id(2), id(4)]
        );
    }

    #[test]
    fn a_batch_cannot_leave_a_split_created_by_a_peer_after_pickup() {
        let dir = tempfile::tempdir().unwrap();
        let (_runtime, task, mover, peer) = paired(dir.path());
        let work = mover.create_space("Work".into()).unwrap();
        let initial = populate(&mover);
        let id = |i: usize| initial.rows[i].id.clone();
        let tile = id(4);
        mover
            .relocate(tile.clone(), DropTarget::Essentials, String::new())
            .unwrap();
        wait_for("the source rows and the Essentials tile", || {
            peer.sidebar().essentials.iter().any(|row| row.id == tile)
        });

        let seen = mover.sidebar();
        let picks = picked(&seen, &[1, 0]);
        assert!(picks.iter().all(|pick| pick.grid_ids.is_empty()));

        peer.split_tabs(id(1), id(2), false).unwrap();
        wait_for("the new split on the moving peer", || {
            mover.layout(id(1)).is_some() && mover.sidebar().pending == 0
        });
        let current = mover.sidebar();
        for (now, before) in picked(&current, &[1, 0]).iter().zip(&picks) {
            assert_eq!(now.position_id, before.position_id);
        }

        let place = |pickup: &Sidebar, to, anchor: &str| {
            mover.place_tabs(
                seen.space_id.clone(),
                picked(pickup, &[1, 0]),
                to,
                anchor.into(),
            )
        };
        let before = mover.client.snapshot();
        for (to, anchor) in [
            (DropTarget::Space, work.as_str()),
            (DropTarget::Essentials, ""),
            (DropTarget::Before, tile.as_str()),
        ] {
            assert!(matches!(place(&seen, to, anchor), Err(LabError::Changed)));
        }
        let after = mover.client.snapshot();
        assert_eq!(after.model, before.model);
        assert_eq!(after.pending, before.pending);

        let layout = peer.layout(id(1)).unwrap();
        peer.set_divider(
            layout.grid_id.clone(),
            layout.revision.clone(),
            layout.dividers[0].id.clone(),
            35,
            false,
        )
        .unwrap();
        wait_for("the peer's resize", || {
            mover
                .layout(id(1))
                .is_some_and(|now| now.revision != layout.revision)
        });
        place(&current, DropTarget::Space, &work).unwrap();
        let moved: Vec<_> = mover
            .workspace(work)
            .rows
            .into_iter()
            .map(|row| row.id)
            .collect();
        assert_eq!(moved, [id(0), id(1)]);
        assert!(mover.layout(id(2)).is_none());
        task.abort();
    }

    #[test]
    fn allow_renames_during_drag_but_reject_wrong_spaces_revisions_and_duplicates() {
        let d = tempfile::tempdir().unwrap();
        let s = Session::desktop(d.path(), None).unwrap();
        let initial = populate(&s);
        let other = s.create_space("Travel".into()).unwrap();
        let source = &initial.space_id;
        let apply = |space: &str, indexes: &[usize]| {
            s.place_tabs(
                space.to_owned(),
                picked(&initial, indexes),
                DropTarget::Space,
                other.clone(),
            )
        };
        assert!(apply(source, &[]).is_err());
        assert!(apply(source, &[0, 1, 1]).is_err());
        assert!(apply(&other, &[0, 1]).is_err());
        s.perform(
            Action::Rename,
            initial.rows[1].id.clone(),
            "New name".into(),
        )
        .unwrap();
        apply(source, &[2, 1]).unwrap();
        assert!(apply(source, &[0, 1, 4]).is_err());
        assert_eq!(s.workspace(other).rows[0].title, "New name");
        assert_eq!(order(&s).len(), 3);
    }
}
