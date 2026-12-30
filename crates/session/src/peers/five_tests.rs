use super::{five, wait_for};
use crate::{Action, Session};
use std::sync::Arc;

fn titles(session: &Session) -> Vec<(String, String)> {
    session
        .sidebar()
        .rows
        .into_iter()
        .map(|row| (row.id, row.title))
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

fn agree(peers: &[Arc<Session>]) {
    let first = titles(&peers[0]);
    let sequence = peers[0].sidebar().sequence;
    for peer in peers {
        let side = peer.sidebar();
        assert_eq!(titles(peer), first);
        assert_eq!(side.sequence, sequence);
        assert_eq!(side.conflicts, 0);
        assert!(side.connected);
        assert_eq!(side.pending, 0);
    }
}

fn settle(peers: &[Arc<Session>], what: &str, ready: impl Fn() -> bool) {
    wait_for(what, || {
        ready()
            && peers.iter().all(|peer| {
                let side = peer.sidebar();
                side.connected && side.pending == 0
            })
            && peers
                .windows(2)
                .all(|pair| pair[0].sidebar().sequence == pair[1].sidebar().sequence)
    });
}

fn saved_title(session: &Session, title: &str) -> bool {
    session
        .saved_tabs(String::new())
        .iter()
        .any(|tab| tab.title == title)
}

fn handoff(watchers: &[Arc<Session>], anchor: &str, url: &str, name: &str) -> String {
    let [fold, linux, macos, windows, ..] = watchers else {
        unreachable!()
    };
    let tab = fold.open_url(String::new(), url.into()).unwrap();
    settle(watchers, "the opened tab", || {
        watchers
            .iter()
            .all(|peer| peer.current_visit(tab.id.clone()).is_some())
    });
    linux
        .perform(Action::MoveUp, tab.id.clone(), String::new())
        .unwrap();
    settle(watchers, "the moved tab", || {
        watchers.iter().all(|peer| {
            order(peer)
                .windows(2)
                .any(|pair| pair[0] == tab.id && pair[1] == anchor)
        })
    });
    macos
        .perform(Action::Rename, tab.id.clone(), name.into())
        .unwrap();
    settle(watchers, "the renamed tab", || {
        watchers.iter().all(|peer| {
            peer.sidebar()
                .rows
                .iter()
                .any(|row| row.id == tab.id && row.title == name)
        })
    });
    windows.close_tab(tab.id.clone()).unwrap();
    settle(watchers, "the closed tab", || {
        watchers
            .iter()
            .all(|peer| peer.current_visit(tab.id.clone()).is_none())
    });
    tab.id
}

#[test]
fn five_peers_hand_off_one_tab_then_catch_an_offline_unrelated_edit() {
    let dir = tempfile::tempdir().unwrap();
    let (_runtime, task, online) = five(dir.path());
    let [fold, _, _, windows, ios] = &online;
    let other = fold
        .open_url(String::new(), "https://other.test/".into())
        .unwrap();
    settle(&online, "the anchor tab", || {
        online
            .iter()
            .all(|peer| peer.current_visit(other.id.clone()).is_some())
    });

    let first = handoff(&online, &other.id, "https://handoff.test/", "Lake walk");
    agree(&online);
    for peer in [windows, ios, fold] {
        assert!(saved_title(peer, "Lake walk"));
    }
    let restored = ios.reopen(String::new()).unwrap();
    assert_ne!(restored.id, first);
    settle(&online, "the restored tab", || {
        online
            .iter()
            .all(|peer| peer.current_visit(restored.id.clone()).is_some())
    });
    agree(&online);
    assert_eq!(
        ios.sidebar()
            .rows
            .iter()
            .find(|row| row.id == restored.id)
            .unwrap()
            .title,
        "Lake walk"
    );
    windows.close_tab(restored.id.clone()).unwrap();
    settle(&online, "the second close", || {
        online
            .iter()
            .all(|peer| peer.current_visit(restored.id.clone()).is_none())
    });

    ios.set_online(false);
    wait_for("iOS to go offline", || !ios.sidebar().connected);
    ios.perform(Action::Rename, other.id.clone(), "Offline note".into())
        .unwrap();
    assert!(
        ios.sidebar()
            .rows
            .iter()
            .any(|row| row.id == other.id && row.title == "Offline note")
    );
    let missed = handoff(
        &online[..4],
        &other.id,
        "https://handoff-two.test/",
        "Morning walk",
    );
    assert!(ios.current_visit(missed.clone()).is_none());
    assert!(
        fold.sidebar()
            .rows
            .iter()
            .all(|row| row.title != "Offline note")
    );
    ios.set_online(true);
    settle(&online, "iOS to catch up", || {
        ios.sidebar().connected
            && online.iter().all(|peer| {
                peer.sidebar()
                    .rows
                    .iter()
                    .any(|row| row.id == other.id && row.title == "Offline note")
                    && peer.current_visit(missed.clone()).is_none()
            })
    });
    agree(&online);
    assert!(saved_title(windows, "Morning walk"));
    assert!(saved_title(fold, "Morning walk"));
    let back = windows.reopen(String::new()).unwrap();
    settle(&online, "the missed close restored", || {
        online
            .iter()
            .all(|peer| peer.current_visit(back.id.clone()).is_some())
    });
    agree(&online);
    assert_eq!(
        fold.sidebar()
            .rows
            .iter()
            .find(|row| row.id == back.id)
            .unwrap()
            .title,
        "Morning walk"
    );
    assert!(
        ios.sidebar()
            .rows
            .iter()
            .any(|row| row.id == other.id && row.title == "Offline note")
    );
    task.abort();
}
