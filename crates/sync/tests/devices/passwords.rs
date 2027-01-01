use super::*;
use mellow_model::{PasswordAccess, PasswordEdit, PasswordSelector};

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn five_devices_keep_one_allowlist_after_concurrent_removal() {
    let (dir, owner) = setup().await;
    let mut peers = vec![owner];
    for _ in 1..5 {
        peers.push(peers[0].add(&dir).await);
    }
    let ids = [(); 5].map(|_| Id::new_v4());
    let first = &peers[0].client;
    let mut revisions = Vec::new();
    for (n, id) in ids.into_iter().enumerate() {
        revisions.push(
            first
                .edit(Command::Password(PasswordEdit::Account {
                    id,
                    prior: None,
                    selector: Some(PasswordSelector {
                        name: Some(format!("Test {n}")),
                    }),
                }))
                .unwrap(),
        );
    }
    for peer in &peers {
        until(&peer.client, |s| s.applied == 5 && s.pending == 0).await;
        peer.client.set_online(false);
        until(&peer.client, |s| s.connection == Connection::Offline).await;
    }
    for (n, peer) in peers.iter().enumerate() {
        let client = &peer.client;
        client
            .edit(Command::Password(PasswordEdit::Access {
                space: HOME,
                prior: HOME,
                access: PasswordAccess::Only([ids[n]].into()),
            }))
            .unwrap();
        client
            .edit(Command::Password(PasswordEdit::Exclusion {
                space: HOME,
                site: format!("excluded{n}.test"),
                prior: None,
                excluded: true,
            }))
            .unwrap();
        client
            .edit(Command::Password(PasswordEdit::Account {
                id: ids[0],
                prior: Some(revisions[0]),
                selector: None,
            }))
            .unwrap();
    }
    for peer in &peers {
        peer.client.set_online(true);
    }
    for peer in &peers {
        until(&peer.client, |s| s.applied == 20 && s.pending == 0).await;
        peer.client.checkpoint().unwrap();
        peer.client.lock().unwrap();
        assert!(peer.client.snapshot().model.is_none());
        peer.client
            .unlock(Key::decode(&peer.profile.key).unwrap())
            .unwrap();
    }
    let expected = first.snapshot().model.clone().unwrap();
    assert!(expected.password_accounts[&ids[0]].value.is_none());
    let settings = &expected.spaces[&HOME].passwords;
    assert!(
        matches!(&settings.access.value, Some(PasswordAccess::Only(allowed)) if allowed.len() == 1)
    );
    assert_eq!(settings.exclusions.len(), 5);
    for peer in peers {
        assert_eq!(peer.client.snapshot().model.as_ref(), Some(&expected));
    }
}
