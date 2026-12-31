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
        let view = self.visible_snapshot();
        let model = view.model.as_ref().ok_or(LabError::Locked)?;
        let space = space_id(&space)?;
        let tabs = ordered_tabs(model, space, &picks)?;
        if tabs.len() < 2 {
            return Err(LabError::Tab);
        }
        let mut picked = picks
            .into_iter()
            .map(|pick| Ok((pick.id.parse::<Id>().map_err(|_| LabError::Changed)?, pick)))
            .collect::<Result<std::collections::BTreeMap<_, _>, LabError>>()?;
        let title = format!("Close {} tabs?", tabs.len());
        let detail = if self.paired {
            "These tabs will close on all linked devices. Choose “Reopen closed tab” to restore the group."
        } else {
            "Choose “Reopen closed tab” to restore these tabs together."
        };
        Ok(CloseReview {
            scope: self.files.binding.stream.scope.to_string(),
            space: space.to_string(),
            picks: tabs
                .iter()
                .map(|id| picked.remove(id).ok_or(LabError::Changed))
                .collect::<Result<_, _>>()?,
            navigations: revisions(model, &tabs),
            title,
            detail: detail.into(),
        })
    }

    pub fn close_selected(&self, review: CloseReview) -> Result<(), LabError> {
        self.require_unlocked()?;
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
    fn undo_after_restart_brings_back_complete_splits_with_new_ids() {
        let dir = tempfile::tempdir().unwrap();
        let open = || Session::desktop(dir.path(), None).unwrap();
        let s = open();
        let rows = setup(&s, 8);
        let id = |n: usize| rows[n].id.clone();
        s.split_tabs(id(0), id(2), false).unwrap();
        s.split_tabs(id(0), id(1), true).unwrap();
        let first = s.layout(id(0)).unwrap();
        s.set_divider(
            first.grid_id.clone(),
            first.revision,
            first.dividers[0].id.clone(),
            62,
            false,
        )
        .unwrap();
        s.split_tabs(id(3), id(4), true).unwrap();
        s.split_tabs(id(3), id(5), true).unwrap();
        s.split_tabs(id(7), id(6), false).unwrap();
        let untouched = s.layout(id(3)).unwrap();
        let before = order(&s);
        s.close_selected(review(&s, &rows, &[7, 0, 1, 2, 4, 6]))
            .unwrap();
        drop(s);

        let s = open();
        let visit = s.reopen(String::new()).unwrap();
        assert_eq!(order(&s), before);
        let after = s.sidebar().rows;
        let new = |n: usize| after[n].id.clone();
        assert_eq!(visit.id, new(7));
        assert_eq!(visit.navigation_id, after[7].navigation_id);
        let layout = s.layout(new(0)).unwrap();
        assert_ne!(layout.grid_id, first.grid_id);
        assert_eq!(
            layout.panes.iter().map(|p| &p.tab).collect::<Vec<_>>(),
            [&new(0), &new(1), &new(2)]
        );
        for (old, pane) in first.panes.iter().zip(&layout.panes) {
            assert_ne!(old.tab, pane.tab);
            assert_ne!(old.id, pane.id);
        }
        assert_eq!(layout.dividers.len(), 2);
        for (old, divider) in first.dividers.iter().zip(&layout.dividers) {
            assert_ne!(old.id, divider.id);
            assert_eq!(old.vertical, divider.vertical);
        }
        assert_eq!(layout.dividers[0].first_percent, 62);
        assert_eq!(layout.panes[2].left, 0.62);
        let second = s.layout(visit.id.clone()).unwrap();
        assert_ne!(visit.navigation_id, second.revision);
        assert_eq!(second.panes[0].tab, visit.id);
        assert_eq!(second.panes[1].tab, new(6));
        let surviving = s.layout(id(5)).unwrap();
        assert_eq!(untouched.grid_id, surviving.grid_id);
        assert_eq!(surviving.panes.len(), 2);
        assert!(s.layout(new(4)).is_none());
    }

    #[test]
    fn an_individually_reopened_pane_can_start_a_different_split_before_undo() {
        let dir = tempfile::tempdir().unwrap();
        let s = Session::desktop(dir.path(), None).unwrap();
        let rows = setup(&s, 4);
        let id = |n: usize| rows[n].id.clone();
        s.split_tabs(id(0), id(1), false).unwrap();
        s.split_tabs(id(0), id(2), true).unwrap();
        s.close_selected(review(&s, &rows, &[0, 1, 2])).unwrap();
        let token = s.saved_tabs(String::new())[1].token.clone();
        let restored = s.restore_tab(String::new(), token).unwrap();
        assert!(s.layout(restored.id.clone()).is_none());
        s.split_tabs(id(3), restored.id.clone(), true).unwrap();
        let new = s.layout(restored.id.clone()).unwrap();
        let last = s.reopen(String::new()).unwrap();
        assert_eq!(new.revision, s.layout(restored.id).unwrap().revision);
        assert!(s.layout(last.id).is_none());
        assert!(!s.sidebar().rows[0].split);
    }

    #[test]
    fn a_rejected_split_keeps_the_undo_intact_and_legacy_groups_reopen_as_tabs() {
        use mellow_model::Pane;
        use mellow_sync::recovery::{CLOSED, ClosedTab};

        let dir = tempfile::tempdir().unwrap();
        let s = Session::desktop(dir.path(), None).unwrap();
        let rows = setup(&s, 2);
        let before = order(&s);
        s.split_tabs(rows[0].id.clone(), rows[1].id.clone(), true)
            .unwrap();
        s.close_selected(review(&s, &rows, &[0, 1])).unwrap();
        let pending = s.client.snapshot().pending;
        let mut saved = s.client.read_local::<Vec<ClosedTab>>(CLOSED).unwrap();
        let mut split = saved.iter_mut().filter_map(|tab| tab.split.as_mut());
        let Some(Pane::Split { first_percent, .. }) = split.next() else {
            panic!()
        };
        *first_percent = 100;
        assert!(split.next().is_none());
        s.client.replace_local(CLOSED, &saved).unwrap();
        assert!(s.reopen(String::new()).is_err());
        assert_eq!(s.client.snapshot().pending, pending);
        assert!(order(&s).is_empty());
        assert_eq!(
            s.client.read_local::<Vec<ClosedTab>>(CLOSED).unwrap(),
            saved
        );

        for entry in &mut saved {
            entry.split = None;
        }
        let legacy = serde_json::to_string(&saved).unwrap();
        assert!(!legacy.contains("\"split\""));
        s.client.replace_local(CLOSED, &saved).unwrap();
        let focus = s.reopen(String::new()).unwrap();
        assert_eq!(order(&s), before);
        assert!(s.layout(focus.id).is_none());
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
    fn a_peer_edit_only_cancels_an_offline_review_when_it_moves_a_tab() {
        review_across_reconnect(false);
        review_across_reconnect(true);
    }

    /// The phone reviews a split offline. The desk gets a new page title there
    /// and, if `moved`, reorders one of its tabs in the sidebar. Both devices also navigate a tab
    /// outside the selection, so the phone keeps the address it lost.
    fn review_across_reconnect(moved: bool) {
        let dir = tempfile::tempdir().unwrap();
        let (_runtime, task, desk, phone) = peers::paired(dir.path());
        let rows = setup(&desk, 5);
        let id = |n: usize| rows[n].id.clone();
        desk.split_tabs(id(1), id(2), false).unwrap();
        desk.split_tabs(id(2), id(3), true).unwrap();
        let grid = desk.layout(id(1)).unwrap();
        desk.set_divider(
            grid.grid_id,
            grid.revision,
            grid.dividers[0].id.clone(),
            63,
            false,
        )
        .unwrap();
        let old = desk.layout(id(1)).unwrap();
        peers::wait_for("the resized split", || {
            phone
                .layout(id(1))
                .is_some_and(|grid| grid.revision == old.revision)
        });
        // New tab IDs are expected after an undo. Name each pane by address.
        let shape = |s: &Session, tab: &str| {
            let layout = s.layout(tab.into()).unwrap();
            let panes: Vec<_> = layout
                .panes
                .into_iter()
                .map(|pane| {
                    let url = s.current_visit(pane.tab).unwrap().url;
                    (url, pane.left, pane.top, pane.width, pane.height)
                })
                .collect();
            let dividers: Vec<_> = layout
                .dividers
                .into_iter()
                .map(|divider| (divider.first_percent, divider.vertical))
                .collect();
            (panes, dividers)
        };
        let content = |s: &Session| -> Vec<_> {
            s.sidebar()
                .rows
                .into_iter()
                .map(|row| (row.url, row.title, row.split))
                .collect()
        };
        let positions = |s: &Session| -> Vec<_> {
            s.sidebar()
                .rows
                .into_iter()
                .map(|row| (row.id, row.position_id))
                .collect()
        };
        let saved = |s: &Session| -> Vec<_> {
            s.saved_tabs(String::new())
                .into_iter()
                .map(|tab| (tab.url, tab.title, tab.offline))
                .collect()
        };
        let seats = shape(&desk, &id(1));

        phone.set_online(false);
        peers::wait_for("the phone to go offline", || !phone.sidebar().connected);
        let go = |s: &Session, path: &str| {
            let url = format!("https://example.test/{path}");
            s.navigate(id(4), rows[4].navigation_id.clone(), url)
                .unwrap()
                .url
        };
        let draft = go(&phone, "phone");
        let first = review(&phone, &phone.sidebar().rows, &[1, 2, 3]);
        let winner = go(&desk, "desk");
        assert!(
            desk.describe(id(1), rows[1].navigation_id.clone(), "Lake map".into())
                .unwrap()
        );
        if moved {
            desk.place_row(
                id(3),
                rows[3].position_id.clone(),
                String::new(),
                DropTarget::Before,
                id(0),
            )
            .unwrap();
        }
        peers::wait_for("the desk to publish first", || desk.sidebar().pending == 0);
        phone.set_online(true);
        peers::wait_for("the phone to catch up", || {
            let side = phone.sidebar();
            side.connected
                && side.pending == 0
                && content(&phone) == content(&desk)
                && positions(&phone) == positions(&desk)
        });
        let before = content(&phone);
        let lost = saved(&phone);
        assert_eq!(lost.len(), 1);
        assert_eq!((&lost[0].0, lost[0].2), (&draft, true));

        let (approved, selected) = if moved {
            // Nothing closes, not even the two panes that stayed in place.
            let placed = positions(&phone);
            assert!(matches!(
                phone.close_selected(first),
                Err(LabError::Changed)
            ));
            assert_eq!(positions(&phone), placed);
            assert_eq!(phone.layout(id(1)).unwrap().revision, old.revision);
            assert_eq!(saved(&phone), lost);
            assert_eq!(phone.sidebar().pending, 0);
            let selected = [0, 2, 3];
            let next = review(&phone, &phone.sidebar().rows, &selected);
            (next, selected)
        } else {
            (first, [1, 2, 3])
        };
        assert_eq!(shape(&phone, &id(1)), seats);
        phone.close_selected(approved).unwrap();
        peers::wait_for("the whole close", || {
            phone.sidebar().pending == 0 && desk.saved_tabs(String::new()).len() == 3
        });
        let closed: Vec<_> = selected
            .iter()
            .map(|&i| (before[i].0.clone(), before[i].1.clone(), false))
            .collect();
        assert!(closed.iter().any(|(_, title, _)| title == "Lake map"));
        assert_eq!(saved(&desk), closed);
        assert_eq!(saved(&phone), [closed, lost.clone()].concat());

        let (undo, watch) = if moved {
            (&desk, &phone)
        } else {
            (&phone, &desk)
        };
        undo.reopen(String::new()).unwrap();
        peers::wait_for("the restored split", || {
            undo.sidebar().pending == 0
                && content(watch) == before
                && positions(watch) == positions(undo)
        });
        let restored = positions(undo);
        let pane = &restored[selected[0]].0;
        let fresh = undo.layout(pane.clone()).unwrap();
        assert_ne!(fresh.grid_id, old.grid_id);
        for s in [&desk, &phone] {
            assert_eq!(content(s), before);
            assert_eq!(shape(s, pane), seats);
            assert_eq!(s.layout(pane.clone()).unwrap().revision, fresh.revision);
            for n in 1..4 {
                assert!(s.current_visit(id(n)).is_none());
            }
            assert!(s.edit_reviews(String::new()).is_empty());
            // A plain undo must never open the phone's separate address.
            assert!(matches!(s.reopen(String::new()), Err(LabError::NoClosed)));
        }
        assert!(saved(&desk).is_empty());
        assert_eq!(saved(&phone), lost);
        let token = phone.saved_tabs(String::new())[0].token.clone();
        let copy = phone.restore_tab(String::new(), token).unwrap();
        assert_eq!(copy.url, draft);
        assert_ne!(copy.id, id(4));
        assert_eq!(phone.current_visit(id(4)).unwrap().url, winner);
        assert!(phone.saved_tabs(String::new()).is_empty());
        task.abort();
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
    fn a_remote_individual_undo_updates_the_remaining_group_anchors() {
        let dir = tempfile::tempdir().unwrap();
        let (_runtime, task, desk, phone) = peers::paired(dir.path());
        let rows = setup(&desk, 6);
        let before = order(&desk);
        desk.split_tabs(rows[1].id.clone(), rows[2].id.clone(), false)
            .unwrap();
        peers::wait_for("the original split", || {
            phone.layout(rows[1].id.clone()).is_some()
        });
        desk.close_selected(review(&desk, &rows, &[1, 2, 3, 5]))
            .unwrap();
        peers::wait_for("the whole group", || {
            phone.saved_tabs(String::new()).len() == 4
        });
        let token = desk.saved_tabs(String::new())[1].token.clone();
        let second = phone.saved_tabs(String::new())[1].token.clone();
        let restored = phone.restore_tab(String::new(), second).unwrap();
        peers::wait_for("the individually restored tab", || {
            desk.current_visit(restored.id.clone()).is_some()
        });
        assert_eq!(desk.saved_tabs(String::new()).len(), 3);
        assert!(desk.restore_tab(String::new(), token).is_err());
        desk.reopen(String::new()).unwrap();
        assert_eq!(order(&desk), before);
        assert_eq!(desk.sidebar().rows[2].id, restored.id);
        assert!(desk.layout(restored.id).is_none());
        peers::wait_for("the remaining group", || phone.sidebar().rows.len() == 6);
        assert_eq!(order(&phone), before);
        assert!(phone.saved_tabs(String::new()).is_empty());
        assert!(phone.reopen(String::new()).is_err());
        task.abort();
    }

    #[test]
    fn reopening_a_tab_on_one_device_advances_undo_on_the_other() {
        let dir = tempfile::tempdir().unwrap();
        let (_runtime, task, desk, phone) = peers::paired(dir.path());
        let rows = setup(&desk, 2);
        peers::wait_for("both tabs", || phone.sidebar().rows.len() == 2);
        for row in &rows {
            desk.close_tab(row.id.clone()).unwrap();
        }
        peers::wait_for("both closes", || phone.sidebar().rows.is_empty());
        let latest = phone.reopen(String::new()).unwrap();
        peers::wait_for("the newest tab", || {
            desk.current_visit(latest.id.clone()).is_some()
        });
        assert_eq!(latest.url, rows[1].url);
        let prior = desk.reopen(String::new()).unwrap();
        assert_eq!(prior.url, rows[0].url);
        assert_eq!(
            order(&desk),
            rows.iter().map(|row| row.url.clone()).collect::<Vec<_>>()
        );
        peers::wait_for("both reopened tabs", || {
            phone.current_visit(prior.id.clone()).is_some()
        });
        assert!(phone.reopen(String::new()).is_err());
        // Closing again never revives a previous undo or reuses its ID.
        phone.close_tab(latest.id.clone()).unwrap();
        peers::wait_for("the second close", || {
            desk.current_visit(latest.id.clone()).is_none()
        });
        assert_eq!(desk.saved_tabs(String::new()).len(), 1);
        let again = desk.reopen(String::new()).unwrap();
        assert_ne!(again.id, latest.id);
        peers::wait_for("the next restore", || {
            phone.current_visit(again.id.clone()).is_some()
        });
        assert!(phone.reopen(String::new()).is_err());
        assert!(desk.reopen(String::new()).is_err());
        task.abort();
    }

    #[test]
    fn concurrent_offline_undo_recreates_the_split_once() {
        let dir = tempfile::tempdir().unwrap();
        let (_runtime, task, desk, phone) = peers::paired(dir.path());
        let rows = setup(&desk, 5);
        let id = |n: usize| rows[n].id.clone();
        let order_before = order(&desk);
        desk.split_tabs(id(1), id(2), false).unwrap();
        desk.split_tabs(id(1), id(3), true).unwrap();
        let old = desk.layout(id(1)).unwrap();
        desk.set_divider(
            old.grid_id.clone(),
            old.revision,
            old.dividers[0].id.clone(),
            63,
            false,
        )
        .unwrap();
        peers::wait_for("the resized grid", || {
            phone
                .layout(id(1))
                .is_some_and(|grid| grid.dividers[0].first_percent == 63)
        });
        desk.close_selected(review(&desk, &rows, &[1, 2, 3]))
            .unwrap();
        peers::wait_for("the closed grid", || {
            phone.saved_tabs(String::new()).len() == 3 && desk.sidebar().pending == 0
        });
        phone.set_online(false);
        peers::wait_for("the phone to go offline", || !phone.sidebar().connected);
        let remote = phone.reopen(String::new()).unwrap();
        let local = desk.reopen(String::new()).unwrap();
        assert_eq!(remote.id, local.id);
        let first = desk.layout(local.id.clone()).unwrap();
        let offline = phone.layout(remote.id.clone()).unwrap();
        assert_ne!(first.grid_id, old.grid_id);
        assert_ne!(first.revision, offline.revision);
        peers::wait_for("the desktop to publish the restoration", || {
            desk.sidebar().pending == 0
        });
        phone.set_online(true);
        peers::wait_for("the phone to finish replaying", || {
            phone.sidebar().connected && phone.sidebar().pending == 0
        });
        assert_eq!(first.grid_id, offline.grid_id);
        for s in [&desk, &phone] {
            assert_eq!(order(s), order_before);
            let restored = s.layout(local.id.clone()).unwrap();
            assert_eq!(restored.grid_id, first.grid_id);
            assert_eq!(restored.revision, first.revision);
            assert_eq!(restored.dividers[0].first_percent, 63);
            assert_eq!(restored.panes.len(), 3);
            assert_eq!(s.sidebar().conflicts, 0);
            assert!(s.saved_tabs(String::new()).is_empty());
        }
        task.abort();
    }

    #[test]
    fn grouping_undo_preserves_names_folders_and_engine_overrides_across_sync() {
        restore_on_linked_device(false, "Gecko");
        restore_on_linked_device(true, "Gecko");
    }

    #[test]
    fn a_reopened_split_keeps_the_windows_engine_on_either_peer() {
        restore_on_linked_device(false, "Ladybird");
        restore_on_linked_device(true, "Chromium + uBO");
    }

    fn restore_on_linked_device(remote: bool, engine: &str) {
        let dir = tempfile::tempdir().unwrap();
        let (_runtime, task, a, b) = peers::paired(dir.path());
        let rows = setup(&a, 4);
        let old = &rows[1].id;
        a.perform(Action::Rename, old.clone(), "Named".into())
            .unwrap();
        a.perform(Action::TabEngine, old.clone(), engine.into())
            .unwrap();
        let parent = a
            .folder_with_tabs(
                String::new(),
                String::new(),
                "Work".into(),
                rows[1..3].iter().map(Into::into).collect(),
            )
            .unwrap();
        a.split_tabs(rows[1].id.clone(), rows[3].id.clone(), true)
            .unwrap();
        let before = a.sidebar().rows;
        let selection = review(&a, &before, &[0, 2, 3, 4]);
        // A peer records its last visible layout. The folder and split are
        // distinct edits, and the split can otherwise arrive with the closes.
        peers::wait_for("the folder and split on the other peer", || {
            let rows = b.sidebar().rows;
            rows.len() == 5
                && rows[2].parent_id == parent
                && rows[2].split
                && rows[4].split
                && rows[2].tab_engine == engine
        });
        a.close_selected(selection).unwrap();
        peers::wait_for("the folder alone", || b.sidebar().rows.len() == 1);
        assert_eq!(b.saved_tabs(String::new()).len(), 4);
        let (undo, watch) = if remote { (&b, &a) } else { (&a, &b) };
        undo.reopen(String::new()).unwrap();
        assert_eq!(undo.sidebar().rows.len(), 5);
        assert!(undo.saved_tabs(String::new()).is_empty());
        // The layout is a separate edit after the four reopen commands.
        // Distinguish an undelivered edit from a mismatched restored model.
        peers::wait_for("the group undo to reach both peers", || {
            let sent = undo.sidebar();
            let seen = watch.sidebar();
            sent.pending == 0 && seen.pending == 0 && sent.sequence == seen.sequence
        });
        for peer in [undo, watch] {
            let rows = peer.sidebar().rows;
            assert_eq!(rows.len(), 5);
            assert!(rows[2].split && rows[4].split, "{rows:?}");
            assert_eq!(rows[2].tab_engine, engine);
        }
        assert!(watch.saved_tabs(String::new()).is_empty());
        assert!(watch.reopen(String::new()).is_err());
        let restored = b.sidebar().rows;
        assert_eq!(restored[2].title, "Named");
        assert_eq!(restored[2].tab_engine, engine);
        assert_eq!(restored[2].parent_id, parent);
        assert_ne!(restored[2].id, *old);
        let remote = b.layout(restored[2].id.clone()).unwrap();
        assert_eq!(
            remote.grid_id,
            a.layout(restored[4].id.clone()).unwrap().grid_id
        );
        assert!(remote.dividers[0].vertical);
        assert_eq!(b.sidebar().conflicts, 0);
        assert_eq!(order(&a), order(&b));
        assert_eq!(a.sidebar().conflicts, 0);
        task.abort();
    }
}
