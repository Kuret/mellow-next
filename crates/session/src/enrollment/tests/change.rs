use super::*;
use LinkCommand::*;
use mellow_relay::{
    installation::{DirectService, provision_direct, renew},
    serve_direct_until,
};
use mellow_wire::link::Transport;
use std::os::unix::fs::PermissionsExt;

#[test]
fn the_operator_code_needs_a_separate_confirmation_on_every_device() {
    let root = tempdir().unwrap();
    let service = Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    let dir = root.path().join("relay");
    fs::create_dir(&dir).unwrap();
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o700)).unwrap();
    let listener = service.block_on(TcpListener::bind("127.0.0.1:0")).unwrap();
    let host = listener.local_addr().unwrap().to_string();
    let address = provision_direct(&dir, &host).unwrap();
    let first = Transport::direct_label(&address).unwrap();
    let setup = Log::create(&dir.join("relay.sqlite"))
        .unwrap()
        .first_device(&address, false)
        .unwrap()
        .encode();
    let relay = DirectService::lock(&dir).unwrap();
    service.spawn(async move {
        loop {
            let current = relay.load().unwrap();
            serve_direct_until(
                &listener,
                current.log,
                current.identity,
                relay.wait_for_change(),
            )
            .await
            .unwrap();
        }
    });
    let home = root.path().join("desktop");
    let store = Arc::new(MemoryStore::default());
    let desktop = || Session::managed(&home, store.clone()).unwrap();
    let owner = start(&desktop(), &setup);
    wait_for("the first device", || owner.sidebar().connected);
    let sealed = fs::read(home.join(PAIRED)).unwrap();
    assert!(step(&owner, LinkStep::Linked).can_change_server);
    choose(&owner, Backup, "").unwrap();
    assert!(!step(&owner, LinkStep::BeforeBackup).can_change_server);
    choose(&owner, Next, "").unwrap();
    let recovery = Zeroizing::new(
        owner
            .device_link_text(step(&owner, LinkStep::BackupCode).id)
            .unwrap(),
    );
    choose(&owner, Next, "").unwrap();
    choose(&owner, Invite, "").unwrap();
    let offer = step(&owner, LinkStep::Share);
    let invitation = Zeroizing::new(owner.device_link_text(offer.id.clone()).unwrap());
    owner.set_online(false);
    owner
        .open_url("".into(), "https://birds.test/gannets".into())
        .unwrap();
    let new = service.block_on(renew(&dir, None)).unwrap();
    let code = new.log.server_change(&new.endpoint, None).unwrap().encode();
    let current = Transport::direct_label(&new.endpoint).unwrap();
    choose(&owner, ChangeServer, "").unwrap();
    let entry = step(&owner, LinkStep::ServerEntry);
    assert_eq!(entry.endpoint, first);
    assert!(owner.device_link_text(offer.id.clone()).is_err());
    for wrong in [
        setup.as_str(),
        invitation.as_str(),
        recovery.as_str(),
        "bad",
    ] {
        assert!(matches!(
            choose(&owner, Review, wrong),
            Err(LabError::ServerCode)
        ));
    }
    choose(&owner, Review, &code).unwrap();
    let proposed = step(&owner, LinkStep::ServerReview);
    assert_ne!(proposed.id, entry.id);
    assert!(proposed.endpoint.contains(&first) && proposed.endpoint.contains(&current));
    assert!(!proposed.endpoint.contains("/v1/"));
    assert!(
        owner
            .change_link(entry.id, ConfirmServer, "".into())
            .is_err()
    );
    assert!(choose(&owner, Next, "").is_err());
    assert!(matches!(
        choose(&owner, ConfirmServer, ""),
        Err(LabError::LinkOffline)
    ));
    choose(&owner, Cancel, "").unwrap();
    assert_eq!(step(&owner, LinkStep::Share).id, offer.id);
    assert_eq!(owner.device_profile().unwrap().endpoint, address);
    choose(&owner, ChangeServer, "").unwrap();
    choose(&owner, Review, &code).unwrap();
    drop(owner);
    let owner = desktop();
    // Closing a review does not install a server change or erase an invitation.
    assert_eq!(step(&owner, LinkStep::Share).endpoint, first);
    choose(&owner, ChangeServer, "").unwrap();
    choose(&owner, Review, &code).unwrap();
    choose(&owner, ConfirmServer, "").unwrap();
    assert_eq!(step(&owner, LinkStep::Linked).endpoint, current);
    assert!(owner.device_link_text(offer.id).is_err());
    assert_eq!(fs::read(home.join(PAIRED)).unwrap(), sealed);
    wait_for("reconnect", || owner.sidebar().connected);
    drop(owner);
    let again = desktop();
    assert_eq!(again.device_profile().unwrap().endpoint, new.endpoint);
    wait_for("reconnect after restart", || again.sidebar().connected);
    choose(&again, ChangeServer, "").unwrap();
    assert!(matches!(
        choose(&again, Review, &code),
        Err(LabError::ServerCode)
    ));
    choose(&again, Cancel, "").unwrap();
    choose(&again, Invite, "").unwrap();
    let active = step(&again, LinkStep::Share);
    assert_eq!(active.endpoint, current);
    let fresh = again.device_link_text(active.id).unwrap();
    assert_eq!(
        mellow_wire::link::LinkCode::parse(&fresh).unwrap().endpoint,
        new.endpoint
    );
    choose(&again, Cancel, "").unwrap();
    no_secrets(
        &home,
        &[&setup, &invitation, &recovery, &code, &new.endpoint],
    );

    let second = Arc::new(Store::default());
    let phone = || Session::managed(&root.path().join("phone"), second.clone()).unwrap();
    let empty = phone();
    assert!(!step(&empty, LinkStep::Enter).can_change_server);
    assert!(choose(&empty, ChangeServer, "").is_err());
    assert!(choose(&empty, Review, &code).is_err());
    choose(&empty, Review, &recovery).unwrap();
    let previous = step(&empty, LinkStep::Restore);
    assert_eq!(previous.endpoint, first);
    assert!(previous.can_change_server);
    choose(&empty, ChangeServer, "").unwrap();
    choose(&empty, Review, &code).unwrap();
    choose(&empty, ConfirmServer, "").unwrap();
    let updated = step(&empty, LinkStep::Restore);
    assert_eq!(updated.endpoint, current);
    assert_ne!(updated.id, previous.id);
    drop(empty);
    let empty = phone();
    assert_eq!(step(&empty, LinkStep::Restore).endpoint, current);
    second.fail.store(true, Ordering::SeqCst);
    assert!(matches!(choose(&empty, Next, ""), Err(LabError::Save)));
    drop(empty);
    let next = service.block_on(renew(&dir, None)).unwrap();
    let code = next
        .log
        .server_change(&next.endpoint, None)
        .unwrap()
        .encode();
    second.fail.store(false, Ordering::SeqCst);
    let empty = phone();
    assert!(!step(&empty, LinkStep::Install).can_change_server);
    assert!(choose(&empty, ChangeServer, "").is_err());
    let restored = choose(&empty, Next, "").unwrap().unwrap();
    assert_eq!(step(&restored, LinkStep::Linked).endpoint, current);
    choose(&restored, ChangeServer, "").unwrap();
    choose(&restored, Review, &code).unwrap();
    choose(&restored, ConfirmServer, "").unwrap();
    wait_for("recovery after a server move", || {
        !restored.sidebar().rows.is_empty()
    });
    assert_eq!(restored.sidebar().rows[0].url, "https://birds.test/gannets");
    drop(restored);
    assert_eq!(phone().device_profile().unwrap().endpoint, next.endpoint);
}

#[test]
fn a_proxy_relay_does_not_accept_direct_key_changes() {
    let home = tempdir().unwrap();
    let (_service, setup) = server(home.path());
    let local = Session::managed(
        &home.path().join("browser"),
        Arc::new(MemoryStore::default()),
    )
    .unwrap();
    let owner = start(&local, &setup);
    assert!(!step(&owner, LinkStep::Linked).can_change_server);
    assert!(matches!(
        choose(&owner, ChangeServer, ""),
        Err(LabError::LinkChanged)
    ));
}
