//! Project the mixed sidebar into GPUI's virtual list. Keep the viewport
//! anchored to an item when another device inserts or reorders tabs.
use super::*;

pub(in crate::browser) struct TabList {
    pub(super) state: ListState,
    pub(super) last_width: std::rc::Rc<std::cell::Cell<Option<Pixels>>>,
    items: Vec<LineItem>,
    height: f32,
    space: String,
    columns: usize,
    width: u16,
    copies: Vec<String>,
    revision: Option<u64>,
    reveal: Option<String>,
}

#[derive(Debug, PartialEq)]
enum Kind {
    Tiles(usize),
    Space,
    Tab(usize),
    Map(map::Map),
    Recovered,
    LocalHeading,
    Local,
}

#[derive(Debug, PartialEq)]
struct LineItem {
    id: String,
    kind: Kind,
    height: f32,
}

impl LineItem {
    fn new(id: &str, kind: Kind, height: f32) -> Self {
        Self {
            id: id.into(),
            kind,
            height,
        }
    }
}

/// Parents precede children in the projected tree, including recovered rows.
pub(in crate::browser) fn expand_path(
    rows: &[Row],
    id: &str,
    closed: &mut HashSet<String>,
) -> bool {
    if closed.is_empty() {
        return false;
    }
    let mut next = id;
    let mut changed = false;
    for row in rows.iter().rev() {
        if row.id == next {
            next = &row.parent_id;
            if next.is_empty() {
                break;
            }
            changed |= closed.remove(next);
        }
    }
    changed
}

fn lines(
    core: &Session,
    width: u16,
    side: &Sidebar,
    columns: usize,
    closed: &HashSet<String>,
    copies: &[String],
) -> Vec<LineItem> {
    let mut items = Vec::with_capacity(
        side.essentials.len().div_ceil(columns) + side.rows.len() + 3 + copies.len(),
    );
    for first in (0..side.essentials.len()).step_by(columns) {
        let last = first + columns >= side.essentials.len();
        items.push(LineItem::new(
            &side.essentials[first].id,
            Kind::Tiles(first),
            if last { 48. } else { 45. },
        ));
    }
    items.push(LineItem::new("space", Kind::Space, 34.));
    let mut grids: HashMap<&str, Vec<usize>> = HashMap::new();
    for (i, row) in side.rows.iter().enumerate().filter(|(_, r)| r.split) {
        grids.entry(&row.grid_id).or_default().push(i);
    }
    let mut grouped = HashSet::new();
    let mut skip = None;
    let mut recovered = false;
    for (i, row) in side.rows.iter().enumerate() {
        if skip.is_some_and(|depth| row.depth > depth) {
            continue;
        }
        skip = (row.folder && closed.contains(&row.id)).then_some(row.depth);
        if row.recovered && !recovered {
            items.push(LineItem::new("recovered", Kind::Recovered, 28.));
            recovered = true;
        }
        if row.split {
            if grouped.contains(&row.grid_id) {
                continue;
            }
            if let Some(ids) = grids.remove(row.grid_id.as_str())
                && let Some(layout) = core.layout(row.id.clone())
                && let Some(map) = map::Map::new(side, &ids, layout, f32::from(width) - 18.)
            {
                grouped.insert(row.grid_id.clone());
                let height = map.height;
                items.push(LineItem::new(&row.id, Kind::Map(map), height));
                continue;
            }
        }
        items.push(LineItem::new(&row.id, Kind::Tab(i), 36.));
    }
    if !copies.is_empty() {
        items.push(LineItem::new("local", Kind::LocalHeading, 30.));
        items.extend(copies.iter().map(|id| LineItem::new(id, Kind::Local, 40.)));
    }
    items
}

impl Default for TabList {
    fn default() -> Self {
        Self {
            state: ListState::new(0, ListAlignment::Top, px(72.)),
            last_width: Default::default(),
            items: vec![],
            height: 0.,
            space: String::new(),
            columns: 4,
            width: 0,
            copies: vec![],
            revision: None,
            reveal: None,
        }
    }
}

impl TabList {
    pub(in crate::browser) fn invalidate(&mut self) {
        self.revision = None;
    }

    pub(in crate::browser) fn reveal(&mut self, id: &str) {
        self.reveal = (!id.is_empty()).then(|| id.to_owned());
    }

    fn rebuild(
        &mut self,
        core: &Session,
        side: &Sidebar,
        width: u16,
        closed: &HashSet<String>,
        copies: Vec<String>,
        revision: u64,
    ) {
        let columns = if width >= 286 { 5 } else { 4 };
        if self.revision == Some(revision)
            && self.space == side.space_id
            && self.width == width
            && self.copies == copies
        {
            return;
        }
        self.revision = Some(revision);
        self.width = width;
        self.columns = columns;
        self.copies = copies;
        let next = lines(core, width, side, columns, closed, &self.copies);
        if self.space == side.space_id && next == self.items {
            return;
        }
        let previous = self.state.logical_scroll_top();
        let same_space = self.space == side.space_id;
        let anchor = self
            .items
            .get(previous.item_ix)
            .filter(|_| same_space && previous.item_ix > 0)
            .map(|row| &row.id);
        let top = anchor.map(|id| {
            let item_ix = next
                .iter()
                .position(|row| row.id == *id)
                .unwrap_or_else(|| previous.item_ix.min(next.len() - 1));
            ListOffset {
                item_ix,
                offset_in_item: previous.offset_in_item,
            }
        });
        self.space.clone_from(&side.space_id);
        self.height = next.iter().map(|b| b.height).sum();
        self.items = next;
        self.state
            .reset_with_uniform_height(self.items.len(), px(36.));
        if let Some(position) = top {
            self.state.scroll_to(position);
        }
    }

    fn line_of(&self, side: &Sidebar, id: &str) -> Option<usize> {
        self.items.iter().position(|item| match item.kind {
            Kind::Tiles(first) => side
                .essentials
                .iter()
                .skip(first)
                .take(self.columns)
                .any(|tile| tile.id == id),
            Kind::Map(ref map) => map.cell(side, id).is_some(),
            _ => item.id == id,
        })
    }

    /// A point on the row as it was last drawn, for a menu opened from the
    /// keyboard. None while the row is folded away or scrolled out of view.
    pub(in crate::browser) fn anchor(&self, side: &Sidebar, id: &str) -> Option<Pos> {
        let index = self.line_of(side, id)?;
        let mut row = self.state.bounds_for_item(index)?;
        if let Kind::Map(ref map) = self.items[index].kind {
            let cell = map.cell(side, id)?;
            row = Bounds::new(row.origin + cell.origin, cell.size);
        }
        let view = self.state.viewport_bounds();
        (row.top() < view.bottom() && row.bottom() > view.top()).then(|| {
            point(
                row.left() + px(24.),
                row.bottom().min(view.bottom()) - px(4.),
            )
        })
    }

    fn scroll_if_requested(&mut self, side: &Sidebar) {
        let Some(id) = self.reveal.take() else { return };
        if let Some(index) = self.line_of(side, &id) {
            if self.state.viewport_bounds().size.height <= px(0.) {
                // Initial restoration has no measured viewport yet.
                self.state.scroll_to(ListOffset {
                    item_ix: index.saturating_sub(2),
                    ..Default::default()
                });
            } else {
                self.state.scroll_to_reveal_item(index);
            }
        }
    }
}

impl Browser {
    fn line_element(&self, index: usize, cx: &mut Cx) -> AnyElement {
        let Some(item) = self.tab_list.items.get(index) else {
            return div().into_any_element();
        };
        let frame = vbox().w_full().h(px(item.height));
        let p = self.theme;
        match item.kind {
            Kind::Tiles(first) => {
                let columns = self.tab_list.columns;
                let width = f32::from(self.prefs.sidebar_width);
                let tile = ((width - 18. - 5. * (columns - 1) as f32) / columns as f32).floor();
                let mut row = hbox().gap(px(5.));
                for entry in self.sidebar.essentials.iter().skip(first).take(columns) {
                    row = row.child(self.tile(entry, tile, cx));
                }
                frame.child(row)
            }
            Kind::Space => frame.child(self.space_heading(cx)),
            Kind::Tab(i) => frame.child(self.list_row(&self.sidebar.rows[i], None, cx)),
            Kind::Map(ref map) => frame.child(self.split_map(map, cx)),
            Kind::Recovered => frame.child(caption("Recovered", p.quiet).px(px(10.)).mt(px(8.))),
            Kind::LocalHeading => frame.child(
                caption("Recovered on this device", p.quiet)
                    .px(px(10.))
                    .mt(px(10.)),
            ),
            Kind::Local => frame.when_some(self.pages.get(&item.id), |el, page| {
                el.child(self.detached_row(&item.id, page, cx))
            }),
        }
        .into_any_element()
    }

    pub(super) fn scrolling_tabs(&mut self, cx: &mut Cx) -> Div {
        let copies = self
            .recovered()
            .into_iter()
            .map(|(id, _)| id.clone())
            .collect();
        self.tab_list.rebuild(
            &self.core,
            &self.sidebar,
            self.prefs.sidebar_width,
            &self.closed,
            copies,
            self.revision,
        );
        self.tab_list.scroll_if_requested(&self.sidebar);
        let state = self.tab_list.state.clone();
        let render = cx.processor(|this, index, _, cx| this.line_element(index, cx));
        vbox()
            .flex_1()
            .min_h_0()
            .mt(px(7.))
            .py(px(2.))
            .child(
                vbox()
                    .h(px(self.tab_list.height))
                    .min_h_0()
                    .w_full()
                    .relative()
                    .child(list(state, render).flex_1().w_full())
                    .child(self.tab_list.scrollbar(self.theme, cx)),
            )
            .child(self.new_tab_row(cx))
            .child(window_grip().flex_1().min_h_0().w_full())
    }
}
#[cfg(test)]
mod tests {
    use super::{DropTarget, Edit, HashSet, Kind, ListOffset, Session, TabList, expand_path, px};

    fn tab(core: &Session, name: &str) -> String {
        core.open_url(String::new(), format!("https://example.test/{name}"))
            .unwrap()
            .id
    }

    fn folder(core: &Session, name: &str) -> String {
        core.perform(Edit::NewFolder, String::new(), name.to_owned())
            .unwrap()
    }

    #[test]
    fn a_reorder_preserves_the_top_row_and_fraction_even_after_an_insertion() {
        let home = tempfile::tempdir().unwrap();
        let core = Session::desktop(home.path(), None).unwrap();
        let first = tab(&core, "one");
        let anchor = tab(&core, "two");
        tab(&core, "three");
        let mut list = TabList::default();
        let side = core.workspace(String::new());
        list.rebuild(&core, &side, 260, &HashSet::new(), vec![], 1);
        assert_eq!(list.items[2].id, anchor);
        list.state.scroll_to(ListOffset {
            item_ix: 2,
            offset_in_item: px(8.),
        });
        let moved = tab(&core, "four");
        core.relocate(moved, DropTarget::Before, first).unwrap();
        list.rebuild(
            &core,
            &core.workspace(String::new()),
            260,
            &HashSet::new(),
            vec![],
            2,
        );
        let top = list.state.logical_scroll_top();
        assert_eq!(top.item_ix, 3);
        assert_eq!(list.items[top.item_ix].id, anchor);
        assert_eq!(top.offset_in_item, px(8.));
        let other = core.create_space("Another".into()).unwrap();
        list.rebuild(
            &core,
            &core.workspace(other),
            260,
            &HashSet::new(),
            vec![],
            3,
        );
        assert_eq!(list.state.logical_scroll_top(), ListOffset::default());
    }

    #[test]
    fn keyboard_selection_unfolds_only_ancestors_and_finds_any_tile() {
        let home = tempfile::tempdir().unwrap();
        let core = Session::desktop(home.path(), None).unwrap();
        let outer = folder(&core, "A");
        let inner = folder(&core, "B");
        let other = folder(&core, "C");
        let page = tab(&core, "nested");
        core.relocate(inner.clone(), DropTarget::Inside, outer.clone())
            .unwrap();
        core.relocate(page.clone(), DropTarget::Inside, inner.clone())
            .unwrap();
        for n in 0..6 {
            core.relocate(
                tab(&core, &format!("tile{n}")),
                DropTarget::Essentials,
                String::new(),
            )
            .unwrap();
        }
        let side = core.workspace(String::new());
        let mut list = TabList::default();
        let mut closed = HashSet::from([outer, inner, other.clone()]);
        list.rebuild(&core, &side, 260, &closed, vec![], 1);
        assert_eq!(list.items.len(), 5);
        assert!(!list.items.iter().any(|r| r.id == page));
        assert!(expand_path(&side.rows, &page, &mut closed));
        assert_eq!(closed, HashSet::from([other]));
        list.invalidate();
        list.rebuild(&core, &side, 260, &closed, vec![], 1);
        assert!(list.items.iter().any(|r| r.id == page));
        list.rebuild(&core, &side, 300, &closed, vec!["local-2".into()], 1);
        assert_eq!(list.items[1].kind, Kind::Tiles(5));
        assert_eq!(list.items.last().unwrap().kind, Kind::Local);
        list.reveal(&side.essentials[4].id);
        list.scroll_if_requested(&side);
        assert_eq!(list.state.logical_scroll_top(), ListOffset::default());
    }

    #[test]
    fn three_tabs_share_one_row_with_the_nested_split_on_the_right() {
        let home = tempfile::tempdir().unwrap();
        let core = Session::desktop(home.path(), None).unwrap();
        let a = tab(&core, "left");
        let b = tab(&core, "top");
        let c = tab(&core, "bottom");
        core.split_tabs(a.clone(), b.clone(), false).unwrap();
        core.split_tabs(b.clone(), c.clone(), true).unwrap();
        let mut list = TabList::default();
        let side = core.workspace(String::new());
        list.rebuild(&core, &side, 270, &HashSet::new(), vec![], 1);
        assert_eq!(list.items.len(), 2);
        for id in [&a, &b, &c] {
            assert_eq!(list.line_of(&side, id), Some(1));
        }
        let Kind::Map(map) = &list.items[1].kind else {
            panic!()
        };
        let [a, b, c] = [a, b, c].map(|id| map.cell(&side, &id).unwrap());
        assert!(a.right() < b.left() && b.bottom() < c.top());
        assert_eq!(a.top(), b.top());
        assert_eq!(a.bottom(), c.bottom());
        assert_eq!(b.left(), c.left());
    }
}
