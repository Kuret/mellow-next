use super::*;
use mellow_session::{LabError, SplitEdge, TabPick};

#[derive(Default)]
pub(super) struct Selection {
    marked: HashSet<String>,
    anchor: Option<String>,
}

impl Selection {
    pub fn clear(&mut self) -> bool {
        self.anchor = None;
        let any = !self.marked.is_empty();
        self.marked.clear();
        any
    }

    pub fn contains(&self, id: &str) -> bool {
        self.marked.contains(id)
    }

    fn extend(&mut self, order: &[&str], active: &str, clicked: &str, range: bool, additive: bool) {
        let Some(end) = order.iter().position(|v| *v == clicked) else {
            return;
        };
        let start = self
            .anchor
            .as_deref()
            .and_then(|id| order.iter().position(|v| *v == id))
            .or_else(|| order.iter().position(|v| *v == active));
        if range {
            let from = start.unwrap_or(end);
            if !additive {
                self.marked.clear();
            }
            self.anchor = Some(order[from].into());
            self.marked.extend(
                order[from.min(end)..=from.max(end)]
                    .iter()
                    .map(|id| id.to_string()),
            );
        } else {
            if self.marked.is_empty() && active != clicked && order.contains(&active) {
                self.marked.insert(active.into());
            }
            if !self.marked.remove(clicked) {
                self.marked.insert(clicked.into());
            }
            self.anchor = Some(clicked.into());
        }
    }
}

#[derive(Clone, Debug)]
pub(super) struct Batch {
    partition: Option<String>,
    space: String,
    pub picks: Vec<TabPick>,
}

impl Batch {
    pub fn contains(&self, id: &str) -> bool {
        self.picks.iter().any(|t| t.id == id)
    }
    pub fn here(&self, browser: &Browser) -> bool {
        browser.core.partition_id() == self.partition && browser.sidebar.space_id == self.space
    }
}

/// What “Split with…” saw when it opened. A peer can move the tab, change
/// its split or switch the Space before a partner is chosen.
#[derive(Clone, Debug)]
pub(super) struct SplitFrom {
    partition: Option<String>,
    space: String,
    tab: TabPick,
    layout: Option<String>,
}

impl SplitFrom {
    pub fn seen(core: &Session, side: &Sidebar, id: &str) -> Option<Self> {
        let row = side.rows.iter().find(|r| !r.folder && r.id == id)?;
        let layout = if row.split {
            let shown = core
                .layout(id.into())
                .filter(|l| l.grid_id == row.grid_id)?;
            Some(shown.revision)
        } else {
            None
        };
        Some(Self {
            partition: core.partition_id(),
            space: side.space_id.clone(),
            tab: TabPick::from(row),
            layout,
        })
    }

    pub fn is(&self, id: &str) -> bool {
        self.tab.id == id
    }

    /// The session rejects a moved tab or an edited grid. The partner is
    /// taken from the rows on screen when it was chosen.
    pub fn finish(
        &self,
        core: &Session,
        side: &Sidebar,
        partner: TabPick,
        stacked: bool,
    ) -> Result<(), LabError> {
        if core.partition_id() != self.partition || side.space_id != self.space {
            return Err(LabError::Changed);
        }
        core.split_at(
            self.space.clone(),
            vec![partner],
            self.tab.clone(),
            self.layout.clone(),
            if stacked {
                SplitEdge::Bottom
            } else {
                SplitEdge::Right
            },
        )
    }
}

impl Browser {
    fn visible_tabs(&self) -> Vec<&str> {
        let mut order: Vec<_> = self
            .sidebar
            .essentials
            .iter()
            .map(|r| r.id.as_str())
            .collect();
        let mut hidden = None;
        for row in &self.sidebar.rows {
            if hidden.is_some_and(|depth| row.depth > depth) {
                continue;
            }
            hidden = (row.folder && self.closed.contains(&row.id)).then_some(row.depth);
            if !row.folder {
                order.push(&row.id);
            }
        }
        order
    }

    pub(super) fn check_selection(&mut self) {
        if self.selection.marked.is_empty() {
            return;
        }
        let still_visible: HashSet<_> = self
            .visible_tabs()
            .into_iter()
            .filter(|id| self.selection.contains(id))
            .map(String::from)
            .collect();
        self.selection.marked = still_visible;
    }

    pub(super) fn click_tab(&mut self, id: &str, event: &ClickEvent, w: &mut Window, cx: &mut Cx) {
        let mods = event.modifiers();
        let add = if cfg!(target_os = "macos") {
            mods.platform
        } else {
            mods.control
        };
        if !add && !mods.shift {
            self.run(Op::Select(id.into()), w, cx);
            return;
        }
        self.focus.focus(w, cx);
        self.dismiss();
        let mut selection = std::mem::take(&mut self.selection);
        selection.extend(&self.visible_tabs(), &self.active, id, mods.shift, add);
        self.selection = selection;
        cx.stop_propagation();
        cx.notify();
    }

    pub(super) fn batch(&self, id: &str) -> Option<Arc<Batch>> {
        if self.selection.marked.len() < 2 || !self.selection.contains(id) {
            return None;
        }
        let picks = self
            .sidebar
            .essentials
            .iter()
            .chain(&self.sidebar.rows)
            .filter(|r| self.selection.contains(&r.id) && !r.folder)
            .map(TabPick::from)
            .collect();
        Some(self.tab_batch(picks))
    }

    pub(super) fn tab_batch(&self, picks: Vec<TabPick>) -> Arc<Batch> {
        Arc::new(Batch {
            partition: self.core.partition_id(),
            space: self.sidebar.space_id.clone(),
            picks,
        })
    }

    pub(super) fn tab_context(&mut self, id: &str, w: &mut Window, cx: &mut Cx) {
        let panel = if let Some(set) = self.batch(id) {
            Panel::Selected(set)
        } else {
            self.selection.clear();
            Panel::Tab(id.into())
        };
        self.run(Op::Menu(panel), w, cx);
    }

    pub(super) fn selected_items(&self, set: &Arc<Batch>, folders: bool) -> Vec<Entry> {
        if !set.here(self) {
            return vec![];
        }
        let mut items = vec![];
        if !folders && !self.sidebar.essentials.iter().any(|r| set.contains(&r.id)) {
            items.push(Entry::new(
                "columns-2",
                "Split side by side",
                Op::SplitSelected(set.clone(), false),
            ));
            items.push(Entry::new(
                "rows-2",
                "Split top and bottom",
                Op::SplitSelected(set.clone(), true),
            ));
        }
        items.push(Entry::new(
            "folder-plus",
            "New folder with selection…",
            Op::Sheet(Sheet::Group(set.clone())),
        ));
        if folders {
            for row in self.sidebar.rows.iter().filter(|r| r.folder) {
                let mut item = Entry::new(
                    "folder",
                    row.title.clone(),
                    Op::PlaceSelected(set.clone(), DropTarget::Inside, row.id.clone()),
                );
                if let Some(parent) = self.row(&row.parent_id) {
                    item = item.note(parent.title.clone());
                }
                items.push(item);
            }
        } else {
            if self.sidebar.rows.iter().any(|r| r.folder) {
                items.push(Entry::new(
                    "folder-input",
                    "Add to folder…",
                    Op::Menu(Panel::Folders(set.clone())),
                ));
            }
            items.push(
                Entry::new("x", "Clear selection", Op::ClearSelection)
                    .gap()
                    .hint("Esc"),
            );
            items.push(
                Entry::new("x", "Close selected tabs…", Op::ReviewClose(set.clone())).danger(),
            );
        }
        items
    }

    pub(super) fn review_close(&mut self, set: &Batch, at: Pos) {
        if !set.here(self) {
            return;
        }
        match self.core.review_close(set.space.clone(), set.picks.clone()) {
            Ok(review) => self.popup(Panel::ConfirmClose(Arc::new(review)), at),
            Err(e) => self.tell(e.to_string()),
        }
    }

    pub(super) fn close_selected(&mut self, review: mellow_session::CloseReview, cx: &mut Cx) {
        if review.space != self.sidebar.space_id {
            return;
        }
        for pick in &review.picks {
            self.finish_visit(&pick.id);
        }
        match self.core.close_selected(review) {
            Ok(()) => {
                self.selection.clear();
                // Use normal reconciliation so any edits stay in Recovered.
                self.update_side(cx);
                self.saved();
            }
            Err(e) => self.tell(e.to_string()),
        }
    }

    pub(super) fn group_folder(
        &mut self,
        set: &Batch,
        title: String,
    ) -> Result<(), mellow_session::LabError> {
        if !set.here(self) {
            return Err(mellow_session::LabError::Changed);
        }
        let mut parents = set
            .picks
            .iter()
            .map(|p| self.row(&p.id).map(|r| r.parent_id.as_str()));
        let mut parent = parents.next().flatten().unwrap_or_default();
        if !parents.all(|p| p == Some(parent)) {
            parent = "";
        }
        let id = self.core.folder_with_tabs(
            set.space.clone(),
            parent.into(),
            title,
            set.picks.clone(),
        )?;
        self.finish_placement(&id);
        Ok(())
    }

    fn finish_placement(&mut self, folder: &str) {
        self.selection.clear();
        if !folder.is_empty() {
            self.closed.remove(folder);
            sidebar::expand_path(&self.sidebar.rows, folder, &mut self.closed);
            self.tab_list.invalidate();
            self.tab_list.reveal(folder);
        }
    }

    pub(super) fn move_selected(
        &mut self,
        set: &Batch,
        target: DropTarget,
        anchor: String,
        cx: &mut Cx,
    ) {
        if !set.here(self) {
            return;
        }
        match self
            .core
            .place_tabs(set.space.clone(), set.picks.clone(), target, anchor.clone())
        {
            Ok(()) => self.finish_placement(if matches!(target, DropTarget::Inside) {
                &anchor
            } else {
                ""
            }),
            Err(e) => self.tell(e.to_string()),
        }
        self.update_side(cx);
    }

    pub(super) fn split_selected(&mut self, set: &Batch, stacked: bool, cx: &mut Cx) {
        if !set.here(self) {
            return;
        }
        match self
            .core
            .split_selected(set.space.clone(), set.picks.clone(), stacked)
        {
            Ok(first) => {
                let focus = if set.contains(&self.active) {
                    self.active.clone()
                } else {
                    first
                };
                self.update_side(cx);
                self.select(focus, cx);
            }
            Err(e) => self.tell(e.to_string()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{DropTarget, HashSet, LabError, Selection, Session, SplitFrom, TabPick};

    #[test]
    fn a_split_choice_finishes_only_in_the_layout_and_space_it_opened_on() {
        let dir = tempfile::tempdir().unwrap();
        let core = Session::desktop(dir.path(), None).unwrap();
        let home = core.sidebar().space_id;
        let work = core.create_space("Work".into()).unwrap();
        let tab = |space: &str, slug: &str| {
            core.open_url(space.into(), format!("https://example.test/{slug}"))
                .unwrap()
                .id
        };
        let [a, b, c, e, f] = ["a", "b", "c", "e", "f"].map(|slug| tab(&home, slug));
        let d = tab(&work, "d");
        let here = || core.workspace(home.clone());
        let open = |id: &str| SplitFrom::seen(&core, &here(), id).unwrap();
        let partner =
            |id: &str| TabPick::from(here().rows.iter().find(|row| row.id == id).unwrap());
        let panes = |id: &str| core.layout(id.into()).map_or(0, |l| l.panes.len());
        let changed = |from: &SplitFrom, side, other: &str| {
            matches!(
                from.finish(&core, &side, partner(other), false),
                Err(LabError::Changed)
            )
        };

        // A peer splits the tab while the sheet is open. The partner must not
        // become a third pane of a layout the sheet never showed.
        let from = open(&a);
        core.split_tabs(a.clone(), c.clone(), false).unwrap();
        assert!(changed(&from, here(), &b));
        assert_eq!(panes(&a), 2);

        // Opened on that split, the choice adds a pane once.
        let from = open(&a);
        from.finish(&core, &here(), partner(&b), true).unwrap();
        assert_eq!(panes(&a), 3);
        assert!(changed(&from, here(), &e));
        assert_eq!(panes(&a), 3);

        // A peer moves the tab to another Space. Neither Space gets a split.
        let from = open(&e);
        core.relocate(e.clone(), DropTarget::Space, work.clone())
            .unwrap();
        assert!(changed(&from, here(), &f));
        assert!(changed(&from, core.workspace(work.clone()), &f));
        assert_eq!(panes(&e) + panes(&f) + panes(&d), 0);
        // The ids alone would have followed it there.
        core.split_tabs(e.clone(), d, false).unwrap();
        assert_eq!(panes(&e), 2);
    }
    #[test]
    fn selection_extends_from_the_anchor_in_either_direction() {
        let order = &["a", "b", "d", "f", "g"];
        let mut s = Selection::default();
        s.extend(order, "f", "b", true, false);
        assert_eq!(
            s.marked,
            HashSet::from(["b".into(), "d".into(), "f".into()])
        );
        s.extend(order, "f", "g", true, false);
        assert_eq!(s.marked, HashSet::from(["f".into(), "g".into()]));
        s.extend(order, "f", "a", false, true);
        s.extend(order, "f", "b", true, true);
        assert_eq!(
            s.marked,
            HashSet::from(["a".into(), "b".into(), "f".into(), "g".into()])
        );
        s.extend(order, "f", "b", false, true);
        assert!(!s.contains("b"));
        assert!(s.clear());
        assert!(!s.clear());
        s.extend(order, "d", "g", false, true);
        assert_eq!(s.marked, HashSet::from(["d".into(), "g".into()]));
    }
}
