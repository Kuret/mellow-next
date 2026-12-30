use super::*;

fn reopen(id: Id) -> Command {
    Command::Reopen {
        id,
        at: Placement::end(HOME),
        title: "Shortlist".into(),
        url: "https://sample.test/".into(),
        renamed: false,
        engine: None,
    }
}

#[test]
fn the_same_undo_receipt_does_not_hide_a_different_reopen_or_id_collision() {
    for different in [false, true] {
        let (mut phone, mut desk, _) = peers();
        let id = Id::new_v5(&Id::new_v4(), b"restore");
        let mut command = reopen(id);
        if let Command::Reopen { title, renamed, .. } = &mut command {
            *title = "Desktop".into();
            *renamed = different;
        }
        let winning = phone.local(reopen(id)).unwrap();
        let matching = desk.local(command).unwrap();
        let log = [
            Entry {
                seq: 1,
                envelope: winning,
            },
            Entry {
                seq: 2,
                envelope: matching,
            },
        ];
        desk.receive_batch(&log).unwrap();
        phone.receive_batch(&log).unwrap();
        assert_eq!(desk.lost().unwrap().len(), usize::from(different));
        assert_eq!(desk.view(), phone.view());
        assert_eq!(desk.view().unwrap().nodes.len(), 1);
    }
    let (mut phone, mut desk, _) = peers();
    let id = Id::new_v5(&Id::new_v4(), b"restore");
    let winning = phone.local(open(id)).unwrap();
    let other = desk.local(open(id)).unwrap();
    desk.receive_batch(&[
        Entry {
            seq: 1,
            envelope: winning,
        },
        Entry {
            seq: 2,
            envelope: other,
        },
    ])
    .unwrap();
    assert_eq!(desk.lost().unwrap()[0].reason, Conflict::Reused);
}

#[test]
fn competing_undo_keeps_the_last_address_visited_before_reconnect() {
    for locked in [false, true] {
        for batch in [false, true] {
            let (mut phone, mut desk, secret) = peers();
            let id = Id::new_v5(&Id::new_v4(), b"restore");
            let winning = phone.local(reopen(id)).unwrap();
            let local = desk.local(reopen(id)).unwrap();
            let step = desk.local(navigate(id, local.header.op, "step")).unwrap();
            let last = desk.local(navigate(id, step.header.op, "offline")).unwrap();
            let log = [
                Entry {
                    seq: 1,
                    envelope: winning,
                },
                Entry {
                    seq: 2,
                    envelope: local,
                },
                Entry {
                    seq: 3,
                    envelope: step,
                },
                Entry {
                    seq: 4,
                    envelope: last,
                },
            ];
            if locked {
                desk.lock();
            }
            if batch {
                desk.receive_batch(&log).unwrap();
            } else {
                for entry in &log {
                    desk.receive(entry.clone()).unwrap();
                }
            }
            if locked {
                desk.unlock(Key::decode(&secret).unwrap()).unwrap();
            }
            phone.receive_batch(&log).unwrap();
            assert_eq!(desk.view(), phone.view());
            let saved = desk.read_local::<Vec<ClosedTab>>(CLOSED).unwrap();
            assert_eq!(saved.len(), 1, "lock={locked} batch={batch}");
            assert!(saved[0].displaced);
            assert_eq!(saved[0].url, "https://sample.test/offline");
            assert!(saved[0].restored_id().is_none());
            assert!(
                phone
                    .read_local::<Vec<ClosedTab>>(CLOSED)
                    .unwrap()
                    .is_empty()
            );
            assert_eq!(desk.lost().unwrap().len(), 2);
        }
    }
}
