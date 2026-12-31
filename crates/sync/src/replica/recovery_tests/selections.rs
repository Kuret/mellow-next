use super::*;
use mellow_model::{Axis, Pane};

fn entries(peer: &Replica) -> Vec<Entry> {
    peer.pending()
        .unwrap()
        .into_iter()
        .enumerate()
        .map(|(i, envelope)| Entry {
            seq: peer.received() + i as u64 + 1,
            envelope,
        })
        .collect()
}

fn setup(ids: &[Id]) -> (Replica, Replica, String) {
    let (mut phone, mut desk, secret) = peers();
    phone
        .local_batch(|_, add| {
            for &id in ids {
                add(open(id));
            }
            Ok(())
        })
        .unwrap();
    let initial = entries(&phone);
    desk.receive_batch(&initial).unwrap();
    phone.receive_batch(&initial).unwrap();
    (phone, desk, secret)
}

fn saved(peer: &Replica) -> Vec<ClosedTab> {
    peer.read_local(CLOSED).unwrap()
}

#[test]
fn peer_undo_uses_the_layout_visible_before_the_close_batch() {
    let ids = [Id::new_v4(), Id::new_v4()];
    let mut tree = Pane::Tab {
        tab: ids[0],
        pane: Id::new_v4(),
    };
    assert!(tree.split(ids[0], ids[1], Axis::Horizontal, Id::new_v4(), Id::new_v4()));
    for seen in [false, true] {
        let (mut phone, mut desk, _) = setup(&ids);
        phone
            .local(Command::Grid {
                id: Id::new_v4(),
                space: HOME,
                prior: None,
                tree: Some(tree.clone()),
            })
            .unwrap();
        phone.close_reviewed(&ids, |_| Ok(())).unwrap();
        let batch = entries(&phone);
        if seen {
            desk.receive_batch(&batch[..1]).unwrap();
            desk.receive_batch(&batch[1..]).unwrap();
        } else {
            desk.receive_batch(&batch).unwrap();
        }
        let stack = saved(&desk);
        assert_eq!(stack.len(), 2);
        assert!(stack[0].group.is_some() && stack[0].group == stack[1].group);
        let split = stack.iter().find_map(|tab| tab.split.as_ref());
        assert_eq!(split, seen.then_some(&tree));
    }
}

#[test]
fn a_linked_undo_is_whole_after_separate_receipts_and_a_lock() {
    let ids: [Id; 44] = std::array::from_fn(|_| Id::new_v4());
    let (mut phone, mut desk, secret) = setup(&ids);
    let mut tree = Pane::Tab {
        tab: ids[1],
        pane: Id::new_v4(),
    };
    assert!(tree.split(
        ids[1],
        ids[17],
        Axis::Horizontal,
        Id::new_v4(),
        Id::new_v4()
    ));
    assert!(tree.split(ids[17], ids[42], Axis::Vertical, Id::new_v4(), Id::new_v4()));
    phone
        .local(Command::Grid {
            id: Id::new_v4(),
            space: HOME,
            prior: None,
            tree: Some(tree.clone()),
        })
        .unwrap();
    let grid = entries(&phone);
    desk.receive_batch(&grid).unwrap();
    phone.receive_batch(&grid).unwrap();
    let prior = desk.view().unwrap().tab(ids[17]).unwrap().url.revision;
    desk.local(Command::Navigate {
        id: ids[17],
        prior,
        url: "https://sample.test/desk".into(),
    })
    .unwrap();

    let selected = &ids[1..43];
    phone.close_reviewed(selected, |_| Ok(())).unwrap();
    let batch = entries(&phone);
    desk.receive_batch(&batch[..3]).unwrap();
    assert!(saved(&desk).iter().all(|item| item.group.is_none()));
    desk.checkpoint().unwrap();
    desk.lock();
    desk.receive_batch(&batch[3..36]).unwrap();
    assert!(desk.read_local::<Vec<ClosedTab>>(CLOSED).is_err());
    desk.unlock(Key::decode(&secret).unwrap()).unwrap();
    assert_eq!(saved(&desk).len(), 36);
    for entry in batch[36..].iter().cloned() {
        desk.receive(entry.clone()).unwrap();
        desk.receive(entry).unwrap();
    }
    let list = saved(&desk);
    let group = list[0].group.unwrap();
    assert_eq!(list.len(), selected.len());
    assert_eq!(list[16].url, "https://sample.test/desk");
    assert_eq!(
        list.iter()
            .filter_map(|tab| tab.split.as_ref())
            .collect::<Vec<_>>(),
        [&tree]
    );
    for (i, tab) in list.iter().enumerate() {
        assert_eq!(tab.group, Some(group));
        assert_eq!(tab.original, Some(selected[i]));
        assert_eq!(tab.at.after, Some(ids[i]));
        assert_eq!(tab.at.before, Some(ids[i + 2]));
    }
    assert_eq!(desk.view().unwrap().nodes.len(), 2);
}

#[test]
fn a_peer_only_groups_tabs_that_were_here_and_still_have_undo_entries() {
    for cleared in [false, true] {
        let ids: [Id; 4] = std::array::from_fn(|_| Id::new_v4());
        let known = if cleared { &ids[..] } else { &ids[..3] };
        let (mut phone, mut desk, _) = setup(known);
        desk.replay_view(true);
        if !cleared {
            phone.local(open(ids[3])).unwrap();
        }
        // The last tab can appear in the replay without ever being on screen.
        phone.close_reviewed(&ids, |_| Ok(())).unwrap();
        let log = entries(&phone);
        desk.receive_batch(&log[..2]).unwrap();
        if cleared {
            desk.write_local(CLOSED, &Vec::<ClosedTab>::new()).unwrap();
        }
        for item in &log[2..] {
            desk.receive(item.clone()).unwrap();
        }
        desk.replay_view(false);
        let list = saved(&desk);
        assert_eq!(list.len(), if cleared { 2 } else { 3 });
        assert!(list.iter().all(|item| item.group.is_none()));
    }
}

#[test]
fn an_unrelated_close_between_two_receipts_is_not_part_of_the_selection() {
    let ids: [Id; 5] = std::array::from_fn(|_| Id::new_v4());
    let (mut phone, mut desk, _) = setup(&ids);
    phone.close_reviewed(&ids[..3], |_| Ok(())).unwrap();
    let mut batch = entries(&phone);
    desk.receive(batch[0].clone()).unwrap();
    desk.local_with(CLOSED, |model, list: &mut Vec<ClosedTab>| {
        ClosedTab::from_model(model, ids[3]).unwrap().push(list);
        Ok(Command::close(ids[3]))
    })
    .unwrap();
    desk.receive_batch(&entries(&desk)).unwrap();
    for entry in &mut batch[1..] {
        entry.seq += 1;
    }
    desk.receive_batch(&batch[1..]).unwrap();
    let list = saved(&desk);
    assert_eq!(list.len(), 4);
    let group = list[0].group.unwrap();
    assert!(list[..3].iter().all(|item| item.group == Some(group)));
    assert!(list[3].group.is_none());
}
#[test]
fn longer_local_addresses_do_not_let_a_remote_group_block_sync() {
    // At 8,000 characters these tabs cannot all fit in our encrypted undo
    // slot. The other device reviewed only short URLs. Delivery must finish.
    let ids = (0..800).map(|_| Id::new_v4()).collect::<Vec<_>>();
    let (mut phone, mut desk, _) = setup(&ids);
    let path = "x".repeat(8000);
    desk.local_batch(|view, add| {
        for &id in &ids {
            add(Command::Navigate {
                id,
                prior: view.tab(id).unwrap().url.revision,
                url: format!("https://sample.test/{path}/{id}"),
            });
        }
        Ok(())
    })
    .unwrap();
    phone.close_reviewed(&ids, |_| Ok(())).unwrap();
    let next = Id::new_v4();
    phone.local(open(next)).unwrap();
    let batch = entries(&phone);
    desk.receive_batch(&batch).unwrap();
    assert_eq!(desk.applied(), batch.last().unwrap().seq);
    assert!(desk.view().unwrap().tab(next).is_some());
    let list = saved(&desk);
    assert_eq!(list.len(), 30);
    assert!(
        list.iter()
            .all(|item| item.group.is_none() && item.url.contains(&path))
    );
}
#[test]
fn restored_ids_identify_the_closed_tab_version_not_its_address() {
    let ids = [Id::new_v4(), Id::new_v4()];
    let (phone, desk, _) = setup(&ids);
    let mut model = desk.view().unwrap().clone();
    let closed = |model: &Model, id| ClosedTab::from_model(model, id).unwrap();
    let mut entry = closed(&model, ids[0]);
    let restored = entry.restored_id().unwrap();
    assert_ne!(ids[0], restored);
    assert_ne!(entry.token, Some(restored));
    assert_ne!(Some(restored), closed(&model, ids[1]).restored_id());
    assert_eq!(
        closed(phone.view().unwrap(), ids[0]).restored_id(),
        Some(restored)
    );
    let before = model.tab(ids[0]).unwrap().url.revision;
    model
        .apply(
            Id::new_v4(),
            &Command::DocumentTitle {
                id: ids[0],
                navigation: before,
                title: "Phone title".into(),
            },
        )
        .unwrap();
    assert_eq!(closed(&model, ids[0]).restored_id(), Some(restored));
    for command in [
        navigate(ids[0], before, "other"),
        Command::Rename {
            id: ids[0],
            prior: before,
            title: "Work".into(),
        },
        Command::Engine {
            target: mellow_model::Target::Tab(ids[0]),
            prior: before,
            requested: Some(mellow_model::Engine::Gecko),
        },
    ] {
        let mut changed = model.clone();
        changed.apply(Id::new_v4(), &command).unwrap();
        assert_ne!(closed(&changed, ids[0]).restored_id(), Some(restored));
    }
    entry.displaced = true;
    assert_eq!(entry.restored_id(), None);
    entry.displaced = false;
    entry.token = Some(Id::new_v4());
    assert_eq!(entry.restored_id(), None);
    entry.token = None;
    assert_eq!(entry.restored_id(), None);
}
