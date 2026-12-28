use super::*;
use mellow_relay::{Log, router};
use mellow_wire::link::credential_digest;
use serde::de::DeserializeOwned;
use std::path::Path;
use tempfile::{TempDir, tempdir};
use tokio::net::TcpListener;
use zeroize::Zeroizing;

async fn new_relay() -> (TempDir, Zeroizing<String>) {
    let dir = tempdir().unwrap();
    let mut relay = Log::create(&dir.path().join("relay.sqlite")).unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = format!("ws://{}/v1/live", listener.local_addr().unwrap());
    let code = relay.first_device(&endpoint, false).unwrap();
    tokio::spawn(async move { axum::serve(listener, router(relay)).await.unwrap() });
    (dir, code.encode())
}

// Reload the last checkpoint after deliberately dropping a network result.
fn copy<T: Serialize + DeserializeOwned>(item: &T) -> T {
    let bytes = Zeroizing::new(serde_json::to_vec(item).unwrap());
    serde_json::from_slice(&bytes).unwrap()
}

async fn setup() -> (TempDir, Profile) {
    let (dir, code) = new_relay().await;
    assert!(preview(&code).unwrap().1);
    let mut state = Joining::new(&code).unwrap();
    assert!(state.finish().is_err() && state.digits().is_none());
    copy(&state).advance().await.unwrap();
    state.advance().await.unwrap();
    assert_eq!(state.stage(), JoinStage::Activate);
    let mut lost = copy(&state);
    lost.advance().await.unwrap();
    let original = lost.finish().unwrap();
    state.advance().await.unwrap();
    let installed = state.finish().unwrap();
    assert_eq!(installed.binding, original.binding);
    assert!(
        installed.token == original.token
            && installed.key == original.key
            && installed.key != installed.token
    );
    let mut replay = Joining::new(&code).unwrap();
    assert!(matches!(replay.advance().await, Err(Error::Closed)));
    (dir, installed)
}

fn absent(root: &Path, values: &[&str]) {
    for entry in std::fs::read_dir(root).unwrap() {
        let bytes = std::fs::read(entry.unwrap().path()).unwrap();
        for secret in values {
            assert!(
                !bytes
                    .windows(secret.len())
                    .any(|part| part == secret.as_bytes())
            );
        }
    }
}

async fn begin(trusted: &Profile) -> (Inviting, Joining) {
    let mut link = Inviting::new(trusted).unwrap();
    assert!(link.share().is_none());
    copy(&link).advance(trusted).await.unwrap();
    link.advance(trusted).await.unwrap();
    let raw = link.share().unwrap();
    assert!(!raw.contains(&trusted.key) && !raw.contains(&trusted.token));
    assert!(!preview(raw).unwrap().1);
    let mut request = Joining::new(raw).unwrap();
    copy(&request).advance().await.unwrap();
    request.advance().await.unwrap();
    let digits = request.digits().unwrap().to_owned();
    assert_eq!(digits.len(), 8);
    request.advance().await.unwrap();
    assert!(request.digits() == Some(digits.as_str()));
    assert!(request.finish().is_err());
    link.advance(trusted).await.unwrap();
    assert!(link.share().is_none());
    assert_eq!(link.stage(), InviteStage::Verify(Platform::current()));
    (link, request)
}

#[tokio::test]
async fn pair_after_restarts_with_no_ordinary_key_in_the_relay() {
    let (dir, primary) = setup().await;
    let (mut invite, mut request) = begin(&primary).await;
    let wrong = if request.digits() == Some("00000000") {
        "99999999"
    } else {
        "00000000"
    };
    assert_eq!(invite.approve(&primary, wrong).await, Err(Error::Mismatch));
    assert_eq!(invite.approve(&primary, "").await, Err(Error::Mismatch));
    request.advance().await.unwrap();
    assert_eq!(request.stage(), JoinStage::Waiting);
    let raw = serde_json::to_value(&invite).unwrap();
    let code = LinkCode::parse(raw["raw"].as_str().unwrap()).unwrap();
    let pass = request.digits().unwrap();
    let pretty = format!("{} {}", &pass[..4], &pass[4..]);
    copy(&invite).approve(&primary, &pretty).await.unwrap();
    invite.approve(&primary, pass).await.unwrap();
    assert_eq!(invite.stage(), InviteStage::Approved);
    let mut db = Log::open(&dir.path().join("relay.sqlite")).unwrap();
    assert!(db.first_device(&primary.endpoint, true).is_err());
    absent(
        dir.path(),
        &[
            &primary.key,
            &primary.token,
            code.permit(),
            code.transfer_key().unwrap(),
        ],
    );
    copy(&request).advance().await.unwrap();
    request.advance().await.unwrap();
    assert!(request.finish().is_err());
    assert_eq!(request.stage(), JoinStage::Activate);
    assert!(request.digits().is_none());
    copy(&request).advance().await.unwrap();
    request.advance().await.unwrap();
    let profile = request.finish().unwrap();
    assert_eq!(profile.binding.stream, primary.binding.stream);
    assert_ne!(profile.binding.device, primary.binding.device);
    assert!(primary.key == profile.key && primary.token != profile.token);
    assert_eq!(
        db.authenticate(&credential_digest(&profile.token)).unwrap(),
        Some(profile.binding.device)
    );
    invite.advance(&primary).await.unwrap();
    assert_eq!(invite.stage(), InviteStage::Complete);
    absent(
        dir.path(),
        &[
            &primary.key,
            &primary.token,
            &profile.token,
            code.permit(),
            code.transfer_key().unwrap(),
        ],
    );
}

#[tokio::test]
async fn cancellation_before_activation_revokes_the_pending_grant() {
    let (_dir, profile) = setup().await;
    let (mut invite, mut request) = begin(&profile).await;
    let mut busy = Inviting::new(&profile).unwrap();
    assert_eq!(busy.advance(&profile).await, Err(Error::Busy));
    invite
        .approve(&profile, request.digits().unwrap())
        .await
        .unwrap();
    invite.cancel(&profile).await.unwrap();
    assert_eq!(request.advance().await, Err(Error::Closed));
    assert!(request.finish().is_err());
    let (mut invite, mut request) = begin(&profile).await;
    request.cancel().await.unwrap();
    assert_eq!(invite.advance(&profile).await, Err(Error::Closed));
    assert!(request.finish().is_err());
    let (mut invite, mut request) = begin(&profile).await;
    invite
        .approve(&profile, request.digits().unwrap())
        .await
        .unwrap();
    request.advance().await.unwrap();
    copy(&request).advance().await.unwrap();
    // An activation reply was lost. Don't erase the working device.
    request.cancel().await.unwrap();
    assert!(request.finish().is_ok());
}

#[tokio::test]
async fn only_the_intended_peer_and_account_can_use_the_grant() {
    let (_dir, profile) = setup().await;
    let (_second, other) = setup().await;
    let (mut invite, mut request) = begin(&profile).await;
    assert_eq!(invite.advance(&other).await, Err(Error::Changed));
    assert_eq!(
        invite.approve(&other, request.digits().unwrap()).await,
        Err(Error::Changed)
    );
    let state = serde_json::to_value(&invite).unwrap();
    let code = LinkCode::parse(state["raw"].as_str().unwrap()).unwrap();
    let candidate: Candidate = serde_json::from_value(state["candidate"].clone()).unwrap();
    let mut changed = candidate.clone();
    changed.device = Id::new_v4();
    assert!(read_check(&code, &changed).is_err());
    let wrong = LinkCode::new(
        &other.endpoint,
        code.stream,
        code.permit(),
        code.transfer_key(),
    )
    .unwrap();
    assert!(read_check(&wrong, &candidate).is_err());
    invite
        .approve(&profile, request.digits().unwrap())
        .await
        .unwrap();
    let mut state = serde_json::to_value(&request).unwrap();
    state["proof"] = "unrelated".into();
    let mut stale: Joining = serde_json::from_value(state).unwrap();
    assert_eq!(stale.advance().await, Err(Error::Invalid));
    assert!(stale.finish().is_err());
    request.advance().await.unwrap();
    request.advance().await.unwrap();
    assert!(request.finish().is_ok());
}
