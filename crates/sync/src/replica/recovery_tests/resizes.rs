use super::{open, peers};
use crate::{
    Replica,
    recovery::reviews::{DECISIONS, Decisions},
};
use mellow_model::{Axis, Command, HOME, Id, Pane};
use mellow_wire::{Entry, Envelope};

struct Race {
    desk: Replica,
    phone: Replica,
    grid: Id,
    root: Id,
}

fn deliver(desk: &mut Replica, phone: &mut Replica, envelope: Envelope) {
    assert_eq!(desk.received(), phone.received());
    let entry = Entry {
        seq: desk.received() + 1,
        envelope,
    };
    desk.receive(entry.clone()).unwrap();
    phone.receive(entry).unwrap();
}

fn resize(peer: &mut Replica, id: Id, divider: Id, percent: u8) -> Envelope {
    let grid = &peer.view().unwrap().grids[&id];
    let mut tree = grid.tree.clone();
    assert!(tree.set_divider(divider, percent, Axis::Horizontal));
    peer.local(Command::Grid {
        id,
        space: HOME,
        prior: Some(grid.revision),
        tree: Some(tree),
    })
    .unwrap()
}

fn race() -> Race {
    let (mut desk, mut phone, _) = peers();
    let [a, b, c, grid, root, nested] = std::array::from_fn(|_| Id::new_v4());
    for id in [a, b, c] {
        let start = desk.local(open(id)).unwrap();
        deliver(&mut desk, &mut phone, start);
    }
    let mut tree = Pane::Tab {
        tab: a,
        pane: Id::new_v4(),
    };
    assert!(tree.split(a, b, Axis::Horizontal, root, Id::new_v4()));
    assert!(tree.split(a, c, Axis::Horizontal, nested, Id::new_v4()));
    let start = desk
        .local(Command::Grid {
            id: grid,
            space: HOME,
            prior: None,
            tree: Some(tree),
        })
        .unwrap();
    deliver(&mut desk, &mut phone, start);
    let first = resize(&mut desk, grid, root, 65);
    let second = resize(&mut phone, grid, nested, 41);
    deliver(&mut desk, &mut phone, first);
    deliver(&mut desk, &mut phone, second);
    assert_eq!(phone.lost().unwrap().len(), 1);
    assert_eq!(desk.view(), phone.view());
    Race {
        desk,
        phone,
        grid,
        root,
    }
}

#[test]
fn the_automatic_edit_cannot_start_another_round_of_retries() {
    let Race {
        mut desk,
        mut phone,
        grid,
        root,
    } = race();
    let initial = phone.lost().unwrap()[0].op;
    let automatic = phone.merge_last_resize(0).unwrap();
    let decision: Decisions = phone.read_local(DECISIONS).unwrap();
    assert!(decision.contains(&initial));
    assert_eq!(decision.automatic, Some(automatic.header.op));
    assert_eq!(phone.pending_count().unwrap(), 1);
    let newer = resize(&mut desk, grid, root, 32);
    deliver(&mut desk, &mut phone, newer);
    deliver(&mut desk, &mut phone, automatic);
    assert!(phone.merge_last_resize(1).is_none());
    assert_eq!(phone.pending_count().unwrap(), 0);
    assert_eq!(phone.lost().unwrap().len(), 2);
    assert!(!decision.contains(&phone.lost().unwrap()[1].op));
    assert_eq!(desk.view(), phone.view());
}

#[test]
fn failed_storage_keeps_the_review_and_does_not_change_the_model() {
    let Race {
        desk, mut phone, ..
    } = race();
    let original = phone.lost().unwrap()[0].op;
    phone.db.execute_batch(
        "CREATE TRIGGER quota BEFORE INSERT ON journal WHEN NEW.seq IS NULL BEGIN SELECT RAISE(FAIL,'quota'); END;"
    ).unwrap();
    assert!(phone.merge_last_resize(0).is_none());
    assert_eq!(phone.view(), desk.view());
    assert_eq!(phone.pending_count().unwrap(), 0);
    assert!(
        !phone
            .read_local::<Decisions>(DECISIONS)
            .unwrap()
            .contains(&original)
    );
    phone.db.execute_batch("DROP TRIGGER quota").unwrap();
    let merged = phone.merge_last_resize(0).unwrap();
    assert_eq!(phone.pending().unwrap(), vec![merged]);
}

#[test]
fn incomplete_history_or_unconfirmed_input_disables_the_merge() {
    for skip in 0..4 {
        let Race { mut phone, .. } = race();
        match skip {
            0 => {
                phone
                    .db
                    .execute("DELETE FROM journal WHERE seq=4", [])
                    .unwrap();
            }
            1 => {
                phone
                    .db
                    .execute("UPDATE journal SET envelope=X'01' WHERE seq=5", [])
                    .unwrap();
            }
            2 => {
                phone.local(open(Id::new_v4())).unwrap();
            }
            _ => phone.lock(),
        }
        let count = phone.pending_count().unwrap();
        assert!(phone.merge_last_resize(0).is_none());
        assert_eq!(phone.pending_count().unwrap(), count);
    }
}
