//! Direct TLS with four active clients and a fifth joining after a clear.
//! Keep the files on disk via TMPDIR when comparing sidebar latency.
use super::{join::direct, visits::matching, *};
use mellow_sync::VisitQuery;
use std::time::Instant;

const VISITS: usize = 100_000;
const ADDRESSES: usize = VISITS / 5;

fn url(i: usize) -> String {
    format!("https://morning.example.test/v/{}", i % ADDRESSES)
}

fn title(i: usize) -> String {
    format!("Island ledger {i}")
}

fn check_pages(client: &Client, expected: &[Id]) {
    let all = VisitQuery::new("");
    let mut before = None;
    let mut remaining = expected.len();
    loop {
        let page = client.visits(&all, before, 250, false).unwrap();
        if page.is_empty() {
            break;
        }
        for item in page {
            remaining = remaining.checked_sub(1).unwrap();
            assert_eq!(item.id, expected[remaining]);
            assert_eq!(item.title, title(remaining));
            assert_eq!(item.url, url(remaining));
            before = Some((item.micros, item.id));
        }
    }
    assert_eq!(remaining, 0);
    let query = VisitQuery::new("morning.example.test/v/0   ISLAND");
    assert_eq!(client.visits(&query, None, 12, false).unwrap().len(), 5);
    assert_eq!(client.visits(&query, None, 12, true).unwrap().len(), 1);
}

// The first client owns the offline visits. Rotate the sender of each
// rename and require that edit on all four clients before sending another.
async fn catch_up(peers: [&Peer; 4], last: Id, tab: Id, mut prior: Id) -> u64 {
    let start = Instant::now();
    let source = &peers[0].client;
    source.set_online(true);
    until(source, |s| s.connection == Connection::Connected).await;
    let query = VisitQuery::new("");
    let received = |p: &Peer| {
        let rows = p.client.visits(&query, None, 1, false).unwrap();
        rows.first().map(|r| r.id) == Some(last)
    };
    let mut samples = Vec::new();
    let mut sequence = 1;
    loop {
        assert!(start.elapsed() < Duration::from_secs(300));
        let client = &peers[samples.len() % peers.len()].client;
        let label = format!("Harbor {sequence}");
        let begin = Instant::now();
        prior = client
            .edit(Command::Rename {
                id: tab,
                prior,
                title: label.clone(),
            })
            .unwrap();
        sequence += 1;
        for peer in peers {
            until(&peer.client, |s| s.applied == sequence && s.pending == 0).await;
            let state = peer.client.snapshot();
            assert_eq!(state.conflicts, 0);
            assert_eq!(
                state.model.as_ref().unwrap().label(tab),
                Some(label.as_str())
            );
            assert!(!peer.client.visits_paused());
        }
        samples.push(begin.elapsed());
        if !source.visits_pending().unwrap() && peers.into_iter().all(received) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    samples.sort_unstable();
    println!(
        "{VISITS} visits in {:?}, {} renames, p50 {:?}, p95 {:?}, longest {:?}",
        start.elapsed(),
        samples.len(),
        samples[samples.len() / 2],
        samples[samples.len() * 95 / 100],
        samples.last().unwrap()
    );
    sequence
}

#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
#[ignore = "Run the 100,000-visit catch-up check in release mode"]
async fn sidebar_edits_during_history_replay() {
    let (dir, desktop, _) = direct().await;
    let phone = desktop.add(&dir).await;
    let laptop = desktop.add(&dir).await;
    let tablet = desktop.add(&dir).await;
    let peers = [&desktop, &phone, &laptop, &tablet];
    for peer in peers {
        peer.client.enable_visit_sync(&peer.profile).unwrap();
        matching(&peer.client, &[]).await;
    }
    let tab = Id::new_v4();
    let prior = phone
        .client
        .edit(Command::Open {
            id: tab,
            title: "Harbor".to_owned(),
            url: "https://control.test/".to_owned(),
            at: Placement::end(HOME),
        })
        .unwrap();
    for peer in peers {
        until(&peer.client, |s| s.applied == 1 && s.pending == 0).await;
    }
    let source = &desktop.client;
    source.set_online(false);
    until(source, |s| s.connection == Connection::Offline).await;
    let ids: Vec<_> = (0..VISITS)
        .map(|i| source.record_visit(url(i), title(i)).unwrap())
        .collect();
    assert!(source.visits_pending().unwrap());
    assert_eq!(source.snapshot().pending, 0);
    for peer in &peers[1..] {
        matching(&peer.client, &[]).await;
    }
    let sequence = catch_up(peers, *ids.last().unwrap(), tab, prior).await;
    for peer in peers {
        check_pages(&peer.client, &ids);
    }

    // A disconnected device has one unsent visit older than the clear.
    tablet.client.set_online(false);
    until(&tablet.client, |s| s.connection == Connection::Offline).await;
    tablet.client.record_visit(url(0), title(0)).unwrap();
    assert!(tablet.client.visits_pending().unwrap());
    phone.client.clear_visits(2..=3).unwrap();
    let keep = phone
        .client
        .record_visit(url(1), "After clear".into())
        .unwrap();
    for peer in &peers[..3] {
        matching(&peer.client, &[keep]).await;
    }
    tablet.client.set_online(true);
    matching(&tablet.client, &[keep]).await;

    // A new client receives the old encrypted visits before the clear.
    // Sample its actual search results while it replays the stream.
    let late = desktop.add(&dir).await;
    late.client.enable_visit_sync(&late.profile).unwrap();
    let query = VisitQuery::new("");
    timeout(Duration::from_secs(180), async {
        loop {
            let page = late.client.visits(&query, None, 50, false).unwrap();
            assert!(page.is_empty() || (page.len() == 1 && page[0].id == keep));
            if late.client.visits_connected() && !page.is_empty() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap();
    for peer in peers.into_iter().chain([&late]) {
        matching(&peer.client, &[keep]).await;
        let state = peer.client.snapshot();
        assert_eq!(state.applied, sequence);
        assert_eq!(state.model, source.snapshot().model);
        assert_eq!(state.pending, 0);
    }
}
