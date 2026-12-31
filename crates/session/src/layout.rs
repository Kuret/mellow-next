//! Layout percentages are shared. Pixel sizes, fold state and pane selection are local.
mod group;
use crate::{LabError, Session, Visit};
pub use group::{SplitEdge, split_edge};
use mellow_model::{Axis, Command, Comparison, Engine, Id, Pane};

#[derive(Clone, Debug, uniffi::Record)]
pub struct Layout {
    pub grid_id: String,
    pub revision: String,
    pub panes: Vec<Region>,
    pub dividers: Vec<Region>,
    pub pair: PanePair,
}

/// The two tabs a tablet can show around the selected leaf. A collapsed
/// branch has no handle because moving it would resize hidden panes too.
#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct PanePair {
    pub tabs: Vec<String>,
    pub vertical: bool,
    pub divider_id: Option<String>,
}

fn leading_tab(branch: &Pane) -> Id {
    match branch {
        Pane::Tab { tab, .. } => *tab,
        Pane::Split { first, .. } => leading_tab(first),
    }
}

fn pane_pair(tree: &Pane, focused: Id) -> Option<PanePair> {
    let Pane::Split {
        first,
        second,
        axis,
        divider,
        ..
    } = tree
    else {
        return None;
    };
    let leaf = |branch: &Pane| match branch {
        Pane::Tab { tab, .. } => Some(*tab),
        Pane::Split { .. } => None,
    };
    let (a, b) = (leaf(first), leaf(second));
    if a != Some(focused) && b != Some(focused) {
        return pane_pair(first, focused).or_else(|| pane_pair(second, focused));
    }
    Some(PanePair {
        tabs: vec![
            leading_tab(first).to_string(),
            leading_tab(second).to_string(),
        ],
        vertical: *axis == Axis::Vertical,
        divider_id: (a.is_some() && b.is_some()).then(|| divider.to_string()),
    })
}

#[derive(Clone, Debug, uniffi::Record)]
pub struct Region {
    pub id: String,
    pub tab: String,
    pub left: f32,
    pub top: f32,
    pub width: f32,
    pub height: f32,
    pub vertical: bool,
    pub first_percent: u8,
}

fn region(tree: &Pane, layout: &mut Layout, left: f32, top: f32, width: f32, height: f32) {
    match tree {
        Pane::Tab { tab, pane } => layout.panes.push(Region {
            id: pane.to_string(),
            tab: tab.to_string(),
            left,
            top,
            width,
            height,
            vertical: false,
            first_percent: 0,
        }),
        Pane::Split {
            divider,
            axis,
            first_percent,
            first,
            second,
        } => {
            let vertical = *axis == Axis::Vertical;
            let share = f32::from(*first_percent) / 100.;
            layout.dividers.push(Region {
                id: divider.to_string(),
                tab: String::new(),
                left,
                top,
                width,
                height,
                vertical,
                first_percent: *first_percent,
            });
            if vertical {
                let h = height * share;
                region(first, layout, left, top, width, h);
                region(second, layout, left, top + h, width, height - h);
            } else {
                let w = width * share;
                region(first, layout, left, top, w, height);
                region(second, layout, left + w, top, width - w, height);
            }
        }
    }
}

fn leaf(tab: Id) -> Pane {
    Pane::Tab {
        pane: Id::new_v4(),
        tab,
    }
}

#[uniffi::export]
impl Session {
    pub fn layout(&self, tab: String) -> Option<Layout> {
        self.visible_layout(tab, String::new(), vec![])
    }

    /// The two-pane view may have been projected from either visible tab.
    /// Focusing its neighbor should not change that projection on a resize.
    /// Use the same snapshot for the new geometry and both candidate pairs.
    pub fn visible_layout(
        &self,
        tab: String,
        grid: String,
        showing: Vec<String>,
    ) -> Option<Layout> {
        let focused = tab.parse().ok()?;
        let snap = self.visible_snapshot();
        let model = snap.model.as_ref()?;
        let (id, current, mut pair) = model
            .grids
            .iter()
            .find_map(|(id, grid)| pane_pair(&grid.tree, focused).map(|pair| (id, grid, pair)))?;
        let grid_id = id.to_string();
        if grid_id == grid
            && showing.len() == 2
            && showing.contains(&tab)
            && let Some(other) = showing.iter().find(|other| **other != tab)
            && !pair.tabs.contains(other)
            && let Ok(neighbor) = other.parse()
            && let Some(kept) = pane_pair(&current.tree, neighbor)
            && kept.tabs.contains(&tab)
        {
            pair = kept;
        }
        let mut layout = Layout {
            grid_id,
            revision: current.revision.to_string(),
            panes: vec![],
            dividers: vec![],
            pair,
        };
        region(&current.tree, &mut layout, 0., 0., 1., 1.);
        Some(layout)
    }

    /// Compare a committed address with a second renderer. The caller only
    /// supplies a tab ID and its revision. Form results, cookies and a live
    /// renderer's private URL cannot be inputs to this operation.
    pub fn compare_tab(
        &self,
        tab: String,
        expected: String,
        engine: String,
        stacked: bool,
    ) -> Result<Visit, LabError> {
        let source = tab.parse().map_err(|_| LabError::Tab)?;
        let navigation = expected.parse().map_err(|_| LabError::Changed)?;
        let engine = Engine::named(&engine).ok_or(LabError::Tab)?;
        let snap = self.visible_snapshot();
        let m = snap.model.as_ref().ok_or(LabError::Locked)?;
        let tab = m.tab(source).ok_or(LabError::Tab)?;
        if tab.url.revision != navigation {
            return Err(LabError::Changed);
        }
        if m.essentials.contains(&source) {
            return Err(LabError::Pair);
        }
        let space = m.space_of(source).ok_or(LabError::Space)?;
        let (grid, prior) = m
            .grids
            .iter()
            .find(|(_, g)| g.tree.contains(source))
            .map(|(id, g)| (*id, Some(g.revision)))
            .unwrap_or_else(|| (Id::new_v4(), None));
        let copy = Id::new_v4();
        let edit = Comparison {
            source,
            navigation,
            space,
            copy,
            engine,
            grid,
            prior,
            divider: Id::new_v4(),
            original_pane: Id::new_v4(),
            new_pane: Id::new_v4(),
            axis: if stacked {
                Axis::Vertical
            } else {
                Axis::Horizontal
            },
        };
        let operation = self
            .client
            .edit(Command::Compare(edit))
            .map_err(|_| LabError::Save)?;
        Ok(Visit {
            id: copy.to_string(),
            navigation_id: operation.to_string(),
            url: tab.url.value.clone(),
        })
    }

    /// Split just the chosen leaf. Existing dividers and pane IDs remain stable.
    pub fn split_tabs(&self, first: String, second: String, stacked: bool) -> Result<(), LabError> {
        let target = first.parse().map_err(|_| LabError::Tab)?;
        let other = second.parse().map_err(|_| LabError::Tab)?;
        let snap = self.visible_snapshot();
        let m = snap.model.as_ref().ok_or(LabError::Locked)?;
        let space = m.space_of(target).ok_or(LabError::Tab)?;
        if target == other
            || m.tab(target).is_none()
            || m.tab(other).is_none()
            || m.space_of(other) != Some(space)
            || m.essentials.contains(&target)
            || m.essentials.contains(&other)
            || m.grids.values().any(|g| g.tree.contains(other))
        {
            return Err(LabError::Pair);
        }
        let (id, prior, mut tree) = m
            .grids
            .iter()
            .find(|(_, g)| g.tree.contains(target))
            .map(|(id, g)| (*id, Some(g.revision), g.tree.clone()))
            .unwrap_or_else(|| (Id::new_v4(), None, leaf(target)));
        let axis = if stacked {
            Axis::Vertical
        } else {
            Axis::Horizontal
        };
        if !tree.split(target, other, axis, Id::new_v4(), Id::new_v4()) {
            return Err(LabError::Pair);
        }
        self.client
            .edit(Command::Grid {
                id,
                space,
                prior,
                tree: Some(tree),
            })
            .map_err(|_| LabError::Save)?;
        Ok(())
    }

    /// Called once on pointer release. Reject a drag if a peer changed that grid.
    pub fn set_divider(
        &self,
        grid: String,
        expected: String,
        divider: String,
        percent: u8,
        stacked: bool,
    ) -> Result<(), LabError> {
        let id = grid.parse().map_err(|_| LabError::Pair)?;
        let prior = expected.parse().map_err(|_| LabError::Changed)?;
        let divider = divider.parse().map_err(|_| LabError::Pair)?;
        let snap = self.visible_snapshot();
        let g = snap
            .model
            .as_ref()
            .ok_or(LabError::Locked)?
            .grids
            .get(&id)
            .ok_or(LabError::Changed)?;
        if g.revision != prior {
            return Err(LabError::Changed);
        }
        let mut tree = g.tree.clone();
        let axis = if stacked {
            Axis::Vertical
        } else {
            Axis::Horizontal
        };
        if !(10..=90).contains(&percent) || !tree.set_divider(divider, percent, axis) {
            return Err(LabError::Pair);
        }
        if tree != g.tree {
            self.client
                .edit(Command::Grid {
                    id,
                    space: g.space,
                    prior: Some(prior),
                    tree: Some(tree),
                })
                .map_err(|_| LabError::Save)?;
        }
        Ok(())
    }

    /// Swap only the neighbors the menu was showing when the user chose it.
    pub fn swap_pane(&self, grid: String, expected: String, tab: String) -> Result<(), LabError> {
        let tab = tab.parse().map_err(|_| LabError::Tab)?;
        self.revise_grid(grid, expected, |tree| {
            crate::sidebar::swap_next(tree, tab).map(Some)
        })
    }

    /// Take one pane out of a split and keep its tab open. A split of two
    /// ends, as one pane is not a layout. Reject it if a peer changed that grid.
    pub fn detach_pane(&self, grid: String, expected: String, tab: String) -> Result<(), LabError> {
        let tab = tab.parse().map_err(|_| LabError::Tab)?;
        self.revise_grid(grid, expected, |tree| {
            if !tree.contains(tab) {
                return Err(LabError::Pair);
            }
            Ok(tree
                .clone()
                .detach(tab)
                .filter(|tree| matches!(tree, Pane::Split { .. })))
        })
    }

    /// End exactly the split shown in the menu. A toggle could accidentally
    /// create a new split if another device already removed this one.
    pub fn remove_split(&self, grid: String, expected: String) -> Result<(), LabError> {
        self.revise_grid(grid, expected, |_| Ok(None))
    }
}

impl Session {
    fn revise_grid(
        &self,
        grid: String,
        expected: String,
        change: impl FnOnce(&Pane) -> Result<Option<Pane>, LabError>,
    ) -> Result<(), LabError> {
        let id = grid.parse().map_err(|_| LabError::Pair)?;
        let prior = expected.parse().map_err(|_| LabError::Changed)?;
        self.require_unlocked()?;
        // Check under the writer lock, so a racing edit is a stale request
        // and not a failed save.
        self.client
            .edit_batch(|m, push| {
                let g = m
                    .grids
                    .get(&id)
                    .filter(|g| g.revision == prior)
                    .ok_or(LabError::Changed)?;
                push(Command::Grid {
                    id,
                    space: g.space,
                    prior: Some(prior),
                    tree: change(&g.tree)?,
                });
                Ok(())
            })
            .map_err(|error| error.downcast().unwrap_or(LabError::Save))?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Action, DropTarget};
    #[test]
    fn desktop_choices_survive_comparison_reopen_and_restart() {
        let d = tempfile::tempdir().unwrap();
        let s = Session::desktop(d.path(), None).unwrap();
        let a = s.open_url("".into(), "https://lake.test/".into()).unwrap();
        s.perform(Action::GlobalEngine, "".into(), "Chromium + uBO".into())
            .unwrap();
        assert_eq!(s.sidebar().rows[0].requested, "Chromium + uBO");
        let b = s
            .compare_tab(a.id, a.navigation_id, "Ladybird".into(), false)
            .unwrap();
        assert_eq!(
            s.engine_for_visit(b.id.clone(), b.navigation_id).as_deref(),
            Some("Ladybird")
        );
        s.perform(Action::Close, b.id, "".into()).unwrap();
        drop(s);
        let s = Session::desktop(d.path(), None).unwrap();
        s.reopen("".into()).unwrap();
        assert_eq!(s.sidebar().rows[1].tab_engine, "Ladybird");
        assert_eq!(s.sidebar().rows[0].requested, "Chromium + uBO");
    }

    #[test]
    fn comparing_a_live_tab_keeps_its_identity_and_never_uses_a_stale_url() {
        let d = tempfile::tempdir().unwrap();
        let s = Session::desktop(d.path(), None).unwrap();
        let first = s.open_url("".into(), "https://lake.test/".into()).unwrap();
        let compare = |v: &Visit, e: &str| {
            s.compare_tab(v.id.clone(), v.navigation_id.clone(), e.into(), false)
        };
        let b = compare(&first, "Gecko").unwrap();
        assert_eq!(b.url, first.url);
        assert_ne!(b.id, first.id);
        let layout = s.layout(first.id.clone()).unwrap();
        assert_eq!(layout.panes[0].tab, first.id);
        assert_eq!(layout.panes[1].tab, b.id);
        let r = s.sidebar().rows;
        assert_eq!(r[1].requested, "Gecko");
        assert_eq!(r[0].tab_engine, "Inherit");
        let landed = s
            .navigate(
                first.id.clone(),
                first.navigation_id.clone(),
                "https://lake.test/ridge".into(),
            )
            .unwrap();
        assert!(compare(&first, "Chromium").is_err());
        assert!(compare(&landed, "Inherit").is_err());
        assert_eq!(s.sidebar().rows.len(), 2);
        let c = compare(&landed, "Chromium").unwrap();
        let l = s.layout(c.id.clone()).unwrap();
        assert_eq!(l.grid_id, layout.grid_id);
        assert_eq!(l.panes[0].id, layout.panes[0].id);
        assert_eq!(l.panes[1].tab, c.id);
        assert_eq!(l.panes[2].id, layout.panes[1].id);
        assert_eq!(s.current_visit(b.id).unwrap().url, first.url);
        assert_eq!(s.current_visit(c.id).unwrap().url, landed.url);
    }

    #[test]
    fn nested_panes_keep_identity_when_another_pane_moves_or_closes() {
        let d = tempfile::tempdir().unwrap();
        let s = Session::desktop(d.path(), None).unwrap();
        let [a, b, c] = ["a", "b", "c"].map(|host| {
            s.open_url("".into(), format!("https://{host}.test/"))
                .unwrap()
                .id
        });
        s.split_tabs(a.clone(), b.clone(), false).unwrap();
        let old = s.layout(a.clone()).unwrap();
        s.split_tabs(a.clone(), c.clone(), true).unwrap();
        assert!(s.split_tabs(a.clone(), b.clone(), false).is_err());
        let next = s.layout(c.clone()).unwrap();
        assert_eq!(next.panes.len(), 3);
        assert_eq!(next.dividers.len(), 2);
        assert_eq!(old.panes[0].id, next.panes[0].id);
        assert_eq!(old.panes[1].id, next.panes[2].id);
        assert_eq!(next.panes[1].top, 0.5);
        assert_eq!(next.panes[2].left, 0.5);
        let change = |l: &Layout| {
            s.set_divider(
                l.grid_id.clone(),
                l.revision.clone(),
                l.dividers[0].id.clone(),
                65,
                false,
            )
        };
        assert!(change(&old).is_err());
        change(&next).unwrap();
        let changed = s.layout(a.clone()).unwrap();
        assert_eq!(changed.panes[2].left, 0.65);
        s.perform(Action::Swap, a.clone(), String::new()).unwrap();
        let flipped = s.layout(a.clone()).unwrap();
        assert_eq!(flipped.panes[1].tab, a);
        assert_eq!(flipped.panes[0].id, old.panes[0].id);
        s.perform(Action::Close, c, String::new()).unwrap();
        assert_eq!(s.layout(a.clone()).unwrap().panes[0].height, 1.);
        s.relocate(a, DropTarget::Essentials, String::new())
            .unwrap();
        assert!(s.layout(b).is_none());
    }

    #[test]
    fn a_swap_cannot_pick_up_a_neighbor_added_after_the_menu_opened() {
        let d = tempfile::tempdir().unwrap();
        let s = Session::desktop(d.path(), None).unwrap();
        let [a, b, c] = tabs(&s);
        s.split_tabs(a.clone(), b.clone(), false).unwrap();
        let original = s.layout(a.clone()).unwrap();
        let swap = |l: &Layout, tab: &str| {
            s.swap_pane(l.grid_id.clone(), l.revision.clone(), tab.to_owned())
        };
        assert!(matches!(swap(&original, &c), Err(LabError::Pair)));
        s.split_tabs(a.clone(), c.clone(), true).unwrap();
        let updated = s.layout(a.clone()).unwrap();
        let pending = s.sidebar().pending;
        assert!(matches!(swap(&original, &a), Err(LabError::Changed)));
        assert_eq!(s.sidebar().pending, pending);
        assert_eq!(s.layout(a.clone()).unwrap().revision, updated.revision);
        swap(&updated, &a).unwrap();
        let flipped = s.layout(a.clone()).unwrap();
        assert_eq!(
            flipped.panes.iter().map(|p| &p.tab).collect::<Vec<_>>(),
            [&c, &a, &b]
        );
        for (now, before) in flipped.panes.iter().zip(&updated.panes) {
            assert_eq!(now.id, before.id);
        }
        assert!(matches!(swap(&updated, &a), Err(LabError::Changed)));
        swap(&flipped, &b).unwrap();
        let wrapped = s.layout(a.clone()).unwrap();
        assert_eq!(
            wrapped.panes.iter().map(|p| &p.tab).collect::<Vec<_>>(),
            [&b, &a, &c]
        );
    }

    #[test]
    fn a_two_pane_view_keeps_its_neighbor_while_they_still_share_an_edge() {
        let d = tempfile::tempdir().unwrap();
        let s = Session::desktop(d.path(), None).unwrap();
        let [a, b, c] = tabs(&s);
        s.split_tabs(a.clone(), b.clone(), false).unwrap();
        s.split_tabs(b.clone(), c.clone(), true).unwrap();
        let shown = s.layout(a.clone()).unwrap();
        let view = |grid| {
            s.visible_layout(b.clone(), grid, shown.pair.tabs.clone())
                .unwrap()
        };
        s.set_divider(
            shown.grid_id.clone(),
            shown.revision.clone(),
            shown.dividers[0].id.clone(),
            60,
            true,
        )
        .unwrap();
        let resized = view(shown.grid_id.clone());
        assert_ne!(resized.revision, shown.revision);
        assert!(resized.pair.vertical);
        assert_eq!(resized.pair.tabs, [a, b.clone()]);
        assert_eq!(resized.dividers[0].first_percent, 60);
        let fresh = s.layout(b.clone()).unwrap();
        assert_eq!(fresh.pair.tabs, [b.clone(), c.clone()]);
        assert_eq!(view(Id::new_v4().to_string()).pair, fresh.pair);
        s.perform(Action::Swap, b.clone(), String::new()).unwrap();
        assert_eq!(view(shown.grid_id).pair.tabs, [c, b]);
    }

    fn tabs<const N: usize>(s: &Session) -> [String; N] {
        std::array::from_fn(|n| {
            s.open_url("".into(), format!("https://pane{n}.test/"))
                .unwrap()
                .id
        })
    }

    fn open(s: &Session) -> Vec<String> {
        s.sidebar().rows.into_iter().map(|row| row.id).collect()
    }

    fn detach(s: &Session, layout: &Layout, tab: &str) -> Result<(), LabError> {
        s.detach_pane(layout.grid_id.clone(), layout.revision.clone(), tab.into())
    }

    #[test]
    fn detaching_a_nested_pane_keeps_its_tab_and_every_other_pane() {
        let d = tempfile::tempdir().unwrap();
        let s = Session::desktop(d.path(), None).unwrap();
        let [a, b, c, e] = tabs(&s);
        s.split_tabs(a.clone(), b.clone(), false).unwrap();
        s.split_tabs(a.clone(), c.clone(), true).unwrap();
        s.split_tabs(b.clone(), e.clone(), true).unwrap();
        for (divider, percent, stacked) in [(0, 65, false), (2, 30, true)] {
            let l = s.layout(a.clone()).unwrap();
            let id = l.dividers[divider].id.clone();
            s.set_divider(l.grid_id, l.revision, id, percent, stacked)
                .unwrap();
        }
        let before = s.layout(a.clone()).unwrap();
        let listed = open(&s);
        assert_eq!(
            before.panes.iter().map(|p| &p.tab).collect::<Vec<_>>(),
            [&a, &c, &b, &e]
        );
        detach(&s, &before, &c).unwrap();
        assert!(s.layout(c.clone()).is_none());
        assert_eq!(open(&s), listed);
        assert!(s.current_visit(c.clone()).is_some());
        let after = s.layout(a.clone()).unwrap();
        assert_eq!(after.grid_id, before.grid_id);
        assert_ne!(after.revision, before.revision);
        let ids = |list: &[Region]| -> Vec<_> {
            list.iter()
                .map(|r| (r.id.clone(), r.tab.clone(), r.vertical, r.first_percent))
                .collect()
        };
        // Only the detached pane and the divider beside it are gone.
        let (mut panes, mut dividers) = (ids(&before.panes), ids(&before.dividers));
        panes.remove(1);
        dividers.remove(1);
        assert_eq!(ids(&after.panes), panes);
        assert_eq!(ids(&after.dividers), dividers);
        let [first, second, third] = after.panes.as_slice() else {
            panic!()
        };
        assert_eq!((first.left, first.top), (0., 0.));
        assert_eq!((first.width, first.height), (0.65, 1.));
        for (now, old) in [(second, &before.panes[2]), (third, &before.panes[3])] {
            assert_eq!(
                (now.left, now.top, now.width, now.height),
                (old.left, old.top, old.width, old.height)
            );
        }
        // The outer branch collapses the same way, onto the nested split.
        detach(&s, &after, &a).unwrap();
        let last = s.layout(b.clone()).unwrap();
        assert_eq!(ids(&last.panes), panes[1..]);
        assert_eq!(ids(&last.dividers), dividers[1..]);
        assert_eq!((last.panes[0].width, last.panes[0].height), (1., 0.3));
        assert_eq!(open(&s), listed);
    }

    #[test]
    fn detaching_from_a_pair_ends_the_split_and_keeps_both_tabs() {
        let d = tempfile::tempdir().unwrap();
        let s = Session::desktop(d.path(), None).unwrap();
        let [a, b, c] = tabs(&s);
        s.split_tabs(a.clone(), b.clone(), true).unwrap();
        let pair = s.layout(a.clone()).unwrap();
        let listed = open(&s);
        detach(&s, &pair, &b).unwrap();
        assert!(s.layout(a.clone()).is_none());
        assert!(s.layout(b.clone()).is_none());
        assert_eq!(open(&s), listed);
        assert!(s.sidebar().rows.iter().all(|row| !row.split));
        assert!(matches!(detach(&s, &pair, &a), Err(LabError::Changed)));
        // Both tabs are free to join a new split.
        s.split_tabs(c.clone(), b.clone(), false).unwrap();
        s.split_tabs(c.clone(), a.clone(), false).unwrap();
        let next = s.layout(c).unwrap();
        assert_ne!(next.grid_id, pair.grid_id);
        assert_eq!(next.panes.len(), 3);
    }

    #[test]
    fn remove_the_reviewed_split_once_without_closing_its_tabs() {
        let d = tempfile::tempdir().unwrap();
        let s = Session::desktop(d.path(), None).unwrap();
        let [a, b, c] = tabs(&s);
        let before = open(&s);
        s.split_tabs(a.clone(), b.clone(), false).unwrap();
        let pair = s.layout(b.clone()).unwrap();
        s.split_tabs(b.clone(), c.clone(), true).unwrap();
        let remove = |view: &Layout| s.remove_split(view.grid_id.clone(), view.revision.clone());
        assert!(matches!(remove(&pair), Err(LabError::Changed)));
        let nested = s.layout(a.clone()).unwrap();
        assert_eq!(nested.panes.len(), 3);
        remove(&nested).unwrap();
        assert!(matches!(remove(&nested), Err(LabError::Changed)));
        for tab in [a, b, c] {
            assert!(s.layout(tab).is_none());
        }
        assert_eq!(open(&s), before);
    }

    #[test]
    fn a_stale_or_foreign_detach_changes_nothing() {
        let d = tempfile::tempdir().unwrap();
        let s = Session::desktop(d.path(), None).unwrap();
        let [a, b, c, e, f] = tabs(&s);
        s.split_tabs(a.clone(), b.clone(), false).unwrap();
        let old = s.layout(a.clone()).unwrap();
        s.split_tabs(a.clone(), c.clone(), true).unwrap();
        s.split_tabs(e.clone(), f.clone(), false).unwrap();
        let current = s.layout(a.clone()).unwrap();
        let other = s.layout(e.clone()).unwrap();
        let same = |l: &Layout| {
            let now = s.layout(l.panes[0].tab.clone()).unwrap();
            assert_eq!((&now.grid_id, &now.revision), (&l.grid_id, &l.revision));
            assert_eq!(now.panes.len(), l.panes.len());
        };
        let call = |grid: &str, revision: &str, tab: &str| {
            s.detach_pane(grid.into(), revision.into(), tab.into())
        };
        let (grid, revision) = (current.grid_id.as_str(), current.revision.as_str());
        let unknown = Id::new_v4().to_string();
        for result in [
            detach(&s, &old, &b),
            call(grid, &other.revision, &b),
            call(grid, "", &b),
            call(&unknown, revision, &b),
        ] {
            assert!(matches!(result, Err(LabError::Changed)));
        }
        for result in [
            call(grid, revision, &e),
            call(grid, revision, &unknown),
            call("", revision, &b),
        ] {
            assert!(matches!(result, Err(LabError::Pair)));
        }
        assert!(matches!(call(grid, revision, ""), Err(LabError::Tab)));
        s.lock().unwrap();
        assert!(matches!(detach(&s, &current, &b), Err(LabError::Locked)));
        s.unlock().unwrap();
        same(&current);
        same(&other);
        detach(&s, &current, &b).unwrap();
        assert!(matches!(detach(&s, &current, &c), Err(LabError::Changed)));
        assert_eq!(s.layout(a).unwrap().panes.len(), 2);
        same(&other);
    }
}
