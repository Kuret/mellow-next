use super::{five, wait_for};
use crate::{Action, LabError, Session};
use std::sync::Arc;

const PASSWORD: &str = "synthetic five peer marsh phrase";
const SPACE: &str = "Marsh ledger";

/// Everything two unlocked devices must agree on for a row, including the
/// edit that last placed it and the one that set its address.
fn placed(session: &Session) -> Vec<[String; 5]> {
    session
        .sidebar()
        .rows
        .into_iter()
        .map(|row| {
            [
                row.id,
                row.title,
                row.url,
                row.position_id,
                row.navigation_id,
            ]
        })
        .collect()
}

fn order(session: &Session) -> Vec<String> {
    session
        .sidebar()
        .rows
        .into_iter()
        .map(|row| row.id)
        .collect()
}

fn title(session: &Session, id: &str) -> Option<String> {
    session
        .sidebar()
        .rows
        .into_iter()
        .find(|row| row.id == id)
        .map(|row| row.title)
}

fn settle(group: &[&Session], what: &str, ready: impl Fn() -> bool) {
    wait_for(what, || {
        ready()
            && group.iter().all(|peer| {
                let side = peer.sidebar();
                side.connected && side.pending == 0 && !side.locked
            })
            && group
                .windows(2)
                .all(|pair| pair[0].sidebar().sequence == pair[1].sidebar().sequence)
    });
}

fn agree(group: &[&Session]) {
    let first = group[0].sidebar();
    let rows = placed(group[0]);
    // Reopening a parked child can restart its live connection after settle.
    wait_for("all peers to be connected", || {
        let mut connected = true;
        for peer in group {
            let side = peer.sidebar();
            assert_eq!(placed(peer), rows);
            assert_eq!(side.space_name, first.space_name);
            assert_eq!(side.sequence, first.sequence);
            assert_eq!(side.conflicts, 0);
            assert_eq!(side.pending, 0);
            assert!(!side.locked);
            connected &= side.connected;
        }
        connected
    });
}

fn unlock(root: &Session, space: &str) -> Arc<Session> {
    root.open_protected(
        root.begin_protected().unwrap(),
        space.into(),
        PASSWORD.into(),
    )
    .unwrap()
}

/// Windows unlocks the Space once and locks it again. iOS never opens it.
/// Fold, Linux and macOS then move and rename tabs in the protected stream
/// and in the ordinary one. Each locked device opens the Space afterwards.
#[test]
fn two_locked_peers_open_a_protected_space_late_without_changing_ordinary_tabs() {
    let dir = tempfile::tempdir().unwrap();
    let (_runtime, task, online) = five(dir.path());
    let [fold, linux, macos, windows, ios] = &online;
    let roots: Vec<&Session> = online.iter().map(|peer| &**peer).collect();

    let ordinary: [String; 2] = std::array::from_fn(|n| {
        fold.open_url(String::new(), format!("https://ordinary{n}.test/"))
            .unwrap()
            .id
    });
    let fold_space = fold
        .create_named_protected(
            fold.begin_protected().unwrap(),
            SPACE.into(),
            PASSWORD.into(),
        )
        .unwrap();
    let private: [String; 2] = std::array::from_fn(|n| {
        fold_space
            .open_url(String::new(), format!("https://private{n}.test/"))
            .unwrap()
            .id
    });
    settle(&roots, "the numbered entry", || {
        roots
            .iter()
            .all(|peer| order(peer) == ordinary && peer.protected_spaces().len() == 1)
    });
    let space = fold.protected_spaces().remove(0).id;
    for peer in &roots {
        let listed = peer.protected_spaces();
        assert_eq!(listed[0].id, space);
        assert_eq!(listed[0].label, "Protected Space 1");
    }

    let linux_space = unlock(linux, &space);
    let macos_space = unlock(macos, &space);
    let parked = unlock(windows, &space);
    let editors = [&*fold_space, &*linux_space, &*macos_space];
    let unlocked = [editors[0], editors[1], editors[2], &*parked];
    settle(&unlocked, "the protected tabs on four peers", || {
        unlocked.iter().all(|peer| order(peer) == private)
    });
    agree(&unlocked);
    assert_eq!(parked.sidebar().space_name, SPACE);
    windows.lock_protected_spaces().unwrap();
    assert!(parked.sidebar().locked && !windows.sidebar().locked);

    // One edit in each stream per step. Three devices take turns.
    linux_space
        .perform(Action::MoveUp, private[1].clone(), String::new())
        .unwrap();
    linux
        .perform(Action::Rename, ordinary[0].clone(), "Ordinary note".into())
        .unwrap();
    settle(&editors, "the protected move", || {
        editors
            .iter()
            .all(|peer| order(peer) == [private[1].as_str(), private[0].as_str()])
    });
    settle(&roots, "the ordinary rename", || {
        roots
            .iter()
            .all(|peer| title(peer, &ordinary[0]).as_deref() == Some("Ordinary note"))
    });

    macos_space
        .perform(Action::Rename, private[0].clone(), "Quiet ledger".into())
        .unwrap();
    macos
        .perform(Action::MoveUp, ordinary[1].clone(), String::new())
        .unwrap();
    settle(&editors, "the protected rename", || {
        editors
            .iter()
            .all(|peer| title(peer, &private[0]).as_deref() == Some("Quiet ledger"))
    });
    settle(&roots, "the ordinary move", || {
        roots
            .iter()
            .all(|peer| order(peer) == [ordinary[1].as_str(), ordinary[0].as_str()])
    });

    let third = fold_space
        .open_url(String::new(), "https://private2.test/".into())
        .unwrap()
        .id;
    let extra = fold
        .open_url(String::new(), "https://ordinary2.test/".into())
        .unwrap()
        .id;
    settle(&editors, "the third protected tab", || {
        editors
            .iter()
            .all(|peer| peer.current_visit(third.clone()).is_some())
    });
    settle(&roots, "the third ordinary tab", || {
        roots
            .iter()
            .all(|peer| peer.current_visit(extra.clone()).is_some())
    });

    let private_order = [private[1].as_str(), third.as_str(), private[0].as_str()];
    macos_space
        .perform(Action::MoveUp, third.clone(), String::new())
        .unwrap();
    settle(&editors, "the second protected move", || {
        editors.iter().all(|peer| order(peer) == private_order)
    });
    linux_space
        .perform(Action::Rename, third.clone(), "Reed map".into())
        .unwrap();
    settle(&editors, "the second protected rename", || {
        editors
            .iter()
            .all(|peer| title(peer, &third).as_deref() == Some("Reed map"))
    });
    agree(&editors);
    agree(&roots);

    // Both locked devices followed the ordinary stream and saw nothing else.
    let ordinary_order = [ordinary[1].as_str(), ordinary[0].as_str(), extra.as_str()];
    for peer in [windows, ios] {
        assert_eq!(order(peer), ordinary_order);
        assert_eq!(title(peer, &ordinary[0]).as_deref(), Some("Ordinary note"));
        assert_eq!(peer.protected_spaces().len(), 1);
    }
    for peer in &roots {
        assert!(
            peer.sidebar()
                .spaces
                .iter()
                .all(|entry| entry.name != SPACE)
        );
        for word in ["ledger", "reed", "private"] {
            assert!(peer.find_tabs(String::new(), word.into(), 9).is_empty());
        }
        for id in private.iter().chain([&third]) {
            assert!(peer.current_visit(id.clone()).is_none());
        }
    }
    let hidden = parked.sidebar();
    assert!(hidden.locked && hidden.rows.is_empty() && hidden.essentials.is_empty());
    assert!(hidden.space_name.is_empty());
    assert!(!parked.protected_active() && !parked.protected_input());
    assert!(parked.current_visit(private[0].clone()).is_none());
    assert!(matches!(
        parked.perform(Action::Rename, private[0].clone(), "Leak".into()),
        Err(LabError::Locked)
    ));

    let before: Vec<_> = roots.iter().map(|peer| peer.sidebar()).collect();
    let unchanged = || {
        settle(&roots, "the ordinary stream to stay settled", || true);
        for (peer, was) in roots.iter().zip(&before) {
            assert_eq!(peer.sidebar(), *was);
        }
    };
    let shared = placed(&fold_space);
    let head = fold_space.sidebar().sequence;

    // iOS has no local copy of the Space and loads all of it from the relay.
    let ios_space = unlock(ios, &space);
    let joined = [editors[0], editors[1], editors[2], &*ios_space];
    settle(&joined, "iOS to load the protected Space", || {
        placed(&ios_space) == shared
    });
    agree(&joined);
    assert_eq!(order(&ios_space), private_order);
    assert_eq!(ios_space.sidebar().space_name, SPACE);
    assert_eq!(ios_space.sidebar().sequence, head);
    assert!(parked.sidebar().locked);
    unchanged();

    // Windows kept a locked copy. It opens again once the old handle is gone.
    drop(parked);
    let windows_space = unlock(windows, &space);
    let all = [
        editors[0],
        editors[1],
        editors[2],
        &*ios_space,
        &*windows_space,
    ];
    settle(&all, "Windows to replay the protected Space", || {
        placed(&windows_space) == shared
    });
    agree(&all);
    assert_eq!(windows_space.sidebar().sequence, head);
    unchanged();

    // The late copy can also write. Its edit builds on what it loaded.
    ios_space
        .perform(Action::Rename, private[1].clone(), "Late note".into())
        .unwrap();
    settle(&all, "the late rename", || {
        all.iter()
            .all(|peer| title(peer, &private[1]).as_deref() == Some("Late note"))
    });
    agree(&all);
    for peer in &all {
        assert_eq!(order(peer), private_order);
        assert_eq!(peer.sidebar().sequence, head + 1);
        assert_eq!(title(peer, &private[0]).as_deref(), Some("Quiet ledger"));
        assert_eq!(title(peer, &third).as_deref(), Some("Reed map"));
    }
    unchanged();
    task.abort();
}
