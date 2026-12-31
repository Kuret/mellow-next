//! Delay the first watermark so every intermediate address is observable.
use super::{Change, Document, Id, Session};
use crate::peers::wait_for;
use axum::{
    Router,
    extract::ws::{Message, WebSocketUpgrade},
    routing::get,
};
use mellow_model::{Command, HOME, Placement};
use mellow_sync::{Binding, Key, Profile, Replica};
use mellow_wire::{Entry, Reply, Request, Stream};
use std::{sync::mpsc, time::Duration};
use tokio::{net::TcpListener, runtime::Builder};

#[test]
fn a_live_page_only_follows_the_final_address_after_reconnect() {
    let dir = tempfile::tempdir().unwrap();
    let service = Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    let listener = service.block_on(TcpListener::bind("127.0.0.1:0")).unwrap();
    let endpoint = format!("ws://{}/v1/live", listener.local_addr().unwrap());
    let (online, sockets) = mpsc::channel();
    let connected = || sockets.recv_timeout(Duration::from_secs(8)).unwrap();
    let route = get(move |upgrade: WebSocketUpgrade| async move {
        upgrade.on_upgrade(move |mut ws| async move {
            let Some(Ok(Message::Text(text))) = ws.recv().await else {
                return;
            };
            // Drive only the sidebar. The ordinary history subscription has
            // an independent cursor and can't answer for a page revision.
            if !matches!(
                serde_json::from_str::<Request>(&text),
                Ok(Request::Follow { .. })
            ) {
                return;
            }
            let (replies, mut reader) = tokio::sync::mpsc::unbounded_channel::<Reply>();
            online.send(replies).unwrap();
            loop {
                tokio::select! {
                    _ = ws.recv() => break,
                    reply = reader.recv() => {
                        let Some(reply) = reply else { break };
                        let raw = serde_json::to_string(&reply).unwrap();
                        if ws.send(Message::Text(raw.into())).await.is_err() { break; }
                    }
                }
            }
        })
    });
    let server = service.spawn(async move {
        axum::serve(listener, Router::new().route("/v1/live", route))
            .await
            .unwrap()
    });
    let stream = Stream {
        server: Id::new_v4(),
        scope: Id::new_v4(),
        epoch: Id::new_v4(),
    };
    let binding = || Binding {
        device: Id::new_v4(),
        stream,
    };
    let key = Key::generate();
    let profile = Profile {
        endpoint,
        binding: binding(),
        key: key.encode(),
        token: Key::generate().encode(),
    };
    let core = Session::import_profile(
        dir.path().join("client").to_str().unwrap().into(),
        serde_json::to_vec(&profile).unwrap(),
    )
    .unwrap();
    let mut peer = Replica::open(&dir.path().join("peer"), binding(), key).unwrap();
    let id = Id::new_v4();
    let initial = Entry {
        seq: 1,
        envelope: peer
            .local(Command::Open {
                id,
                at: Placement::end(HOME),
                title: "Start".into(),
                url: "https://start.test/".into(),
            })
            .unwrap(),
    };
    let watermark = |head| Reply::Watermark {
        stream,
        head,
        checkpoint: None,
        frames: None,
        frame_counts: None,
        compact: None,
    };
    let send = connected();
    send.send(Reply::Entry(initial.clone())).unwrap();
    send.send(watermark(1)).unwrap();
    wait_for("the first address", || {
        core.sidebar().connected && core.sidebar().sequence == 1
    });
    let initial_visit = core.current_visit(id.to_string()).unwrap();
    let mut clean = Document::new(initial_visit.clone(), "Start".into());
    let mut edited = Document::new(initial_visit, "Notes".into());
    edited.dirty = true;
    let disconnect = || {
        core.set_online(false);
        wait_for("the offline device", || {
            core.client.snapshot().connection == mellow_sync::Connection::Offline
        });
    };
    disconnect();
    core.set_online(true);
    let mut send = connected();
    send.send(Reply::Entry(initial.clone())).unwrap();
    let mut prior = initial.envelope.header.op;
    for (seq, path) in [(2, "missed"), (3, "latest")] {
        let envelope = peer
            .local(Command::Navigate {
                id,
                prior,
                url: format!("https://example.test/{path}"),
            })
            .unwrap();
        prior = envelope.header.op;
        let entry = Entry { seq, envelope };
        send.send(Reply::Entry(entry.clone())).unwrap();
        wait_for("an intermediate address", || core.sidebar().sequence == seq);
        assert!(!core.sidebar().connected);
        assert_eq!(clean.reconcile(&core), Change::Unchanged);
        assert_eq!(edited.reconcile(&core), Change::Unchanged);
        assert!(!clean.should_follow() && !edited.should_follow());
        assert!(!core.can_resume_following());
        assert!(!clean.detached() && !edited.detached());
        if seq == 2 {
            disconnect();
            assert_eq!(clean.reconcile(&core), Change::Unchanged);
            assert_eq!(edited.reconcile(&core), Change::Unchanged);
            core.set_online(true);
            send = connected();
            send.send(Reply::Entry(entry)).unwrap();
        }
    }
    send.send(watermark(3)).unwrap();
    wait_for("the initial watermark", || core.sidebar().connected);
    assert_eq!(clean.reconcile(&core), Change::Retire);
    assert_eq!(edited.reconcile(&core), Change::Preserve);
    assert!(clean.should_follow() && edited.should_follow());
    assert!(core.can_resume_following());
    assert_eq!(
        core.current_visit(id.to_string()).unwrap().url,
        "https://example.test/latest"
    );
    // A close and a lock must not wait for the remaining backlog.
    let mut last = Document::new(core.current_visit(id.to_string()).unwrap(), "Latest".into());
    let tip = peer.pending().unwrap().pop().unwrap();
    disconnect();
    core.set_online(true);
    let send = connected();
    send.send(Reply::Entry(Entry {
        seq: 3,
        envelope: tip,
    }))
    .unwrap();
    let transient = Entry {
        seq: 4,
        envelope: peer
            .local(Command::Navigate {
                id,
                prior,
                url: "https://example.test/unseen".into(),
            })
            .unwrap(),
    };
    send.send(Reply::Entry(transient.clone())).unwrap();
    wait_for("the replayed navigation", || core.sidebar().sequence == 4);
    assert_eq!(last.reconcile(&core), Change::Unchanged);
    disconnect();
    core.set_online(true);
    let send = connected();
    send.send(Reply::Entry(transient)).unwrap();
    send.send(Reply::Entry(Entry {
        seq: 5,
        envelope: peer.local(Command::close(id)).unwrap(),
    }))
    .unwrap();
    wait_for("the close", || core.sidebar().sequence == 5);
    assert_eq!(last.reconcile(&core), Change::Retire);
    assert!(!last.should_follow());
    assert_eq!(
        core.reopen(String::new()).unwrap().url,
        "https://example.test/latest"
    );
    server.abort();
}
