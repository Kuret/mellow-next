use crate::{LabError, Session, TabPick, navigation::space_id, organize::ordered_tabs};
use mellow_model::{Id, Model};

/// A review belongs to one source stream, Space and exact selection. A
/// document navigation invalidates the approval. Late title updates are OK.
#[derive(Clone, Debug, Eq, PartialEq, uniffi::Record)]
pub struct CloseReview {
    pub scope: String,
    pub space: String,
    pub picks: Vec<TabPick>,
    pub navigations: Vec<String>,
    pub title: String,
    pub detail: String,
}

fn revisions(model: &Model, tabs: &[Id]) -> Vec<String> {
    tabs.iter()
        .map(|&id| model.tab(id).unwrap().url.revision.to_string())
        .collect()
}

#[uniffi::export]
impl Session {
    pub fn review_close(
        &self,
        space: String,
        picks: Vec<TabPick>,
    ) -> Result<CloseReview, LabError> {
        if self.is_protected() && !self.protected_active() {
            return Err(LabError::Locked);
        }
        let view = self.client.snapshot();
        let model = view.model.as_ref().ok_or(LabError::Locked)?;
        let space = space_id(&space)?;
        let tabs = ordered_tabs(model, space, &picks)?;
        if tabs.len() < 2 {
            return Err(LabError::Tab);
        }
        let title = format!("Close {} tabs?", tabs.len());
        let detail = if self.paired {
            "These tabs will close on all linked devices. Choose Reopen closed tab here to restore them together."
        } else {
            "Choose Reopen closed tab to restore these tabs together on this device."
        };
        Ok(CloseReview {
            scope: self.files.binding.stream.scope.to_string(),
            space: space.to_string(),
            picks: tabs
                .iter()
                .map(|id| TabPick {
                    id: id.to_string(),
                    position_id: model.nodes[id].parent.revision.to_string(),
                })
                .collect(),
            navigations: revisions(model, &tabs),
            title,
            detail: detail.into(),
        })
    }

    pub fn close_selected(&self, review: CloseReview) -> Result<(), LabError> {
        if self.is_protected() && !self.protected_active() {
            return Err(LabError::Locked);
        }
        if review.scope != self.files.binding.stream.scope.to_string() || review.picks.len() < 2 {
            return Err(LabError::Changed);
        }
        let space = space_id(&review.space)?;
        let tabs: Vec<Id> = review
            .picks
            .iter()
            .map(|pick| pick.id.parse().map_err(|_| LabError::Changed))
            .collect::<Result<_, _>>()?;
        self.client
            .close_reviewed(&tabs, |model| {
                if ordered_tabs(model, space, &review.picks)? != tabs
                    || revisions(model, &tabs) != review.navigations
                {
                    return Err(LabError::Changed.into());
                }
                Ok(())
            })
            .map(|_| ())
            .map_err(|e| e.downcast().unwrap_or(LabError::Save))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Action, DropTarget, Row, peers};

    fn setup(s: &Session, count: usize) -> Vec<Row> {
        for i in 0..count {
            s.open_url(String::new(), format!("https://example.test/{i}"))
                .unwrap();
        }
        s.sidebar().rows
    }

    fn review(s: &Session, rows: &[Row], sample: &[usize]) -> CloseReview {
        s.review_close(
            String::new(),
            sample.iter().map(|&i| (&rows[i]).into()).collect(),
        )
        .unwrap()
    }

    fn order(s: &Session) -> Vec<String> {
        s.sidebar().rows.into_iter().map(|row| row.url).collect()
    }

    #[test]
    fn individual_restore_before_group_undo_keeps_sidebar_order_after_restart() {
        for selected in [
            vec![0, 1, 2],
            vec![3, 4, 5],
            vec![1, 2, 3, 5],
            vec![0, 1, 2, 3, 4, 5],
        ] {
            let dir = tempfile::tempdir().unwrap();
            let open = || Session::desktop(dir.path(), None).unwrap();
            let s = open();
            let rows = setup(&s, 6);
            let before = order(&s);
            let confirm = review(&s, &rows, &selected);
            s.close_selected(confirm.clone()).unwrap();
            assert!(s.close_selected(confirm).is_err());
            assert_eq!(s.sidebar().rows.len(), 6 - selected.len());
            drop(s);
            let s = open();
            let saved = s.saved_tabs(String::new());
            assert_eq!(saved.len(), selected.len());
            let middle = s
                .restore_tab(String::new(), saved[1].token.clone())
                .unwrap();
            assert_eq!(middle.url, rows[selected[1]].url);
            assert_ne!(middle.id, rows[selected[1]].id);
            let shown = s.reopen(String::new()).unwrap();
            assert_eq!(
                shown.navigation_id,
                s.current_visit(shown.id.clone()).unwrap().navigation_id
            );
            assert_eq!(order(&s), before);
            assert!(s.saved_tabs(String::new()).is_empty());
            for &i in &selected {
                assert_ne!(s.sidebar().rows[i].id, rows[i].id);
            }
            assert!(s.reopen(String::new()).is_err());
        }
    }

    #[test]
    fn changed_address_or_position_cancels_the_whole_review() {
        let dir = tempfile::tempdir().unwrap();
        let s = Session::desktop(dir.path(), None).unwrap();
        let rows = setup(&s, 3);
        let picked = review(&s, &rows, &[2, 0]);
        assert_eq!(picked.picks[0].id, rows[0].id);
        s.navigate(
            rows[0].id.clone(),
            rows[0].navigation_id.clone(),
            "https://example.test/updated".into(),
        )
        .unwrap();
        assert!(matches!(s.close_selected(picked), Err(LabError::Changed)));
        let picked = review(&s, &rows, &[2, 0]);
        s.place_row(
            rows[2].id.clone(),
            rows[2].position_id.clone(),
            String::new(),
            DropTarget::Before,
            rows[0].id.clone(),
        )
        .unwrap();
        assert!(s.close_selected(picked).is_err());
        assert_eq!(s.sidebar().rows.len(), 3);
        assert!(s.saved_tabs(String::new()).is_empty());
    }

    #[test]
    fn selections_cannot_cross_a_partition_or_reopen_without_unlocking() {
        let dir = tempfile::tempdir().unwrap();
        let s = Session::desktop(dir.path(), None).unwrap();
        let child = s.create_isolated("Studio".into()).unwrap();
        let rows = setup(&child, 2);
        let picked = review(&child, &rows, &[0, 1]);
        assert!(s.close_selected(picked.clone()).is_err());
        child.close_selected(picked).unwrap();
        assert!(s.saved_tabs(String::new()).is_empty());
        assert_eq!(child.saved_tabs(String::new()).len(), 2);
        child.lock().unwrap();
        assert!(child.saved_tabs(String::new()).is_empty());
        assert!(child.reopen(String::new()).is_err());
    }

    #[test]
    fn undo_in_a_second_regular_space_restores_shared_essentials_in_place() {
        let dir = tempfile::tempdir().unwrap();
        let s = Session::desktop(dir.path(), None).unwrap();
        let work = s.create_space("Work".into()).unwrap();
        let tiles = setup(&s, 3);
        for tile in &tiles {
            s.relocate(tile.id.clone(), DropTarget::Essentials, String::new())
                .unwrap();
        }
        let doc = s
            .open_url(work.clone(), "https://example.test/work".into())
            .unwrap();
        let before = s.workspace(work.clone());
        let review = s
            .review_close(
                work.clone(),
                vec![
                    TabPick::from(&before.rows[0]),
                    TabPick::from(&before.essentials[1]),
                    TabPick::from(&before.essentials[0]),
                ],
            )
            .unwrap();
        s.close_selected(review).unwrap();
        assert_eq!(s.sidebar().essentials.len(), 1);
        assert!(s.workspace(work.clone()).rows.is_empty());
        assert_eq!(s.reopen(work.clone()).unwrap().url, doc.url);
        let after = s.workspace(work);
        assert_eq!(after.rows[0].url, doc.url);
        assert!(s.sidebar().rows.is_empty());
        let urls = |rows: Vec<Row>| rows.into_iter().map(|row| row.url).collect::<Vec<_>>();
        assert_eq!(urls(before.essentials), urls(s.sidebar().essentials));
        assert_eq!(urls(after.essentials), urls(s.sidebar().essentials));
    }

    #[test]
    fn grouping_undo_preserves_names_folders_and_engine_overrides_across_sync() {
        let dir = tempfile::tempdir().unwrap();
        let (_runtime, task, a, b) = peers::paired(dir.path());
        let rows = setup(&a, 4);
        let old = &rows[1].id;
        a.perform(Action::Rename, old.clone(), "Named".into())
            .unwrap();
        a.perform(Action::TabEngine, old.clone(), "Gecko".into())
            .unwrap();
        let parent = a
            .folder_with_tabs(
                String::new(),
                String::new(),
                "Work".into(),
                rows[1..3].iter().map(Into::into).collect(),
            )
            .unwrap();
        let before = a.sidebar().rows;
        let selection = review(&a, &before, &[0, 2, 3, 4]);
        peers::wait_for("all four tabs", || {
            b.sidebar().rows.len() == 5 && b.sidebar().rows[2].parent_id == parent
        });
        a.close_selected(selection).unwrap();
        peers::wait_for("the folder alone", || b.sidebar().rows.len() == 1);
        assert_eq!(b.saved_tabs(String::new()).len(), 4);
        a.reopen(String::new()).unwrap();
        peers::wait_for("the restored tabs", || b.sidebar().rows.len() == 5);
        let restored = b.sidebar().rows;
        assert_eq!(restored[2].title, "Named");
        assert_eq!(restored[2].tab_engine, "Gecko");
        assert_eq!(restored[2].parent_id, parent);
        assert_ne!(restored[2].id, *old);
        assert_eq!(order(&a), order(&b));
        assert_eq!(a.sidebar().conflicts, 0);
        task.abort();
    }
}
