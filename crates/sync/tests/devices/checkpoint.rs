use super::*;
use mellow_wire::checkpoint::{CHUNK, INTERVAL, Point};
use rusqlite::{Connection as Db, OptionalExtension};

async fn stored(
    dir: &TempDir,
    stream: Stream,
    target: u64,
    revision: Revision,
) -> (Point, Vec<u8>) {
    let db = Db::open(dir.path().join("relay.sqlite")).unwrap();
    timeout(Duration::from_secs(12), async {
        loop {
            let item: Option<(Vec<u8>, Vec<u8>)> = db
                .query_row(
                    "SELECT point,sealed FROM join_checkpoint WHERE scope=?",
                    [stream.scope.to_string()],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()
                .unwrap();
            if let Some((raw, sealed)) = item {
                let point: Point = serde_json::from_slice(&raw).unwrap();
                if point.revision == revision && point.seq == target {
                    return (point, sealed);
                }
            }
            tokio::time::sleep(Duration::from_millis(35)).await;
        }
    })
    .await
    .expect("Missing client checkpoint")
}

async fn fill(client: &Client) {
    client
        .edit_batch(|_, add| {
            for _ in 0..INTERVAL {
                add(page());
            }
            Ok(())
        })
        .unwrap();
    until(client, |s| s.applied == INTERVAL && s.pending == 0).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn sealed_checkpoints_republish_after_removal_even_without_a_new_edit() {
    let (dir, owner) = setup().await;
    let lost = owner.add(&dir).await;
    lost.client.set_online(false);
    until(&lost.client, |s| s.connection == Connection::Offline).await;
    fill(&owner.client).await;
    let stream = owner.profile.binding.stream;
    let zero = Revision::default();
    let (point, body) = stored(&dir, stream, INTERVAL, zero).await;
    assert_eq!(point.author, owner.id());
    assert_eq!(point.op, owner.client.snapshot().last_edit.unwrap());
    assert!(body.len() > CHUNK);
    assert!(
        !body
            .windows(b"control.test".len())
            .any(|x| x == b"control.test")
    );
    let revision = owner.client.remove_device(lost.id(), zero).await.unwrap();
    let (new, wrapped) = stored(&dir, stream, INTERVAL, revision).await;
    assert_eq!(new.op, point.op);
    assert!(wrapped.len() > body.len());
    let relay = Log::open(&dir.path().join("relay.sqlite")).unwrap();
    assert_eq!(relay.follow(owner.id(), stream, 0).unwrap(), Ok(INTERVAL));
    assert_eq!(
        relay.follow(lost.id(), stream, 0).unwrap(),
        Err(Stop::Access)
    );
}
