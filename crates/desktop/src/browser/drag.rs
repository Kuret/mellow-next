use super::*;
use mellow_session::{SplitEdge, TabPick, split_edge};
use std::{cell::Cell, rc::Rc};

#[derive(Clone)]
struct Drag {
    id: String,
    position: String,
    batch: Option<Arc<selection::Batch>>,
    source: std::sync::Weak<Session>,
    space: String,
    title: String,
    folder: bool,
    can_dock: bool,
    layout: Option<String>,
    theme: Theme,
}
impl Drag {
    fn here(&self, browser: &Browser) -> bool {
        self.space == browser.sidebar.space_id && self.source.ptr_eq(&Arc::downgrade(&browser.core))
    }

    fn includes(&self, id: &str) -> bool {
        self.id == id || self.batch.as_ref().is_some_and(|set| set.contains(id))
    }

    fn place(&self, placement: DropTarget, anchor: &str) -> Op {
        if let Some(set) = &self.batch {
            return Op::PlaceSelected(set.clone(), placement, anchor.into());
        }
        Op::Place {
            id: self.id.clone(),
            position: self.position.clone(),
            space: self.space.clone(),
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
    pub(super) fn movable(
        &self,
        element: Stateful<Div>,
        row: &Row,
        tile: bool,
        cx: &mut Cx,
    ) -> Stateful<Div> {
        let id = row.id.clone();
        let other = id.clone();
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
            .on_drag(
                Drag {
                    id: id.clone(),
                    position: row.position_id.clone(),
                    space: self.sidebar.space_id.clone(),
                    title: batch
                        .as_ref()
                        .map(|set| format!("{} tabs", set.picks.len()))
                        .unwrap_or_else(|| row.title.clone()),
                    source: Arc::downgrade(&self.core),
                    folder,
                    can_dock,
                    batch,
                    layout: self.layout.as_ref().map(|l| l.revision.clone()),
                    theme,
                },
                |d, pt, _, cx| cx.new(|_| Ghost(d.clone(), pt)),
            )
            .drag_over::<Drag>(move |style, d, w, _| {
                if d.includes(&other) || tile && d.folder {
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
                if !d.here(this) || d.includes(&id) || tile && d.folder {
                    return;
                }
                let target = placement(bounds.get(), w.mouse_position(), tile, folder);
                this.run(d.place(target, &id), w, cx);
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
            && (self.id != target || self.batch.is_some())
    }
    fn picks(&self) -> Vec<TabPick> {
        self.batch
            .as_ref()
            .map(|set| set.picks.clone())
            .unwrap_or_else(|| {
                vec![TabPick {
                    id: self.id.clone(),
                    position_id: self.position.clone(),
                }]
            })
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
    use super::{DropTarget, placement, point, px, rect};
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
