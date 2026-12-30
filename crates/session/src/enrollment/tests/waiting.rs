use super::*;

#[test]
fn a_status_check_never_submits_approves_or_installs_a_link() {
    use LinkCommand::*;
    let root = tempdir().unwrap();
    let (_relay, setup) = server(root.path());
    let open =
        |name| Session::managed(&root.path().join(name), Arc::new(MemoryStore::default())).unwrap();
    let local = open("local");
    let owner = start(&local, &setup);
    let phone = open("phone");
    choose(&owner, Invite, "").unwrap();
    let share = step(&owner, LinkStep::Share);
    let owner_ready = || owner.link_ready(share.id.clone(), LinkStep::Share);
    let code = Zeroizing::new(owner.device_link_text(share.id.clone()).unwrap());
    assert!(!owner_ready().unwrap());
    assert!(matches!(
        owner.link_ready(share.id.clone(), LinkStep::Sent),
        Err(LabError::LinkChanged)
    ));
    owner.set_online(false);
    assert!(matches!(owner_ready(), Err(LabError::LinkOffline)));
    owner.set_online(true);

    choose(&phone, Review, &code).unwrap();
    let review = step(&phone, LinkStep::Review);
    let phone_ready = || phone.link_ready(review.id.clone(), LinkStep::Verify);
    assert!(matches!(phone_ready(), Err(LabError::LinkChanged)));
    assert!(matches!(
        phone.link_ready(review.id.clone(), LinkStep::Review),
        Err(LabError::LinkChanged)
    ));
    assert!(!owner_ready().unwrap());
    choose(&phone, Next, "").unwrap();
    let pass = Zeroizing::new(
        phone
            .device_link_text(step(&phone, LinkStep::Verify).id)
            .unwrap(),
    );
    for _ in 0..2 {
        assert!(owner_ready().unwrap());
        step(&owner, LinkStep::Share);
        assert!(!phone_ready().unwrap());
    }

    choose(&owner, Next, "").unwrap();
    let approve = step(&owner, LinkStep::Approve);
    assert!(matches!(owner_ready(), Err(LabError::LinkChanged)));
    assert!(matches!(
        owner.link_ready(approve.id, LinkStep::Approve),
        Err(LabError::LinkChanged)
    ));
    assert!(!phone_ready().unwrap());
    choose(&owner, Approve, &pass).unwrap();
    let sent = step(&owner, LinkStep::Sent);
    let linked = || owner.link_ready(sent.id.clone(), LinkStep::Sent);
    for _ in 0..2 {
        assert!(phone_ready().unwrap());
        step(&phone, LinkStep::Verify);
        assert!(!phone.sidebar().paired);
        assert!(!linked().unwrap());
    }
    let paired = choose(&phone, Next, "").unwrap().unwrap();
    assert!(paired.sidebar().paired);
    assert!(linked().unwrap());
    step(&owner, LinkStep::Sent);
    choose(&owner, Next, "").unwrap();
    step(&owner, LinkStep::Linked);
    assert!(matches!(linked(), Err(LabError::LinkChanged)));

    choose(&owner, Invite, "").unwrap();
    assert!(matches!(owner_ready(), Err(LabError::LinkChanged)));
    let next = step(&owner, LinkStep::Share);
    choose(&owner, Cancel, "").unwrap();
    assert!(matches!(
        owner.link_ready(next.id, LinkStep::Share),
        Err(LabError::LinkChanged)
    ));
}
