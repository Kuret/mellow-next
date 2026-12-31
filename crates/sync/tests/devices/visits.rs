use super::*;
use mellow_sync::{VisitQuery, VisitRecord};

fn records(client: &Client) -> Vec<VisitRecord> {
    client
        .visits(&VisitQuery::new(""), None, 250, false)
        .unwrap()
}

pub(super) async fn matching(client: &Client, expected: &[Id]) {
    timeout(Duration::from_secs(12), async {
        while !(client.visits_connected()
            && !client.visits_pending().unwrap()
            && records(client)
                .iter()
                .map(|r| r.id)
                .eq(expected.iter().copied()))
        {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap_or_else(|_| {
        panic!(
            "History online {} paused {} pending {:?}, {} entries (expected {}), sidebar {:?}",
            client.visits_connected(),
            client.visits_paused(),
            client.visits_pending(),
            records(client).len(),
            expected.len(),
            client.snapshot().connection
        )
    });
}

fn visit(client: &Client, n: u32) -> Id {
    client
        .record_visit(
            format!("https://example.test/{}", n % 4),
            format!("Page {n}"),
        )
        .unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn ordinary_visits_sync_separately_through_a_reopen_and_a_key_rotation() {
    let (dir, desktop) = setup().await;
    let phone = desktop.add(&dir).await;
    let older = desktop.add(&dir).await;
    let a = &desktop.client;
    let b = &phone.client;
    for peer in [&desktop, &phone] {
        peer.client.enable_visit_sync(&peer.profile).unwrap();
        matching(&peer.client, &[]).await;
    }
    let before = b.visit_revision();
    let first = visit(a, 0);
    matching(b, &[first]).await;
    assert_ne!(before, b.visit_revision());
    b.set_online(false);
    until(b, |s| s.connection == Connection::Offline).await;
    let mut ids = vec![first];
    for n in 1..88 {
        ids.push(visit(b, n));
    }
    a.retitle_visit(first, "Morning edition".into()).unwrap();
    matching(a, &[first]).await;
    assert!(records(&older.client).is_empty());
    assert_eq!(a.snapshot().received, 0);
    assert_eq!(b.snapshot().pending, 0);
    older.client.edit(page()).unwrap();
    until(a, |s| s.applied == 1).await;
    a.remove_device(older.id(), Revision::default())
        .await
        .unwrap();
    let path = dir.path().join(phone.id().to_string());
    drop(phone.client);
    let reopened = Client::start_borrowed(&path, &phone.profile, false).unwrap();
    reopened.enable_personal(&phone.profile, None).unwrap();
    reopened.enable_visit_sync(&phone.profile).unwrap();
    assert!(reopened.visits_pending().unwrap());
    reopened.set_online(true);
    ids.reverse();
    matching(&reopened, &ids).await;
    matching(a, &ids).await;
    assert_eq!(records(a), records(&reopened));
    assert_eq!(records(a).last().unwrap().title, "Morning edition");
    let late = desktop.add(&dir).await;
    late.client.enable_visit_sync(&late.profile).unwrap();
    matching(&late.client, &ids).await;
    assert_eq!(records(&late.client), records(a));
    assert_eq!(a.snapshot().applied, 1);
    assert_eq!(late.client.snapshot().applied, 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_clear_catches_older_offline_visits_without_discarding_newer_ones() {
    let (dir, desktop) = setup().await;
    let phone = desktop.add(&dir).await;
    let a = &desktop.client;
    let b = &phone.client;
    a.enable_visit_sync(&desktop.profile).unwrap();
    b.enable_visit_sync(&phone.profile).unwrap();
    let first = visit(a, 1);
    matching(b, &[first]).await;
    b.set_online(false);
    until(b, |s| s.connection == Connection::Offline).await;
    for n in 2..80 {
        visit(b, n);
    }
    let slow = b.begin_visit().unwrap();
    a.clear_visits(2..=3).unwrap();
    matching(a, &[]).await;
    let keep = visit(b, 80);
    let current = b.begin_visit().unwrap();
    b.set_online(true);
    matching(b, &[keep]).await;
    matching(a, &[keep]).await;
    let finish = |start| {
        b.finish_visit(start, "https://example.test/slow".into(), "Walking".into())
            .unwrap()
    };
    assert_eq!(finish(slow), None);
    let newer = finish(current).unwrap();
    matching(a, &[newer, keep]).await;
    let interrupted = b.begin_visit().unwrap();
    b.lock().unwrap();
    assert!(b.begin_visit().is_err());
    assert!(b.visits(&VisitQuery::new(""), None, 10, false).is_err());
    assert!(
        b.record_visit("https://example.test/".into(), "hidden".into())
            .is_err()
    );
    let last = visit(a, 81);
    matching(a, &[last, newer, keep]).await;
    b.unlock(Key::decode(&phone.profile.key).unwrap()).unwrap();
    assert_eq!(finish(interrupted), None);
    assert_eq!(finish(a.begin_visit().unwrap()), None);
    matching(b, &[last, newer, keep]).await;
    let stream = Stream {
        server: desktop.profile.binding.stream.server,
        scope: Id::new_v4(),
        epoch: Id::new_v4(),
    };
    let child = desktop.child(&dir, stream, &Key::generate().encode()).await;
    assert!(child.enable_visit_sync(&desktop.profile).is_err());
    assert!(child.begin_visit().is_err());
    assert!(
        child
            .record_visit("https://example.test/".into(), "hidden".into())
            .is_err()
    );
    assert!(child.visits(&VisitQuery::new(""), None, 10, false).is_err());
    assert!(child.clear_visits(2..=3).is_err());
    assert_eq!(records(a), records(b));
    assert_eq!(a.snapshot().received, 0);
}
