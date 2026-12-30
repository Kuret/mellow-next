use super::leaf;
use crate::{LabError, Session, TabPick, navigation::space_id, organize::ordered_tabs};
use mellow_model::{Axis, Command, Id, Model, Pane};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Copy, Debug, Eq, PartialEq, uniffi::Enum)]
pub enum SplitEdge {
    Left,
    Right,
    Top,
    Bottom,
}

/// Coordinates are fractions of the hovered pane. Even the shortest edge
/// on a wide or narrow screen has a full quarter of the target area.
#[uniffi::export]
pub fn split_edge(x: f32, y: f32) -> Option<SplitEdge> {
    use SplitEdge::*;
    if !(0.0..=1.0).contains(&x) || !(0.0..=1.0).contains(&y) {
        return None;
    }
    Some(if (x - 0.5).abs() >= (y - 0.5).abs() {
        if x < 0.5 { Left } else { Right }
    } else if y < 0.5 {
        Top
    } else {
        Bottom
    })
}

fn join(axis: Axis, first_percent: u8, first: Pane, second: Pane) -> Pane {
    Pane::Split {
        divider: Id::new_v4(),
        axis,
        first_percent,
        first: Box::new(first),
        second: Box::new(second),
    }
}

/// Balance the tree as well as the visible panes. Repeated halving at
/// the last leaf would shrink the last tab exponentially.
fn arrange(tabs: &[Id], axis: Axis, kept: &BTreeMap<Id, Id>) -> Pane {
    if let &[tab] = tabs {
        return kept
            .get(&tab)
            .map_or_else(|| leaf(tab), |&pane| Pane::Tab { tab, pane });
    }
    let half = tabs.len() / 2;
    let (a, b) = tabs.split_at(half);
    join(
        axis,
        ((half * 100 + tabs.len() / 2) / tabs.len()) as u8,
        arrange(a, axis, kept),
        arrange(b, axis, kept),
    )
}

fn place(tree: &mut Pane, target: Id, additions: &[Id], edge: SplitEdge) -> bool {
    use SplitEdge::*;
    match tree {
        Pane::Tab { tab, .. } if *tab == target => {
            let (axis, inner) = match edge {
                Left | Right => (Axis::Horizontal, Axis::Vertical),
                Top | Bottom => (Axis::Vertical, Axis::Horizontal),
            };
            let added = arrange(additions, inner, &BTreeMap::new());
            *tree = if matches!(edge, Left | Top) {
                join(axis, 50, added, tree.clone())
            } else {
                join(axis, 50, tree.clone(), added)
            };
            true
        }
        Pane::Tab { .. } => false,
        Pane::Split { first, second, .. } => {
            place(first, target, additions, edge) || place(second, target, additions, edge)
        }
    }
}

fn collect(tree: &Pane, old: &mut BTreeMap<Id, Id>) {
    match tree {
        Pane::Tab { tab, pane } => {
            old.insert(*tab, *pane);
        }
        Pane::Split { first, second, .. } => {
            collect(first, old);
            collect(second, old);
        }
    }
}

fn tabs(model: &Model, space: Id, picks: &[TabPick]) -> Result<Vec<Id>, LabError> {
    let ids = ordered_tabs(model, space, picks)?;
    if ids.iter().any(|id| model.essentials.contains(id)) {
        return Err(LabError::TileSplit);
    }
    Ok(ids)
}

fn grid_error(error: anyhow::Error) -> LabError {
    error.downcast().unwrap_or(LabError::Save)
}

#[uniffi::export]
impl Session {
    /// One shared layout edit. The returned tab identifies the grid to show.
    pub fn split_selected(
        &self,
        source_space: String,
        picks: Vec<TabPick>,
        stacked: bool,
    ) -> Result<String, LabError> {
        self.require_unlocked()?;
        let space = space_id(&source_space)?;
        if picks.len() < 2 {
            return Err(LabError::Pair);
        }
        let mut focus = String::new();
        self.client
            .edit_batch(|m, push| {
                let selected = tabs(m, space, &picks)?;
                let wanted: BTreeSet<_> = selected.iter().copied().collect();
                let mut id = Id::new_v4();
                let mut prior = None;
                let mut kept = BTreeMap::new();
                for (&grid_id, grid) in &m.grids {
                    if selected.iter().any(|tab| grid.tree.contains(*tab)) {
                        collect(&grid.tree, &mut kept);
                        if prior.is_some() || !kept.keys().all(|id| wanted.contains(id)) {
                            return Err(LabError::ExistingSplit.into());
                        }
                        id = grid_id;
                        prior = Some(grid.revision);
                    }
                }
                let axis = if stacked {
                    Axis::Vertical
                } else {
                    Axis::Horizontal
                };
                let tree = arrange(&selected, axis, &kept);
                focus = selected[0].to_string();
                push(Command::Grid {
                    id,
                    space,
                    prior,
                    tree: Some(tree),
                });
                Ok(())
            })
            .map_err(grid_error)?;
        Ok(focus)
    }

    /// Insert a tab or group against one edge of an existing pane. A change
    /// to the grid or either row's position invalidates the drag.
    pub fn split_at(
        &self,
        source_space: String,
        picks: Vec<TabPick>,
        target: TabPick,
        expected: Option<String>,
        edge: SplitEdge,
    ) -> Result<(), LabError> {
        self.require_unlocked()?;
        let space = space_id(&source_space)?;
        self.client
            .edit_batch(|m, push| {
                let target = tabs(m, space, std::slice::from_ref(&target))?[0];
                let mut additions = tabs(m, space, &picks)?;
                additions.retain(|id| *id != target);
                if additions.is_empty() {
                    return Err(LabError::Pair.into());
                }
                let current = m.grids.iter().find(|(_, g)| g.tree.contains(target));
                if current.map(|(_, g)| g.revision.to_string()) != expected {
                    return Err(LabError::Changed.into());
                }
                if m.grids
                    .values()
                    .any(|g| additions.iter().any(|id| g.tree.contains(*id)))
                {
                    return Err(LabError::ExistingSplit.into());
                }
                let (id, prior, mut tree) = current
                    .map(|(id, g)| (*id, Some(g.revision), g.tree.clone()))
                    .unwrap_or_else(|| (Id::new_v4(), None, leaf(target)));
                if !place(&mut tree, target, &additions, edge) {
                    return Err(LabError::Changed.into());
                }
                push(Command::Grid {
                    id,
                    space,
                    prior,
                    tree: Some(tree),
                });
                Ok(())
            })
            .map_err(grid_error)?;
        Ok(())
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::{DropTarget, Sidebar};

    fn fixture(session: &Session) -> Sidebar {
        for slug in ["rome", "paris", "venice", "berlin", "tokyo", "london"] {
            session
                .open_url(String::new(), format!("https://example.test/{slug}"))
                .unwrap();
        }
        session.sidebar()
    }

    #[test]
    fn four_equal_hit_regions_on_the_hovered_pane_only() {
        for (x, y, edge) in [
            (0., 0.45, SplitEdge::Left),
            (0.36, 0.54, SplitEdge::Left),
            (0.55, 0.4, SplitEdge::Top),
            (0.51, 0.97, SplitEdge::Bottom),
            (0.94, 0.36, SplitEdge::Right),
            (0.50, 0.50, SplitEdge::Right),
        ] {
            assert_eq!(split_edge(x, y), Some(edge));
        }
        for (x, y) in [(-0.2, 0.5), (0., 1.001), (f32::NAN, 0.)] {
            assert!(split_edge(x, y).is_none());
        }
    }

    #[test]
    fn four_directions_retain_existing_panes_and_dividers() {
        for edge in [
            SplitEdge::Left,
            SplitEdge::Right,
            SplitEdge::Top,
            SplitEdge::Bottom,
        ] {
            let d = tempfile::tempdir().unwrap();
            let s = Session::desktop(d.path(), None).unwrap();
            let initial = fixture(&s);
            let row = |n: usize| TabPick::from(&initial.rows[n]);
            s.split_at(
                initial.space_id.clone(),
                vec![row(1)],
                row(0),
                None,
                SplitEdge::Right,
            )
            .unwrap();
            let pair = s.layout(row(0).id).unwrap();
            let add = |expected| {
                s.split_at(
                    initial.space_id.clone(),
                    vec![row(2)],
                    row(1),
                    expected,
                    edge,
                )
            };
            assert!(add(None).is_err());
            add(Some(pair.revision.clone())).unwrap();
            let layout = s.layout(row(2).id).unwrap();
            assert_eq!(layout.panes.len(), 3);
            assert_eq!(layout.grid_id, pair.grid_id);
            assert_eq!(layout.dividers[0].id, pair.dividers[0].id);
            assert_eq!(layout.panes[0].id, pair.panes[0].id);
            assert_eq!(layout.panes[0].width, 0.5);
            let added_first = matches!(edge, SplitEdge::Left | SplitEdge::Top);
            let expected = if added_first {
                [row(2).id, row(1).id]
            } else {
                [row(1).id, row(2).id]
            };
            assert_eq!(layout.pair.tabs, expected);
            assert_eq!(
                layout.pair.vertical,
                matches!(edge, SplitEdge::Top | SplitEdge::Bottom)
            );
            assert_eq!(
                layout.pair.divider_id.as_ref(),
                Some(&layout.dividers[1].id)
            );
            assert_eq!(s.layout(row(1).id).unwrap().pair, layout.pair);

            let outside = s.layout(row(0).id).unwrap().pair;
            assert_eq!(outside.tabs, [row(0).id, expected[0].clone()]);
            assert!(!outside.vertical);
            assert_eq!(outside.divider_id, None);
            let target = layout
                .panes
                .iter()
                .find(|r| r.id == pair.panes[1].id)
                .unwrap();
            let added = layout.panes.iter().find(|r| r.tab == row(2).id).unwrap();
            assert!(added.left >= 0.5);
            match edge {
                SplitEdge::Left => assert_eq!(added.left + added.width, target.left),
                SplitEdge::Right => assert_eq!(target.left + target.width, added.left),
                SplitEdge::Top => assert_eq!(added.top + added.height, target.top),
                SplitEdge::Bottom => assert_eq!(target.top + target.height, added.top),
            }
            assert!(
                s.split_at(
                    initial.space_id.clone(),
                    vec![row(3)],
                    row(1),
                    Some(pair.revision),
                    edge
                )
                .is_err()
            );
            assert!(s.layout(row(3).id).is_none());
        }
    }

    #[test]
    fn selected_tabs_make_one_balanced_grid_with_stable_identity() {
        let d = tempfile::tempdir().unwrap();
        let s = Session::desktop(d.path(), None).unwrap();
        let initial = fixture(&s);
        let row = |n: usize| TabPick::from(&initial.rows[n]);
        let arrange = |ids: &[usize], stacked| {
            s.split_selected(
                initial.space_id.clone(),
                ids.iter().map(|n| row(*n)).collect(),
                stacked,
            )
        };
        let focus = arrange(&[2, 0, 1], false).unwrap();
        assert_eq!(focus, row(0).id);
        let layout = s.layout(focus.clone()).unwrap();
        for (n, p) in layout.panes.iter().enumerate() {
            assert_eq!(p.tab, row(n).id);
            assert!((p.width - 1. / 3.).abs() < 0.01);
        }
        assert!(arrange(&[1, 2], true).is_err());
        arrange(&[3, 1, 0, 2], true).unwrap();
        let stacked = s.layout(focus).unwrap();
        assert_eq!(layout.grid_id, stacked.grid_id);
        for (n, p) in stacked.panes.iter().enumerate() {
            assert_eq!(p.height, 0.25);
            if n < 3 {
                assert_eq!(p.id, layout.panes[n].id);
            }
        }
        s.split_at(
            initial.space_id.clone(),
            vec![row(2), row(5), row(4)],
            row(2),
            Some(stacked.revision),
            SplitEdge::Left,
        )
        .unwrap();
        let nested = s.layout(row(2).id).unwrap();
        assert_eq!(nested.panes.len(), 6);
        assert_eq!(nested.pair.tabs, [row(4).id, row(2).id]);
        assert!(!nested.pair.vertical);
        assert_eq!(nested.pair.divider_id, None);
        let dropped = s.layout(row(5).id).unwrap().pair;
        assert_eq!(dropped.tabs, [row(4).id, row(5).id]);
        assert!(dropped.vertical && dropped.divider_id.is_some());
        for (i, p) in nested.panes[2..4].iter().enumerate() {
            assert_eq!(p.tab, row(i + 4).id);
            assert_eq!((p.left, p.width, p.height), (0., 0.5, 0.125));
        }
    }

    #[test]
    fn reject_essential_and_stale_rows_without_creating_a_partial_layout() {
        let d = tempfile::tempdir().unwrap();
        let s = Session::desktop(d.path(), None).unwrap();
        let before = fixture(&s);
        s.relocate(
            before.rows[1].id.clone(),
            DropTarget::Essentials,
            String::new(),
        )
        .unwrap();
        let apply = |other: &crate::Row| {
            s.split_selected(
                before.space_id.clone(),
                vec![(&before.rows[0]).into(), other.into()],
                false,
            )
        };
        assert!(matches!(apply(&before.rows[1]), Err(LabError::Changed)));
        assert!(matches!(
            apply(&s.sidebar().essentials[0]),
            Err(LabError::TileSplit)
        ));
        assert!(s.layout(before.rows[0].id.clone()).is_none());
    }
}
