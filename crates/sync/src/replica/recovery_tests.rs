mod resizes;
mod restore;
mod selections;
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

#[tokio::test]
async fn locking_hides_the_published_model_even_if_the_journal_cannot_be_read() {
    use crate::{Client, Profile};
    let (peer, _, key) = peers();
    let client = Client::start_with_network(
        Path::new(":memory:"),
        Profile {
            endpoint: "ws://127.0.0.1:8080/v1/live".into(),
            binding: peer.binding(),
            token: Key::generate().encode(),
            key: key.clone(),
        },
        false,
    )
    .unwrap();
    let tab = Id::new_v4();
    let op = client.edit(open(tab)).unwrap();
    let mut observer = client.subscribe();
    assert_eq!(observer.borrow_and_update().last_edit, Some(op));
    {
        let replica = client.shared.db.lock().unwrap();
        // Hide the real journal from this connection without touching it.
        replica
            .db
            .execute_batch("CREATE TEMP TABLE journal(unavailable)")
            .unwrap();
        // Publishing the unlocked overlay needs no further database read.
        assert_eq!(replica.pending_count().unwrap(), 1);
        client.shared.publish(&replica).unwrap();
    }
    let _ = observer.borrow_and_update();
    let locked = client.lock();
    assert!(client.shared.db.lock().unwrap().pending_count().is_err());
    assert!(client.snapshot().model.is_none());
    assert!(observer.has_changed().unwrap());
    assert!(observer.borrow().last_edit.is_none());
    assert_eq!(observer.borrow().pending, 1);
    locked.unwrap();

    client
        .shared
        .db
        .lock()
        .unwrap()
        .db
        .execute_batch("DROP TABLE temp.journal")
        .unwrap();
    client.unlock(Key::decode(&key).unwrap()).unwrap();
    let view = client.snapshot();
    assert_eq!(
        view.model.as_ref().unwrap().tab(tab).unwrap().url.revision,
        op
    );
    assert_eq!(view.pending, 1);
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
            let close = phone.local(Command::close(id)).unwrap();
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
            envelope: phone.local(Command::close(id)).unwrap(),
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
    let ours = desk.local(Command::close(ids[1])).unwrap();
    let close = Command::close;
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
fn navigate(id: Id, prior: Id, path: &str) -> Command {
    Command::Navigate {
        id,
        prior,
        url: format!("https://sample.test/{path}"),
    }
}

#[test]
fn a_competing_branch_keeps_only_the_last_local_address() {
    for locked in [false, true] {
        for batch in [false, true] {
            for same_url in [false, true] {
                let (mut phone, mut desk, key) = peers();
                let id = Id::new_v4();
                let first = Entry {
                    seq: 1,
                    envelope: desk.local(open(id)).unwrap(),
                };
                let start = first.envelope.header.op;
                desk.receive(first.clone()).unwrap();
                phone.receive(first).unwrap();
                let middle = desk.local(navigate(id, start, "step")).unwrap();
                let last = desk.local(navigate(id, middle.header.op, "last")).unwrap();
                let revision = last.header.op;
                assert!(desk.settled(start));
                assert!(!desk.settled(revision));
                let winner = phone
                    .local(navigate(id, start, if same_url { "last" } else { "other" }))
                    .unwrap();
                let log = [
                    Entry {
                        seq: 2,
                        envelope: winner,
                    },
                    Entry {
                        seq: 3,
                        envelope: middle,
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
                    assert!(desk.read_local::<Vec<ClosedTab>>(CLOSED).is_err());
                    desk.unlock(Key::decode(&key).unwrap()).unwrap();
                }
                desk.receive_batch(&log).unwrap();
                phone.receive_batch(&log).unwrap();
                assert_eq!(desk.lost().unwrap().len(), 2);
                assert!(!desk.settled(revision));
                assert!(desk.settled(log[0].envelope.header.op));
                assert_eq!(desk.view(), phone.view());
                assert!(
                    phone
                        .read_local::<Vec<ClosedTab>>(CLOSED)
                        .unwrap()
                        .is_empty()
                );
                let saved = desk.read_local::<Vec<ClosedTab>>(CLOSED).unwrap();
                if same_url {
                    assert!(saved.is_empty());
                } else {
                    assert_eq!(saved.len(), 1);
                    assert!(saved[0].displaced && saved[0].token.is_some());
                    assert_eq!(saved[0].url, "https://sample.test/last");
                    desk.lock();
                    desk.unlock(Key::decode(&key).unwrap()).unwrap();
                    assert_eq!(saved, desk.read_local::<Vec<ClosedTab>>(CLOSED).unwrap());
                }
            }
        }
    }
}

#[test]
fn a_late_conflicting_operation_cannot_replace_an_accepted_local_address() {
    let (mut phone, mut desk, _) = peers();
    let id = Id::new_v4();
    let first = Entry {
        seq: 1,
        envelope: phone.local(open(id)).unwrap(),
    };
    let prior = first.envelope.header.op;
    phone.receive(first.clone()).unwrap();
    desk.receive(first).unwrap();
    let winner = desk.local(navigate(id, prior, "won")).unwrap();
    let stale = phone.local(navigate(id, prior, "old")).unwrap();
    desk.receive_batch(&[
        Entry {
            seq: 2,
            envelope: winner,
        },
        Entry {
            seq: 3,
            envelope: stale,
        },
    ])
    .unwrap();
    assert!(
        desk.read_local::<Vec<ClosedTab>>(CLOSED)
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        desk.view().unwrap().tab(id).unwrap().url.value,
        "https://sample.test/won"
    );
}
#[test]
fn an_unreadable_remote_edit_received_while_locked_cannot_hide_local_work() {
    // An authenticated prefix can include closes. An edit after the bad
    // envelope can already be on the server when this device unlocks.
    let (mut phone, mut desk, key) = peers();
    let [gone, keep, ours, late] = std::array::from_fn(|_| Id::new_v4());
    let initial = phone.local(open(gone)).unwrap();
    desk.receive(Entry {
        seq: 1,
        envelope: initial,
    })
    .unwrap();
    desk.checkpoint().unwrap();
    let ours = desk.local(open(ours)).unwrap();
    desk.lock();
    let mut broken = phone.local(open(Id::new_v4())).unwrap();
    broken.sealed.push('*');
    let tail = [
        phone.local(Command::close(gone)).unwrap(),
        phone.local(open(keep)).unwrap(),
        broken,
        ours.clone(),
        phone.local(Command::close(keep)).unwrap(),
    ];
    for (i, envelope) in tail.into_iter().enumerate() {
        desk.receive(Entry {
            seq: 2 + i as u64,
            envelope,
        })
        .unwrap();
    }
    assert!(desk.unlock(Key::generate()).is_err());
    assert!(desk.view().is_none());
    desk.unlock(Key::decode(&key).unwrap()).unwrap();
    let before = desk.view().unwrap();
    assert!(before.tab(gone).is_none());
    assert!(before.tab(keep).is_some());
    assert_eq!(before.nodes.len(), 2);
    assert!(!desk.settled(ours.header.op));
    assert_eq!((desk.received(), desk.applied()), (6, 3));
    let record: Vec<ClosedTab> = desk.read_local(CLOSED).unwrap();
    assert_eq!(record.len(), 1);
    let local = desk.local(open(late)).unwrap();
    assert!(desk.pending().unwrap().is_empty());
    assert_eq!(desk.pending_count().unwrap(), 2);
    assert!(
        desk.receive(Entry {
            seq: 7,
            envelope: local
        })
        .is_err()
    );
    desk.checkpoint().unwrap();
    desk.lock();
    desk.unlock(Key::decode(&key).unwrap()).unwrap();
    assert_eq!(desk.view().unwrap().nodes.len(), 3);
    assert_eq!(desk.read_local::<Vec<ClosedTab>>(CLOSED).unwrap(), record);
}
#[test]
fn unknown_commands_pause_only_a_new_peer_tail() {
    let (mut phone, mut desk, secret) = peers();
    let key = || Key::decode(&secret).unwrap();
    let mut next = phone.local(open(Id::new_v4())).unwrap();
    next.sealed = key()
        .seal(
            ("command", next.header),
            &serde_json::json!({"FutureEdit":{}}),
        )
        .unwrap();
    desk.lock();
    desk.receive(Entry {
        seq: 1,
        envelope: next,
    })
    .unwrap();
    desk.unlock(key()).unwrap();
    assert_eq!(desk.held, Some(Stop::Unsupported));
    assert_eq!((desk.received(), desk.applied()), (1, 0));
    desk.lock();
    // Damage to a row the device already applied is not a newer command.
    desk.applied = 1;
    assert!(desk.unlock(key()).is_err());
    assert!(desk.view().is_none());
}

#[test]
fn own_unconfirmed_edits_cannot_be_ignored_during_unlock() {
    let (_, mut desk, secret) = peers();
    let mut changed = desk.local(open(Id::new_v4())).unwrap();
    desk.lock();
    changed.sealed.push('*');
    desk.db
        .execute(
            "UPDATE journal SET envelope=?",
            [serde_json::to_vec(&changed).unwrap()],
        )
        .unwrap();
    assert!(desk.unlock(Key::decode(&secret).unwrap()).is_err());
    assert!(desk.view().is_none());
    assert!(desk.held.is_none());
}
#[test]
fn a_generic_batch_cannot_remove_several_existing_items() {
    let (mut owner, _, _) = peers();
    let ids = [Id::new_v4(), Id::new_v4()];
    for id in ids {
        owner.local(open(id)).unwrap();
    }
    let before = owner.pending().unwrap();
    let proposal = || ids.map(Command::close);
    assert!(
        owner
            .local_batch(|_, add| {
                for close in proposal() {
                    add(close);
                }
                Ok(())
            })
            .is_err()
    );
    assert!(
        owner
            .local_group_with(17, |_| Ok((proposal().to_vec(), "data")))
            .is_err()
    );
    assert_eq!(owner.read_local::<String>(17).unwrap(), "");
    assert_eq!(owner.pending().unwrap(), before);
    assert_eq!(owner.view().unwrap().nodes.len(), 2);
    // Opening and retiring a transient item inside one transaction
    // cannot remove any existing tab.
    owner
        .local_batch(|_, add| {
            for _ in 0..3 {
                let id = Id::new_v4();
                add(open(id));
                add(Command::close(id));
            }
            Ok(())
        })
        .unwrap();
    assert_eq!(owner.view().unwrap().nodes.len(), 2);
    assert_eq!(owner.pending().unwrap().last().unwrap().header.counter, 8);
}
#[test]
fn closing_a_reviewed_set_retains_the_whole_local_undo_or_nothing() {
    let (mut owner, _, secret) = peers();
    let ids: Vec<_> = (0..43).map(|_| Id::new_v4()).collect();
    owner
        .local_batch(|_, add| {
            for &id in &ids {
                add(open(id));
            }
            Ok(())
        })
        .unwrap();
    let before = owner.pending().unwrap();
    let targets = &ids[1..42];
    assert!(
        owner
            .close_reviewed(targets, |_| anyhow::bail!("Page changed."))
            .is_err()
    );
    assert!(owner.close_reviewed(&[ids[0], ids[0]], |_| Ok(())).is_err());
    assert!(
        owner
            .close_reviewed(&[ids[0], Id::new_v4()], |_| Ok(()))
            .is_err()
    );
    owner
        .db
        .execute_batch(
            "CREATE TRIGGER reject_third BEFORE INSERT ON journal
        WHEN NEW.local_counter=46 BEGIN SELECT RAISE(FAIL,'no room'); END;",
        )
        .unwrap();
    assert!(owner.close_reviewed(targets, |_| Ok(())).is_err());
    owner
        .db
        .execute_batch("DROP TRIGGER reject_third;")
        .unwrap();
    assert_eq!(owner.pending().unwrap(), before);
    assert_eq!(owner.view().unwrap().nodes.len(), ids.len());
    assert!(
        owner
            .read_local::<Vec<ClosedTab>>(CLOSED)
            .unwrap()
            .is_empty()
    );
    owner.close_reviewed(targets, |_| Ok(())).unwrap();
    let pending = owner.pending().unwrap();
    let batch = &pending[before.len()..];
    let key = Key::decode(&secret).unwrap();
    for (index, item) in batch.iter().enumerate() {
        let cmd = key
            .open::<Command>(("command", item.header), &item.sealed)
            .unwrap();
        assert_eq!(
            cmd,
            Command::Close {
                id: targets[index],
                group: Some(mellow_model::CloseGroup {
                    first: batch[0].header.op,
                    index: index as u32,
                    count: targets.len() as u32,
                }),
            }
        );
    }
    let unreviewed = Command::Close {
        id: ids[0],
        group: Some(mellow_model::CloseGroup {
            first: batch[0].header.op,
            index: 0,
            count: 2,
        }),
    };
    assert!(owner.local(unreviewed).is_err());
    assert_eq!(owner.pending().unwrap(), pending);
    owner.lock();
    owner.unlock(Key::decode(&secret).unwrap()).unwrap();
    assert_eq!(owner.view().unwrap().nodes.len(), 2);
    let list = owner.read_local::<Vec<ClosedTab>>(CLOSED).unwrap();
    assert_eq!(list.len(), 41);
    assert!(list[0].group.is_some());
    for (offset, (item, id)) in list.iter().zip(targets).enumerate() {
        assert_eq!(item.original, Some(*id));
        assert_eq!(item.group, list[0].group);
        assert_eq!(item.at.before, Some(ids[offset + 2]));
    }
    let mut list = list;
    for _ in 0..29 {
        ClosedTab::from_model(owner.view().unwrap(), ids[0])
            .unwrap()
            .push(&mut list);
    }
    assert_eq!(list.len(), 70);
    ClosedTab::from_model(owner.view().unwrap(), ids[0])
        .unwrap()
        .push(&mut list);
    assert_eq!(list.len(), 30);
    assert!(list.iter().all(|item| item.group.is_none()));
}
#[test]
fn reconnect_undo_uses_the_local_address_even_when_navigation_and_close_arrive_separately() {
    for pending in [false, true] {
        for split in [true, false] {
            let (mut phone, mut desk, _) = peers();
            let id = Id::new_v4();
            let first = Entry {
                seq: 1,
                envelope: desk.local(open(id)).unwrap(),
            };
            let start = first.envelope.header.op;
            desk.receive(first.clone()).unwrap();
            phone.receive(first).unwrap();
            if pending {
                desk.local(navigate(id, start, "offline")).unwrap();
            }
            desk.replay_view(true);
            let log = [
                Entry {
                    seq: 2,
                    envelope: phone.local(navigate(id, start, "not-seen")).unwrap(),
                },
                Entry {
                    seq: 3,
                    envelope: phone.local(Command::close(id)).unwrap(),
                },
                Entry {
                    seq: 4,
                    envelope: phone.local(Command::close(id)).unwrap(),
                },
            ];
            if split {
                for entry in &log {
                    desk.receive(entry.clone()).unwrap();
                }
            } else {
                desk.receive_batch(&log).unwrap();
            }
            desk.replay_view(false);
            let saved = desk.read_local::<Vec<ClosedTab>>(CLOSED).unwrap();
            assert_eq!(saved.len(), 1);
            let expected = if pending {
                "https://sample.test/offline"
            } else {
                "https://sample.test/"
            };
            assert_eq!(saved[0].url, expected);
            assert!(!saved[0].displaced);
        }
    }
}

#[test]
fn reconnect_preserves_a_new_local_navigation_before_a_late_close() {
    let (mut phone, mut desk, _) = peers();
    let id = Id::new_v4();
    let first = Entry {
        seq: 1,
        envelope: desk.local(open(id)).unwrap(),
    };
    let start = first.envelope.header.op;
    desk.receive(first.clone()).unwrap();
    phone.receive(first).unwrap();
    desk.replay_view(true);
    desk.local(navigate(id, start, "during-replay")).unwrap();
    desk.receive(Entry {
        seq: 2,
        envelope: phone.local(Command::close(id)).unwrap(),
    })
    .unwrap();
    let saved = desk.read_local::<Vec<ClosedTab>>(CLOSED).unwrap();
    assert_eq!(saved.len(), 1);
    assert_eq!(saved[0].url, "https://sample.test/during-replay");
}

/// Written by the last build that had a second Chromium engine: a
/// checkpoint, confirmed and unsent edits, and a closed tab, all naming it.
#[test]
fn a_database_naming_the_former_chromium_engine_still_opens() {
    use mellow_model::{Engine, Target};
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("replica.sqlite");
    let recorded = include_bytes!("recovery_tests/chromium-ubo.database");
    std::fs::write(&path, recorded).unwrap();
    let id = Id::from_u128;
    let binding = Binding {
        stream: Stream {
            server: id(1),
            scope: id(2),
            epoch: id(3),
        },
        device: id(4),
    };
    let open = || Replica::open(&path, binding, Key::decode(&"A".repeat(43)).unwrap()).unwrap();
    let mut replica = open();
    assert_eq!(
        (replica.applied(), replica.pending_count().unwrap()),
        (6, 3)
    );
    let chromium = Some(Engine::Chromium);
    let model = replica.view().unwrap();
    assert_eq!(model.global.value, chromium);
    assert_eq!(model.spaces[&HOME].engine.value, chromium);
    assert_eq!(model.requested(id(20)), chromium);
    let closed = replica.read_local::<Vec<ClosedTab>>(CLOSED).unwrap();
    assert!(closed.iter().any(|tab| tab.engine == chromium));
    // The unsent edits keep their recorded bytes. A peer accepts them.
    for (index, envelope) in replica.pending().unwrap().into_iter().enumerate() {
        let seq = 7 + index as Seq;
        replica.receive(Entry { seq, envelope }).unwrap();
    }
    let prior = replica.view().unwrap().global.revision;
    replica
        .local(Command::Engine {
            target: Target::Global,
            prior,
            requested: Some(Engine::Gecko),
        })
        .unwrap();
    let expected = replica.snapshot().unwrap();
    replica.checkpoint().unwrap();
    drop(replica);
    assert_eq!(open().view(), Some(expected.as_ref()));
}

/// Written by b701bbdd, the last build without blocker settings. It applied
/// two edits, paused at the first setting, kept receiving while locked, and
/// made two edits of its own before and after that.
#[test]
fn a_database_that_paused_at_blocker_settings_resumes_with_all_of_them() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("replica.sqlite");
    let recorded = include_bytes!("recovery_tests/before-filters.database");
    std::fs::write(&path, recorded).unwrap();
    let id = Id::from_u128;
    let binding = Binding {
        stream: Stream {
            server: id(1),
            scope: id(2),
            epoch: id(3),
        },
        device: id(4),
    };
    let open = || Replica::open(&path, binding, Key::decode(&"A".repeat(43)).unwrap()).unwrap();
    let mut replica = open();
    assert_eq!(replica.held, None);
    assert_eq!((replica.received(), replica.applied()), (6, 6));
    let filters = replica.view().unwrap().filters.clone();
    assert!(!filters.enabled.value);
    assert_eq!(filters.sites["example.nl"].value, Some(false));
    assert_eq!(filters.rules[0].text, "||ads.test^");
    assert_eq!(
        replica.view().unwrap().space_order,
        [20, 21, 22, 40, 41].map(id)
    );
    let own = replica.pending().unwrap();
    assert_eq!(own.len(), 2);
    for (seq, envelope) in (7..).zip(own) {
        replica.receive(Entry { seq, envelope }).unwrap();
    }
    assert!(replica.lost().unwrap().is_empty());
    let expected = replica.snapshot().unwrap();
    replica.checkpoint().unwrap();
    drop(replica);
    assert_eq!(open().view(), Some(expected.as_ref()));
}
