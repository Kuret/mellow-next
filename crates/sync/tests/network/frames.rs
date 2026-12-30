use super::*;
use mellow_sync::{FrameCheck, FrameSample};

async fn check(peer: &Client, accepts: impl Fn(FrameCheck) -> bool) {
    timeout(Duration::from_secs(5), async {
        while !accepts(peer.frame_check()) {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("No matching sample: {:?}", peer.frame_check()));
}

async fn ready(peer: &Client) {
    peer.enable_frame_check(true);
    check(peer, |state| state == FrameCheck::Active(None)).await;
}

async fn responses(peer: &Client, revision: u64, count: usize) {
    check(peer, |state| {
        matches!(state, FrameCheck::Active(Some(FrameSample {
            responses, revision: Some(seq), slowest, ..
        })) if seq == revision && responses == count && slowest.is_some() == (count > 0))
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
async fn five_sidebar_checks_never_advance_the_journal() {
    let dir = tempdir().unwrap();
    let mut log = Log::create(&dir.path().join("relay.sqlite")).unwrap();
    let stream = log.add_stream().unwrap();
    let key = Key::generate();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = format!("ws://{}/v1/live", listener.local_addr().unwrap());
    let clients: Vec<_> = (0..5)
        .map(|index| {
            let (device, token) = log.enroll(stream).unwrap();
            let profile = Profile {
                endpoint: endpoint.clone(),
                token,
                binding: Binding { stream, device },
                key: key.encode(),
            };
            Client::start(&dir.path().join(format!("device-{index}.sqlite")), profile).unwrap()
        })
        .collect();
    let service = router(log);
    let server = tokio::spawn(async move {
        axum::serve(
            listener.tap_io(|tcp| tcp.set_nodelay(true).unwrap()),
            service,
        )
        .await
        .unwrap();
    });

    for peer in &clients {
        until(peer, |s| s.connection == Connection::Connected).await;
        assert_eq!(peer.frame_check(), FrameCheck::Off);
        ready(peer).await;
    }

    for (index, author) in clients.iter().enumerate() {
        let seq = index as u64 + 1;
        author.edit(page()).unwrap();
        for p in &clients {
            until(p, |s| s.applied == seq && s.pending == 0).await;
        }
        // Every model is current, but the views have not rendered yet.
        responses(author, seq, 0).await;
        let mut count = 0;
        for (i, viewer) in clients.iter().enumerate() {
            if index == i {
                continue;
            }
            assert!(viewer.frame_ticket(seq + 1).is_none());
            let ticket = viewer.frame_ticket(seq).unwrap();
            viewer.sidebar_frame(Id::new_v4(), seq);
            viewer.sidebar_frame(ticket, seq - 1);
            assert_eq!(viewer.frame_ticket(seq), Some(ticket));
            if count == 3 {
                // A slow frame should affect the upper bound.
                tokio::time::sleep(Duration::from_millis(48)).await;
            }
            viewer.sidebar_frame(ticket, seq);
            viewer.sidebar_frame(ticket, seq);
            assert_eq!(viewer.frame_ticket(seq), None);
            count += 1;
            responses(author, seq, count).await;
        }
        let FrameCheck::Active(Some(sample)) = author.frame_check() else {
            panic!()
        };
        assert_eq!(sample.expected, Some(4));
        assert!(author.frame_time_left().is_some_and(|left| !left.is_zero()));
        assert!(sample.slowest.unwrap() >= Duration::from_millis(48));
        let history = author.frame_history().unwrap();
        assert_eq!(history.total, 1);
        assert_eq!(history.edits[0].revision, Some(seq));
        assert_eq!(history.edits[0].expected, Some(4));
        assert_eq!(history.edits[0].replies.len(), 4);
        assert_eq!(
            history.edits[0].replies.last().unwrap().1,
            sample.slowest.unwrap()
        );
        for viewer in &clients {
            assert_eq!(viewer.snapshot().received, seq);
        }
    }

    let [author, stopped, hidden, stale, live] = clients.as_slice() else {
        panic!()
    };
    stopped.enable_frame_check(false);
    assert_eq!(stopped.frame_check(), FrameCheck::Off);
    assert!(stopped.frame_history().is_none());
    author.edit(page()).unwrap();
    for p in &clients {
        until(p, |s| s.applied == 6 && s.pending == 0).await;
    }
    assert!(stopped.frame_ticket(6).is_none());
    let ticket = hidden.frame_ticket(6).unwrap();
    hidden.lock().unwrap();
    hidden.sidebar_frame(ticket, 6);
    hidden.enable_frame_check(true);
    assert_eq!(hidden.frame_check(), FrameCheck::Unavailable);
    assert!(hidden.frame_history().is_none());
    let ticket = stale.frame_ticket(6).unwrap();
    stale.enable_frame_check(false);
    ready(stale).await;
    stale.sidebar_frame(ticket, 6);
    assert!(stale.frame_ticket(6).is_none());
    let ticket = live.frame_ticket(6).unwrap();
    tokio::time::sleep(Duration::from_millis(50)).await;
    live.sidebar_frame(ticket, 6);
    responses(author, 6, 1).await;
    let history = author.frame_history().unwrap();
    assert_eq!(history.total, 2);
    assert_eq!(history.edits[0].revision, Some(1));
    assert_eq!(history.edits[1].revision, Some(6));
    assert_eq!(history.edits[0].replies.len(), 4);
    assert_eq!(history.edits[1].replies.len(), 1);
    // Stop travels on another socket and may still be in flight, but the
    // hidden and stale checks must still count even though neither replied.
    assert!(matches!(history.edits[1].expected, Some(3 | 4)));
    assert!((1..=4).contains(&history.edits[1].replies[0].0));
    author.set_online(false);
    until(author, |s| s.connection == Connection::Offline).await;
    assert_eq!(author.frame_check(), FrameCheck::Unavailable);
    assert!(author.frame_history().is_none());
    assert!(author.frame_time_left().is_none());
    author.set_online(true);
    until(author, |s| s.connection == Connection::Connected).await;
    assert_eq!(author.frame_check(), FrameCheck::Off);
    assert_eq!(author.snapshot().received, 6);
    server.abort();
}
