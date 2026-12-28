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

fn resize(tree: &mut Pane, id: Id, percent: u8, stack: bool) -> bool {
    if let Pane::Split {
        divider,
        first_percent,
        axis,
        first,
        second,
    } = tree
    {
        if *divider == id {
            *first_percent = percent;
            *axis = if stack {
                Axis::Vertical
            } else {
                Axis::Horizontal
            };
            true
        } else {
            resize(first, id, percent, stack) || resize(second, id, percent, stack)
        }
    } else {
        false
    }
}

#[uniffi::export]
impl Session {
    pub fn layout(&self, tab: String) -> Option<Layout> {
        let tab = tab.parse().ok()?;
        let snap = self.visible_snapshot();
        let model = snap.model.as_ref()?;
        let (id, grid) = model.grids.iter().find(|(_, g)| g.tree.contains(tab))?;
        let mut layout = Layout {
            grid_id: id.to_string(),
            revision: grid.revision.to_string(),
            panes: vec![],
            dividers: vec![],
        };
        region(&grid.tree, &mut layout, 0., 0., 1., 1.);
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
        let engine = match engine.as_str() {
            "Gecko" => Engine::Gecko,
            "Chromium" => Engine::Chromium,
            "WebKit" => Engine::WebKit,
            _ => return Err(LabError::Tab),
        };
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
        if !(10..=90).contains(&percent) || !resize(&mut tree, divider, percent, stacked) {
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
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Action, DropTarget};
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
}
