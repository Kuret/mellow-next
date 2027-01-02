use super::*;
use mellow_session::{LabError, SplitEdge, TabPick, split_edge};
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

/// What a row showed when a drag picked it up or its menu opened.
#[derive(Clone, Debug)]
pub(super) struct Pickup {
    pick: TabPick,
    space: String,
}

impl Pickup {
    pub fn of(row: &Row, side: &Sidebar) -> Self {
        Self {
            pick: if row.folder {
                TabPick::in_sidebar(row, side)
            } else {
                TabPick::from(row)
            },
            space: side.space_id.clone(),
        }
    }

    pub fn is(&self, id: &str) -> bool {
        self.pick.id == id
    }

    pub fn in_space(&self, space: &str) -> bool {
        self.space == space
    }

    /// The row cannot leave a split that appeared after the pickup. It can
    /// still be reordered, and it can leave a split that was on screen.
    pub fn place(
        &self,
        core: &Session,
        placement: DropTarget,
        anchor: &str,
    ) -> Result<(), LabError> {
        core.place_seen_row(
            self.pick.clone(),
            self.space.clone(),
            placement,
            anchor.into(),
        )
    }
}

#[derive(Clone)]
struct Drag {
    seen: RefCell<Pickup>,
    batch: Option<Arc<selection::Batch>>,
    // The full map travels in the sidebar. A drop onto a page still uses
    // the individual pane unless several tabs were explicitly selected.
    map: Option<Arc<selection::Batch>>,
    source: std::sync::Weak<Session>,
    title: String,
    folder: bool,
    can_dock: bool,
    layout: Option<String>,
    theme: Theme,
}
impl Drag {
    fn here(&self, browser: &Browser) -> bool {
        self.seen.borrow().in_space(&browser.sidebar.space_id)
            && self.source.ptr_eq(&Arc::downgrade(&browser.core))
    }

    // GPUI builds the drag value while painting. Only scan descendants at pickup.
    fn capture_folder(&self, browser: &Browser) {
        if !self.here(browser) {
            return;
        }
        let mut seen = self.seen.borrow_mut();
        if let Some(row) = browser.row(&seen.pick.id)
            && row.position_id == seen.pick.position_id
        {
            *seen = Pickup::of(row, &browser.sidebar);
        }
    }

    fn includes(&self, id: &str) -> bool {
        self.seen.borrow().is(id) || self.batch.as_ref().is_some_and(|set| set.contains(id))
    }

    fn place(&self, placement: DropTarget, anchor: &str) -> Op {
        if let Some(set) = self.batch.as_ref().or(self.map.as_ref()) {
            return Op::PlaceSelected(set.clone(), placement, anchor.into());
        }
        Op::Place {
            seen: self.seen.borrow().clone(),
            placement,
            anchor: anchor.to_owned(),
        }
    }
}

struct Ghost(Drag, Pos);
impl Render for Ghost {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let p = self.0.theme;
        hbox()
            .ml(self.1.x - px(15.))
            .mt(self.1.y - px(16.))
            .h(px(32.))
            .w(px(184.))
            .rounded(px(9.))
            .bg(p.panel)
            .text_color(p.ink)
            .text_size(px(13.))
            .border_1()
            .border_color(p.border)
            .px(px(10.))
            .gap(px(8.))
            .shadow(vec![p.shadow()])
            .child(icon(if self.0.folder { "folder" } else { "globe" }, 15.).text_color(p.accent))
            .child(ellipsis(self.0.title.clone()))
    }
}

fn placement(bounds: Rect, position: Pos, tile: bool, folder: bool) -> DropTarget {
    if tile {
        return if position.x < bounds.center().x {
            DropTarget::Before
        } else {
            DropTarget::After
        };
    }
    let y = f32::from(position.y - bounds.top()) / f32::from(bounds.size.height).max(1.);
    if folder && (0.22..0.78).contains(&y) {
        DropTarget::Inside
    } else if y < 0.5 {
        DropTarget::Before
    } else {
        DropTarget::After
    }
}

impl Browser {
    pub(super) fn pickup(
        &self,
        element: Stateful<Div>,
        row: &Row,
        tile: bool,
        map: Option<Arc<selection::Batch>>,
        cx: &mut Cx,
    ) -> Stateful<Div> {
        let id = row.id.clone();
        let folder = row.folder;
        let batch = self.batch(&id);
        let grid = self.layout.as_ref().map(|layout| layout.grid_id.as_str());
        let compatible = |tab: &Row| !tab.split || Some(tab.grid_id.as_str()) == grid;
        let can_dock = !folder
            && !tile
            && compatible(row)
            && (batch.is_none()
                || (!self
                    .sidebar
                    .essentials
                    .iter()
                    .any(|r| self.selection.contains(&r.id))
                    && !self
                        .sidebar
                        .rows
                        .iter()
                        .any(|r| self.selection.contains(&r.id) && !compatible(r))));
        let theme = self.theme;
        let browser = cx.weak_entity();
        element.on_drag(
            Drag {
                seen: RefCell::new(Pickup {
                    pick: TabPick::from(row),
                    space: self.sidebar.space_id.clone(),
                }),
                title: batch
                    .as_ref()
                    .or(map.as_ref())
                    .map(|set| format!("{} tabs", set.picks.len()))
                    .unwrap_or_else(|| row.title.clone()),
                source: Arc::downgrade(&self.core),
                folder,
                can_dock,
                batch,
                map,
                layout: self.layout.as_ref().map(|l| l.revision.clone()),
                theme,
            },
            move |d, pt, _, cx| {
                if d.folder
                    && let Some(entity) = browser.upgrade()
                {
                    d.capture_folder(entity.read(cx));
                }
                cx.new(|_| Ghost(d.clone(), pt))
            },
        )
    }

    pub(super) fn reorder_target(
        &self,
        element: Stateful<Div>,
        first: &Row,
        last: &Row,
        tile: bool,
        cx: &mut Cx,
    ) -> Stateful<Div> {
        let folder = first.folder;
        let theme = self.theme;
        let before = first.id.clone();
        let after = last.id.clone();
        let grid = first.split.then(|| first.grid_id.clone());
        let accepts = move |d: &Drag| {
            !d.includes(&before)
                && !d.includes(&after)
                && !(tile && d.folder)
                && !grid
                    .as_ref()
                    .is_some_and(|id| d.seen.borrow().pick.grid_ids.contains(id))
        };
        let first = first.id.clone();
        let last = last.id.clone();
        let over = accepts.clone();
        let bounds = Rc::new(Cell::new(Rect::default()));
        let painted = bounds.clone();
        let shared = bounds.clone();
        element
            .relative()
            .child(
                canvas(
                    move |b, _, _| {
                        painted.set(b);
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .inset_0(),
            )
            .drag_over::<Drag>(move |style, d, w, _| {
                if !over(d) {
                    return style;
                }
                let mode = placement(shared.get(), w.mouse_position(), tile, folder);
                match (tile, mode) {
                    (_, DropTarget::Inside) => style.bg(theme.field).border_color(theme.accent),
                    (true, DropTarget::Before) => style.border_l_2().border_color(theme.accent),
                    (true, _) => style.border_r_2().border_color(theme.accent),
                    (false, DropTarget::Before) => style.border_t_2().border_color(theme.accent),
                    _ => style.border_b_2().border_color(theme.accent),
                }
            })
            .on_drop(cx.listener(move |this, d: &Drag, w, cx| {
                if !d.here(this) || !accepts(d) {
                    return;
                }
                let target = placement(bounds.get(), w.mouse_position(), tile, folder);
                let anchor = if matches!(target, DropTarget::After) {
                    &last
                } else {
                    &first
                };
                this.run(d.place(target, anchor), w, cx);
            }))
    }
    pub(super) fn destination(
        &self,
        el: Stateful<Div>,
        target: DropTarget,
        anchor: String,
        cx: &mut Cx,
    ) -> Stateful<Div> {
        let p = self.theme;
        let allowed = move |d: &Drag| !d.folder || !matches!(target, DropTarget::Essentials);
        el.drag_over::<Drag>(move |s, d, _, _| {
            if allowed(d) {
                s.bg(Rgba {
                    a: 0.23,
                    ..p.accent
                })
            } else {
                s
            }
        })
        .on_drop(cx.listener(move |this, d: &Drag, w, cx| {
            if d.here(this) && allowed(d) {
                this.run(d.place(target, &anchor), w, cx);
            }
        }))
    }
}

#[derive(Debug)]
pub(super) struct PaneDrop {
    picks: Vec<TabPick>,
    target: TabPick,
    expected: Option<String>,
    edge: SplitEdge,
}

fn edge_at(bounds: Rect, pos: Pos) -> Option<SplitEdge> {
    split_edge(
        f32::from(pos.x - bounds.left()) / f32::from(bounds.size.width),
        f32::from(pos.y - bounds.top()) / f32::from(bounds.size.height),
    )
}

impl Drag {
    fn can_split(&self, target: &str, revision: Option<&str>) -> bool {
        self.can_dock
            && self.layout.as_deref() == revision
            && (!self.seen.borrow().is(target) || self.batch.is_some())
    }
    fn picks(&self) -> Vec<TabPick> {
        self.batch
            .as_ref()
            .map(|set| set.picks.clone())
            .unwrap_or_else(|| vec![self.seen.borrow().pick.clone()])
    }
}

impl Browser {
    pub(super) fn split_zone(&self, id: &str, bounds: Rect, cx: &mut Cx) -> Option<Stateful<Div>> {
        if self.presenting()
            || self.preview.is_some()
            || self.sidebar.locked
            || self.sidebar.essentials.iter().any(|r| r.id == id)
        {
            return None;
        }
        let target = TabPick::from(self.row(id)?);
        let mut zone = place(bounds).id(format!("split-zone-{id}")).occlude();
        let accent = self.theme.accent;
        let width = f32::from(bounds.size.width);
        let height = f32::from(bounds.size.height);
        use SplitEdge::*;
        for (edge, x, y, w, h) in [
            (Left, 0., 0., width / 2., height),
            (Right, width / 2., 0., width / 2., height),
            (Top, 0., 0., width, height / 2.),
            (Bottom, 0., height / 2., width, height / 2.),
        ] {
            let other = id.to_string();
            let revision = self.layout.as_ref().map(|l| l.revision.clone());
            zone = zone.child(
                place(rect(x + 3., y + 3., (w - 6.).max(0.), (h - 6.).max(0.)))
                    .id(format!("split-{edge:?}-{id}"))
                    .rounded(px(9.))
                    .border_2()
                    .border_color(transparent_black())
                    .drag_over::<Drag>(move |s, d, w, _| {
                        if d.can_split(&other, revision.as_deref())
                            && edge_at(bounds, w.mouse_position()) == Some(edge)
                        {
                            s.bg(Rgba { a: 0.24, ..accent })
                                .border_color(accent)
                                .shadow(vec![BoxShadow {
                                    color: rgba(0xffffffbd).into(),
                                    offset: point(px(0.), px(0.)),
                                    blur_radius: px(1.),
                                    spread_radius: px(1.25),
                                    inset: false,
                                }])
                        } else {
                            s
                        }
                    }),
            );
        }
        Some(zone.on_drop(cx.listener(move |this, d: &Drag, w, cx| {
            if d.here(this)
                && d.can_split(
                    &target.id,
                    this.layout.as_ref().map(|l| l.revision.as_str()),
                )
                && let Some(edge) = edge_at(bounds, w.mouse_position())
            {
                this.run(
                    Op::Dock(Arc::new(PaneDrop {
                        picks: d.picks(),
                        target: target.clone(),
                        expected: d.layout.clone(),
                        edge,
                    })),
                    w,
                    cx,
                );
            }
        })))
    }

    pub(super) fn dock_tabs(&mut self, drop: &PaneDrop, cx: &mut Cx) {
        match self.core.split_at(
            self.sidebar.space_id.clone(),
            drop.picks.clone(),
            drop.target.clone(),
            drop.expected.clone(),
            drop.edge,
        ) {
            Ok(()) => {
                self.update_side(cx);
                self.select(drop.target.id.clone(), cx);
            }
            Err(e) => self.tell(e.to_string()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{DropTarget, LabError, Pickup, Session, placement, point, px, rect};

    #[test]
    fn a_pickup_keeps_a_tab_in_a_split_made_after_it() {
        let dir = tempfile::tempdir().unwrap();
        let core = Session::desktop(dir.path(), None).unwrap();
        let work = core.create_space("Work".into()).unwrap();
        let [a, b, c] = ["a", "b", "c"].map(|name| {
            core.open_url(String::new(), format!("https://{name}.test/"))
                .unwrap()
                .id
        });
        let pick = |id: &str| {
            let side = core.sidebar();
            let row = side.rows.iter().find(|row| row.id == id).unwrap();
            Pickup::of(row, &side)
        };

        // The menu opened, or the drag began, before another device split the tab.
        let early = pick(&a);
        core.split_tabs(a.clone(), b.clone(), false).unwrap();
        for (to, anchor) in [
            (DropTarget::Space, work.as_str()),
            (DropTarget::Essentials, ""),
        ] {
            assert!(matches!(
                early.place(&core, to, anchor),
                Err(LabError::Changed)
            ));
        }
        assert_eq!(core.layout(a.clone()).unwrap().panes.len(), 2);
        assert!(core.workspace(work.clone()).rows.is_empty());

        // A reorder keeps the split together, so it still goes through.
        early.place(&core, DropTarget::After, &c).unwrap();
        assert_eq!(core.layout(a.clone()).unwrap().panes.len(), 2);

        // The user saw this split and can take the tab out of it.
        pick(&a).place(&core, DropTarget::Space, &work).unwrap();
        assert!(core.layout(b).is_none());

        // An ordinary tab moves as before.
        pick(&c).place(&core, DropTarget::Space, &work).unwrap();
        let moved = core.workspace(work).rows;
        assert_eq!(moved.len(), 2);
        assert!(moved.iter().any(|row| row.id == a));
        assert!(moved.iter().any(|row| row.id == c));
    }

    #[test]
    fn a_folder_pickup_only_leaves_splits_seen_in_its_subtree() {
        let dir = tempfile::tempdir().unwrap();
        let core = Session::desktop(dir.path(), None).unwrap();
        let work = core.create_space("Work".into()).unwrap();
        let outer = core
            .folder_with_tabs(String::new(), String::new(), "Outer".into(), vec![])
            .unwrap();
        let inner = core
            .folder_with_tabs(String::new(), outer.clone(), "Inner".into(), vec![])
            .unwrap();
        let [a, b, c, d] = ["a", "b", "c", "d"].map(|name| {
            core.open_url(String::new(), format!("https://{name}.test/"))
                .unwrap()
                .id
        });
        core.relocate(a.clone(), DropTarget::Inside, outer.clone())
            .unwrap();
        core.relocate(c.clone(), DropTarget::Inside, inner).unwrap();
        let pick = || {
            let side = core.sidebar();
            let row = side.rows.iter().find(|row| row.id == outer).unwrap();
            Pickup::of(row, &side)
        };
        core.split_tabs(a, b, false).unwrap();
        let early = pick();
        core.split_tabs(c, d, false).unwrap();
        assert!(matches!(
            early.place(&core, DropTarget::Space, &work),
            Err(LabError::Changed)
        ));
        pick().place(&core, DropTarget::Space, &work).unwrap();
        assert_eq!(core.workspace(work).rows.len(), 4);
    }

    #[test]
    fn drag_into_a_folder_or_reorder_before_and_after_it() {
        let b = rect(10., 110., 212., 34.);
        for (dy, expected) in [
            (2., DropTarget::Before),
            (17., DropTarget::Inside),
            (32., DropTarget::After),
        ] {
            let target = placement(b, point(px(50.), px(110. + dy)), false, true);
            assert_eq!(
                std::mem::discriminant(&expected),
                std::mem::discriminant(&target)
            );
        }
        assert!(matches!(
            placement(b, b.center(), false, false),
            DropTarget::After
        ));
        assert!(matches!(
            placement(b, point(px(24.), px(121.)), true, false),
            DropTarget::Before
        ));
    }
}
