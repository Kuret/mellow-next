use super::*;
use crate::{Action, DropTarget};
use std::path::Path;
use tempfile::tempdir;

const LINK: &str = "https://private-window.test/unsaved";

fn home(dir: &Path) -> Session {
    Session::desktop(dir, None).unwrap()
}

fn review(a: &Session, b: &Session) -> AddressMove {
    let source = a.open_url(String::new(), LINK.into()).unwrap();
    a.perform(
        Action::Rename,
        source.id.clone(),
        "Draft in the source".into(),
    )
    .unwrap();
    a.perform(Action::TabEngine, source.id.clone(), "WebKit".into())
        .unwrap();
    a.relocate(source.id.clone(), DropTarget::Essentials, String::new())
        .unwrap();
    a.review_address_move(source.id, b.partition_id().unwrap())
        .unwrap()
}

#[test]
fn the_only_field_shared_across_the_boundary_is_the_approved_address() {
    let dir = tempdir().unwrap();
    let a = home(dir.path());
    let b = a.create_isolated("Office".into()).unwrap();
    let check = review(&a, &b);
    assert_eq!(check.target.label, "Office");
    assert!(check.target.kind == SpaceKind::Isolated && check.receipt.is_none());
    assert!(b.sidebar().rows.is_empty());
    let mut stale = check.clone();
    stale.url.push_str("#different");
    assert!(a.confirm_address_move(stale).is_err());
    assert!(b.sidebar().rows.is_empty());
    let moved = a.confirm_address_move(check.clone()).unwrap();
    assert!(a.confirm_address_move(check.clone()).is_err());
    assert!(a.pending_address_moves().is_empty());
    assert_ne!(moved.id, check.tab);
    assert!(a.sidebar().essentials.is_empty() && b.sidebar().essentials.is_empty());
    let row = &b.sidebar().rows[0];
    assert_eq!(row.url, LINK);
    assert_eq!(row.title, "private-window.test");
    assert_eq!(row.tab_engine, "Inherit");
    assert!(!row.renamed && !row.split && b.recent().is_empty());
    assert_eq!(a.reopen(String::new()).unwrap().url, LINK);
    assert_eq!(a.sidebar().essentials[0].title, "Draft in the source");
    assert_eq!(a.sidebar().essentials[0].tab_engine, "WebKit");

    let target = a.create_space("Interviews".into()).unwrap();
    let check = b.review_address_move(moved.id, target.clone()).unwrap();
    assert_eq!(check.target.kind, SpaceKind::Ordinary);
    a.rename_space(target.clone(), "Travel".into()).unwrap();
    assert!(b.confirm_address_move(check.clone()).is_err());
    assert_eq!(b.sidebar().rows.len(), 1);
    let next = b.review_address_move(check.tab, target.clone()).unwrap();
    b.confirm_address_move(next).unwrap();
    assert!(b.sidebar().rows.is_empty());
    assert!(a.sidebar().rows.is_empty());
    assert_eq!(a.workspace(target).rows[0].url, LINK);
}

#[test]
fn interrupted_copies_resume_at_most_once_on_either_side_of_the_first_write() {
    for copy_saved in [false, true] {
        let dir = tempdir().unwrap();
        let a = home(dir.path());
        let b = a.create_isolated("Office".into()).unwrap();
        let target = b.isolated_id().unwrap();
        let check = review(&a, &b);
        let intent = a.remember_move(&check).unwrap();
        if copy_saved {
            a.save_copy(&check, intent).unwrap();
        }
        assert!(a.current_visit(check.tab.clone()).is_some());
        assert_eq!(b.sidebar().rows.len(), usize::from(copy_saved));
        drop((a, b));

        let a = home(dir.path());
        let mut pending = a.pending_address_moves();
        assert_eq!(pending.len(), 1);
        let retry = pending.pop().unwrap();
        assert_eq!(retry.receipt, Some(intent.copy.to_string()));
        assert!(a.confirm_address_move(check.clone()).is_err());
        let done = a.confirm_address_move(retry.clone()).unwrap();
        assert_eq!(done.id, intent.copy.to_string());
        assert!(a.confirm_address_move(retry).is_err());
        assert!(a.pending_address_moves().is_empty());
        assert!(a.current_visit(check.tab).is_none());
        let b = a.open_isolated(target).unwrap();
        assert_eq!(b.sidebar().rows.len(), 1);
        assert_eq!(b.sidebar().rows[0].id, done.id);
        drop((a, b));
        super::super::tests::scan(dir.path());
    }
}

#[test]
fn stopped_or_changed_moves_preserve_the_source_and_never_resurrect_a_copy() {
    let dir = tempdir().unwrap();
    let a = home(dir.path());
    let b = a.create_isolated("Office".into()).unwrap();
    let draft = review(&a, &b);
    let saved = a.remember_move(&draft).unwrap();
    let destination = a.save_copy(&draft, saved).unwrap();
    let retry = a.pending_address_moves().pop().unwrap();
    b.close_tab(destination.id).unwrap();
    assert!(a.confirm_address_move(retry.clone()).is_err());
    a.stop_address_move(retry.tab.clone(), saved.copy.to_string())
        .unwrap();
    assert!(a.confirm_address_move(retry).is_err());
    assert!(a.pending_address_moves().is_empty());
    assert!(b.sidebar().rows.is_empty());
    assert_eq!(a.sidebar().essentials[0].id, draft.tab);

    a.remember_move(&draft).unwrap();
    let retry = a.pending_address_moves().pop().unwrap();
    a.navigate(
        draft.tab.clone(),
        draft.revision,
        "https://changed.test/".into(),
    )
    .unwrap();
    assert!(a.confirm_address_move(retry).is_err());
    assert!(a.pending_address_moves().is_empty());
    assert_eq!(a.sidebar().essentials[0].host, "changed.test");
    assert!(b.sidebar().rows.is_empty());
}

#[test]
fn locked_sources_and_locked_protected_destinations_cannot_be_chosen() {
    let dir = tempdir().unwrap();
    let a = home(dir.path());
    let b = a.create_isolated("Office".into()).unwrap();
    let c = super::super::tests::new_space(&a);
    let draft = review(&a, &b);
    let protected = a.protected_spaces()[0].id.clone();
    c.lock().unwrap();
    assert!(c.address_targets().is_empty());
    assert_eq!(a.address_targets().len(), 1);
    assert!(
        a.review_address_move(draft.tab.clone(), protected.clone())
            .is_err()
    );
    let mut forged = draft.clone();
    forged.target.id = protected;
    assert!(a.confirm_address_move(forged).is_err());
    assert!(c.sidebar().rows.is_empty());
    a.remember_move(&draft).unwrap();
    a.lock().unwrap();
    assert!(a.address_targets().is_empty() && b.address_targets().is_empty());
    assert!(a.pending_address_moves().is_empty());
    assert!(a.confirm_address_move(draft).is_err());
}
#[test]
fn offline_round_trip_syncs_two_fresh_tabs_without_copying_names_or_history() {
    use crate::peers::{paired, wait_for};
    let dir = tempdir().unwrap();
    let (rt, task, left, right) = paired(dir.path());
    let work = left.create_isolated("Field notes".into()).unwrap();
    let request = review(&left, &work);
    wait_for("the original Essential", || {
        right.sidebar().essentials.len() == 1
    });
    let id = work.isolated_id().unwrap();
    let peer = right.open_isolated(id).unwrap();
    wait_for("the isolated Space name", || {
        peer.sidebar().space_name == "Field notes"
    });
    left.set_online(false);
    wait_for("both journals to go offline", || {
        !work.sidebar().connected && !left.sidebar().connected
    });
    let first = left.confirm_address_move(request.clone()).unwrap();
    assert!(left.sidebar().essentials.is_empty() && peer.sidebar().rows.is_empty());
    assert_eq!(right.sidebar().essentials[0].id, request.tab);
    left.set_online(true);
    wait_for("the independent streams to converge", || {
        right.sidebar().essentials.is_empty() && peer.sidebar().rows.len() == 1
    });
    let row = &peer.sidebar().rows[0];
    assert_eq!(row.id, first.id);
    assert_eq!(row.title, "private-window.test");
    assert!(peer.recent().is_empty() && peer.pending_address_moves().is_empty());
    let back = peer
        .review_address_move(first.id.clone(), HOME.to_string())
        .unwrap();
    let second = peer.confirm_address_move(back).unwrap();
    assert!(second.id != first.id && second.id != request.tab);
    wait_for("the return move", || {
        work.sidebar().rows.is_empty() && left.sidebar().rows.len() == 1
    });
    assert_eq!(left.sidebar().rows[0].id, second.id);
    assert!(left.recent().is_empty() && work.recent().is_empty());
    drop((left, right, work, peer));
    task.abort();
    drop(rt);
    super::super::tests::scan(dir.path());
}

#[test]
fn concurrent_retries_cannot_close_a_second_tab() {
    let dir = tempdir().unwrap();
    let a = home(dir.path());
    let b = a.create_isolated("Office".into()).unwrap();
    let draft = review(&a, &b);
    let start = std::sync::Barrier::new(4);
    let mut successes = 0;
    std::thread::scope(|scope| {
        let tasks: Vec<_> = (0..4)
            .map(|_| {
                scope.spawn(|| {
                    start.wait();
                    a.confirm_address_move(draft.clone()).is_ok()
                })
            })
            .collect();
        successes = tasks
            .into_iter()
            .map(|t| usize::from(t.join().unwrap()))
            .sum();
    });
    assert_eq!(successes, 1);
    assert_eq!(b.sidebar().rows.len(), 1);
    assert_eq!(a.reopen(String::new()).unwrap().url, LINK);
    assert!(a.reopen(String::new()).is_err());
    let fresh = a.sidebar().essentials[0].id.clone();
    assert!(a.confirm_address_move(draft).is_err());
    assert_eq!(a.sidebar().essentials[0].id, fresh);
}
#[test]
fn the_numbered_destination_must_still_have_the_same_unlock_at_confirmation() {
    let dir = tempdir().unwrap();
    let a = home(dir.path());
    let b = super::super::tests::new_space(&a);
    b.rename_space(HOME.to_string(), "Hidden studio".into())
        .unwrap();
    let id = b.partition_id().unwrap();
    let request = review(&a, &b);
    assert_eq!(request.target.label, "Protected Space 1");
    assert_eq!(request.target.kind, SpaceKind::Protected);
    assert!(b.sidebar().rows.is_empty());
    let mut stale = request.clone();
    stale.target.kind = SpaceKind::Isolated;
    assert!(a.confirm_address_move(stale).is_err());
    b.lock().unwrap();
    drop(b);
    assert!(a.address_targets().is_empty());
    assert!(
        a.review_address_move(request.tab.clone(), id.clone())
            .is_err()
    );
    let b = super::super::tests::unlock(&a, &id).unwrap();
    assert!(a.confirm_address_move(request.clone()).is_err());
    assert!(a.pending_address_moves().is_empty());
    assert!(b.sidebar().rows.is_empty());
    let request = a.review_address_move(request.tab, id.clone()).unwrap();
    let copy = a.confirm_address_move(request).unwrap();
    assert!(a.sidebar().essentials.is_empty());
    let rows = b.sidebar().rows;
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].url, LINK);
    assert_eq!(rows[0].title, "private-window.test");
    assert_eq!(rows[0].tab_engine, "Inherit");
    assert!(b.recent().is_empty());
    let back = b.review_address_move(copy.id, HOME.to_string()).unwrap();
    b.lock().unwrap();
    drop(b);
    let b = super::super::tests::unlock(&a, &id).unwrap();
    assert!(b.confirm_address_move(back.clone()).is_err());
    assert!(a.sidebar().rows.is_empty());
    let fresh = b.review_address_move(back.tab, HOME.to_string()).unwrap();
    b.confirm_address_move(fresh).unwrap();
    assert_eq!(a.sidebar().rows[0].url, LINK);
    assert!(b.sidebar().rows.is_empty());
    drop((a, b));
    super::super::tests::scan(dir.path());
}

#[test]
fn moving_directly_between_isolated_spaces_never_publishes_to_the_vault() {
    let dir = tempdir().unwrap();
    let a = home(dir.path());
    let b = a.create_isolated("Projects".into()).unwrap();
    let c = super::super::tests::new_space(&a);
    let d = super::super::tests::new_space(&a);
    for (from, to) in [(&b, &c), (&c, &d), (&d, &b)] {
        let request = review(from, to);
        assert!(
            from.address_targets()
                .iter()
                .all(|t| t.id != from.partition_id().unwrap())
        );
        let copy = from.confirm_address_move(request).unwrap();
        assert_eq!(to.current_visit(copy.id.clone()).unwrap().url, LINK);
        assert!(from.sidebar().essentials.is_empty());
        assert_eq!(to.sidebar().rows.len(), 1);
        assert!(a.sidebar().rows.is_empty() && a.sidebar().essentials.is_empty());
        assert!(a.saved_tabs(String::new()).is_empty() && a.recent().is_empty());
        to.close_tab(copy.id).unwrap();
    }
    drop((a, b, c, d));
    super::super::tests::scan(dir.path());
}

#[test]
fn a_locked_target_keeps_the_receipt_even_if_another_move_completes() {
    let dir = tempdir().unwrap();
    let a = home(dir.path());
    let b = a.create_isolated("Workshop".into()).unwrap();
    let c = super::super::tests::new_space(&a);
    let target = c.partition_id().unwrap();
    let request = review(&a, &c);
    let intent = a.remember_move(&request).unwrap();
    let saved = a.save_copy(&request, intent).unwrap();
    c.lock().unwrap();
    drop(c);
    let retry = a.pending_address_moves().pop().unwrap();
    assert_eq!(retry.target.label, "Protected Space 1");
    assert!(!retry.available && retry.target_unlock.is_none());
    assert!(a.confirm_address_move(retry.clone()).is_err());
    assert!(
        a.review_address_move(request.tab.clone(), b.partition_id().unwrap())
            .is_err()
    );
    let another = review(&a, &b);
    a.confirm_address_move(another).unwrap();
    assert_eq!(a.pending_address_moves().len(), 1);
    assert_eq!(a.sidebar().essentials[0].id, request.tab);
    drop((a, b));
    let a = home(dir.path());
    assert_eq!(a.pending_address_moves().len(), 1);
    let c = super::super::tests::unlock(&a, &target).unwrap();
    assert!(a.confirm_address_move(retry).is_err());
    let next = a.review_address_move(request.tab, target).unwrap();
    assert_eq!(next.receipt, Some(saved.id.clone()));
    assert_eq!(a.confirm_address_move(next).unwrap().id, saved.id);
    assert_eq!(c.sidebar().rows.len(), 1);
    assert!(a.pending_address_moves().is_empty());
    assert!(a.sidebar().essentials.is_empty());
}
#[test]
fn an_interrupted_move_to_a_locked_space_can_be_stopped_without_opening_it() {
    let dir = tempdir().unwrap();
    let a = home(dir.path());
    let b = super::super::tests::new_space(&a);
    let request = review(&a, &b);
    let intent = a.remember_move(&request).unwrap();
    b.lock().unwrap();
    assert!(a.save_copy(&request, intent).is_err());
    let stop = a
        .review_address_move(request.tab.clone(), request.target.id.clone())
        .unwrap();
    assert!(!stop.available);
    a.stop_address_move(stop.tab, stop.receipt.unwrap())
        .unwrap();
    assert!(a.pending_address_moves().is_empty());
    assert_eq!(a.sidebar().essentials[0].id, request.tab);
    assert!(b.sidebar().locked);
    drop(b);
    let b = super::super::tests::unlock(&a, &request.target.id).unwrap();
    assert!(b.sidebar().rows.is_empty());
    assert!(a.confirm_address_move(request).is_err());
}

#[test]
fn an_offline_move_reaches_a_locked_peer_without_a_tab_in_the_ordinary_vault() {
    use super::super::tests::{new_space, unlock};
    use crate::peers::{paired, wait_for};
    let dir = tempdir().unwrap();
    let (rt, task, a, peer) = paired(dir.path());
    let from = a.create_isolated("Field notes".into()).unwrap();
    let to = new_space(&a);
    let target = to.partition_id().unwrap();
    wait_for("the two directory entries", || {
        peer.protected_spaces().len() == 1 && peer.isolated_spaces().len() == 1
    });
    let other_from = peer.open_isolated(from.partition_id().unwrap()).unwrap();
    let other_to = unlock(&peer, &target).unwrap();
    other_to.lock().unwrap();
    drop(other_to);
    let request = review(&from, &to);
    wait_for("the original Essential", || {
        other_from.sidebar().essentials.len() == 1
    });
    a.set_online(false);
    wait_for("both journals to go offline", || {
        !from.sidebar().connected && !to.sidebar().connected
    });
    let copy = from.confirm_address_move(request).unwrap();
    assert!(a.sidebar().rows.is_empty() && peer.sidebar().rows.is_empty());
    assert_eq!(other_from.sidebar().essentials.len(), 1);
    a.set_online(true);
    wait_for("the source close", || {
        other_from.sidebar().essentials.is_empty()
    });
    assert!(
        other_from
            .address_targets()
            .iter()
            .all(|t| t.kind == SpaceKind::Ordinary)
    );
    let other_to = unlock(&peer, &target).unwrap();
    wait_for("the protected tab", || other_to.sidebar().rows.len() == 1);
    assert_eq!(other_to.sidebar().rows[0].id, copy.id);
    assert!(other_to.recent().is_empty());
    assert!(peer.sidebar().rows.is_empty() && peer.recent().is_empty());
    assert!(peer.saved_tabs(String::new()).is_empty());
    drop((a, peer, from, to, other_from, other_to));
    task.abort();
    drop(rt);
    super::super::tests::scan(dir.path());
}
