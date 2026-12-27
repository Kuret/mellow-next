use super::*;
use crate::recovery::{CLOSED, ClosedTab};
use mellow_model::{HOME, Placement};

fn peers() -> (Replica, Replica, String) {
    let stream = Stream {
        server: Id::new_v4(),
        scope: Id::new_v4(),
        epoch: Id::new_v4(),
    };
    let key = Key::generate().encode();
    let open = || {
        Replica::open(
            Path::new(":memory:"),
            Binding {
                stream,
                device: Id::new_v4(),
            },
            Key::decode(&key).unwrap(),
        )
        .unwrap()
    };
    (open(), open(), key)
}

fn open(id: Id) -> Command {
    Command::Open {
        id,
        at: Placement::end(HOME),
        title: "Shortlist".into(),
        url: "https://sample.test/".into(),
    }
}

#[test]
fn the_local_projection_survives_an_offline_close_with_or_without_a_lock() {
    for locked in [false, true] {
        for confirm_first in [false, true] {
            let (mut phone, mut desk, key) = peers();
            let id = Id::new_v4();
            let initial = Entry {
                seq: 1,
                envelope: phone.local(open(id)).unwrap(),
            };
            let prior = initial.envelope.header.op;
            phone.receive(initial.clone()).unwrap();
            desk.receive(initial).unwrap();
            desk.checkpoint().unwrap();
            let url = "https://sample.test/desktop";
            let latest = desk
                .local(Command::Navigate {
                    id,
                    prior,
                    url: url.into(),
                })
                .unwrap();
            let close = phone.local(Command::Close { id }).unwrap();
            let mut messages = vec![Entry {
                seq: 2,
                envelope: close,
            }];
            if confirm_first {
                messages[0].seq = 3;
                messages.insert(
                    0,
                    Entry {
                        seq: 2,
                        envelope: latest.clone(),
                    },
                );
            }
            if locked {
                desk.lock();
            }
            desk.receive_batch(&messages).unwrap();
            desk.receive_batch(&messages).unwrap();
            if locked {
                assert_eq!(desk.applied(), 1);
                assert!(desk.read_local::<Vec<ClosedTab>>(CLOSED).is_err());
                desk.unlock(Key::decode(&key).unwrap()).unwrap();
            }
            let stack = desk.read_local::<Vec<ClosedTab>>(CLOSED).unwrap();
            assert_eq!(stack.len(), 1);
            assert_eq!(stack[0].url, url);
            assert!(desk.view().unwrap().tab(id).is_none());
            if !confirm_first {
                desk.receive(Entry {
                    seq: 3,
                    envelope: latest,
                })
                .unwrap();
                assert_eq!(desk.lost().unwrap().len(), 1);
            }
            let raw: String = desk
                .db
                .query_row(
                    "SELECT sealed FROM local_state WHERE slot=?",
                    [CLOSED],
                    |r| r.get(0),
                )
                .unwrap();
            assert!(!raw.contains("sample.test"));
            desk.lock();
            desk.unlock(Key::decode(&key).unwrap()).unwrap();
            assert_eq!(desk.read_local::<Vec<ClosedTab>>(CLOSED).unwrap(), stack);
            desk.forget_local(CLOSED..=CLOSED).unwrap();
            desk.lock();
            desk.unlock(Key::decode(&key).unwrap()).unwrap();
            assert!(
                desk.read_local::<Vec<ClosedTab>>(CLOSED)
                    .unwrap()
                    .is_empty()
            );
        }
    }
}

#[test]
fn a_failed_undo_write_cannot_advance_an_applied_cursor() {
    for locked in [false, true] {
        let (mut phone, mut desk, key) = peers();
        let id = Id::new_v4();
        let initial = Entry {
            seq: 1,
            envelope: phone.local(open(id)).unwrap(),
        };
        desk.receive(initial).unwrap();
        let close = Entry {
            seq: 2,
            envelope: phone.local(Command::Close { id }).unwrap(),
        };
        desk.db.execute_batch("CREATE TRIGGER fail_undo BEFORE INSERT ON local_state BEGIN SELECT RAISE(ABORT,'quota'); END;").unwrap();
        if locked {
            desk.lock();
            desk.receive(close.clone()).unwrap();
            assert!(desk.unlock(Key::decode(&key).unwrap()).is_err());
            assert!(desk.view().is_none());
            assert_eq!(desk.received(), 2);
        } else {
            assert!(desk.receive(close.clone()).is_err());
            assert_eq!(desk.received(), 1);
            assert!(desk.view().unwrap().tab(id).is_some());
        }
        assert_eq!(desk.applied(), 1);
        desk.db.execute_batch("DROP TRIGGER fail_undo").unwrap();
        if locked {
            desk.unlock(Key::decode(&key).unwrap()).unwrap();
        }
        desk.receive(close).unwrap();
        assert_eq!(desk.applied(), 2);
        assert!(desk.view().unwrap().tab(id).is_none());
        assert_eq!(desk.read_local::<Vec<ClosedTab>>(CLOSED).unwrap().len(), 1);
    }
}

#[test]
fn invisible_opens_duplicate_closes_and_our_own_ack_do_not_fill_undo() {
    let (mut phone, mut desk, _) = peers();
    let ids = [Id::new_v4(), Id::new_v4(), Id::new_v4()];
    let entry = |seq, envelope| Entry { seq, envelope };
    let create = ids.map(|id| phone.local(open(id)).unwrap());
    desk.receive_batch(&[entry(1, create[0].clone()), entry(2, create[1].clone())])
        .unwrap();
    let ours = desk.local(Command::Close { id: ids[1] }).unwrap();
    let close = |id| Command::Close { id };
    desk.receive_batch(&[
        entry(3, create[2].clone()),
        entry(4, phone.local(close(ids[0])).unwrap()),
        entry(5, phone.local(close(ids[0])).unwrap()),
        entry(6, phone.local(close(ids[1])).unwrap()),
        entry(7, phone.local(close(ids[2])).unwrap()),
        entry(8, ours),
    ])
    .unwrap();
    assert_eq!(desk.read_local::<Vec<ClosedTab>>(CLOSED).unwrap().len(), 1);
    assert!(desk.view().unwrap().nodes.is_empty());
}
