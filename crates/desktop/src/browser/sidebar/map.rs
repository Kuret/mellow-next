//! A split stays one list item, but every leaf remains a real tab.
use super::*;

#[derive(Debug, PartialEq)]
pub(super) struct Map {
    cells: Vec<(usize, Rect)>,
    pub height: f32,
    first: usize,
    last: usize,
}

// Preserve unequal splits where possible. Clamp the cuts as a group so
// even a narrow leaf has room for a favicon and a pointer target.
fn cuts(points: impl Iterator<Item = f32>, length: f32, min: f32) -> Vec<(f32, f32)> {
    let mut points = points.collect::<Vec<_>>();
    points.sort_by(f32::total_cmp);
    points.dedup_by(|a, b| (*a - *b).abs() < 0.00001);
    let n = points.len();
    let step = min.min((length / (n - 1) as f32).floor());
    let mut prev = -step;
    points
        .into_iter()
        .enumerate()
        .map(|(i, f)| {
            let v = (f * length)
                .round()
                .min(length - step * (n - 1 - i) as f32)
                .max(prev + step);
            prev = v;
            (f, v)
        })
        .collect()
}
fn at(edges: &[(f32, f32)], x: f32) -> f32 {
    edges
        .iter()
        .find(|(f, _)| (*f - x).abs() < 0.00001)
        .unwrap()
        .1
}
impl Map {
    pub fn new(side: &Sidebar, ids: &[usize], layout: Layout, width: f32) -> Option<Self> {
        let first = &side.rows[ids[0]];
        // Never pull a hidden tab out of a folder, or project a newer layout
        // over a sidebar snapshot that hasn't received its update yet.
        if ids.len() < 2
            || ids.len() != layout.panes.len()
            || first.grid_id != layout.grid_id
            || ids.iter().any(|&i| {
                side.rows[i].parent_id != first.parent_id
                    || side.rows[i].recovered != first.recovered
            })
        {
            return None;
        }
        let mut rows = ids.to_vec();
        rows.sort_by_key(|&i| side.rows[i].pane_index);
        let x = cuts(
            layout.panes.iter().flat_map(|p| [p.left, p.left + p.width]),
            width,
            36.,
        );
        let ys = || layout.panes.iter().flat_map(|p| [p.top, p.top + p.height]);
        let height = (cuts(ys(), 1., 0.).len() - 1) as f32 * 36.;
        let y = cuts(ys(), height, 30.);
        let mut cells = Vec::new();
        for (i, p) in rows.into_iter().zip(layout.panes) {
            if side.rows[i].id != p.tab {
                return None;
            }
            let left = at(&x, p.left);
            let top = at(&y, p.top);
            let w = at(&x, p.left + p.width) - left;
            if w < 26. {
                return None;
            }
            cells.push((
                i,
                rect(
                    left + 1.,
                    top + 1.,
                    w - 2.,
                    at(&y, p.top + p.height) - top - 2.,
                ),
            ));
        }
        // The map occupies the first visible member's slot. If members
        // are interleaved with other rows, stop at the first gap so that
        // dropping below the map never skips those rows.
        let first = ids[0];
        let last = ids
            .windows(2)
            .find(|p| p[1] != p[0] + 1)
            .map_or(ids[ids.len() - 1], |p| p[0]);
        Some(Self {
            cells,
            height,
            first,
            last,
        })
    }
    pub fn cell(&self, side: &Sidebar, id: &str) -> Option<Rect> {
        self.cells
            .iter()
            .find(|(i, _)| side.rows[*i].id == id)
            .map(|p| p.1)
    }
}
impl Browser {
    pub(super) fn split_map(&self, map: &Map, cx: &mut Cx) -> Stateful<Div> {
        let selected = map.cell(&self.sidebar, &self.active).is_some();
        let p = self.theme;
        let mut frame = div()
            .relative()
            .w_full()
            .h(px(map.height))
            .rounded(px(9.))
            .bg(if selected { p.hover } else { p.field });
        let mut order: Vec<_> = map.cells.iter().map(|(index, _)| *index).collect();
        order.sort_unstable();
        let batch = self.tab_batch(
            order
                .into_iter()
                .map(|i| mellow_session::TabPick::from(&self.sidebar.rows[i]))
                .collect(),
        );
        for &(i, bounds) in &map.cells {
            let tab = self
                .list_row(
                    &self.sidebar.rows[i],
                    Some((f32::from(bounds.size.width), batch.clone())),
                    cx,
                )
                .h_full();
            frame = frame.child(place(bounds).child(tab));
        }
        let first = &self.sidebar.rows[map.first];
        self.reorder_target(
            frame.id(format!("map-{}", first.grid_id)),
            first,
            &self.sidebar.rows[map.last],
            false,
            cx,
        )
    }
}
