#[cfg(target_os = "linux")]
#[path = "registration/daily.rs"]
mod daily;

use anyhow::Result;
use mellow_relay::Log;
use mellow_wire::{Id, Stop, link::*};
use rusqlite::Connection;
use tempfile::{TempDir, tempdir};

const ENDPOINT: &str = "wss://relay.example/v1/live";
const OWNER: Credential = [1; 32];
const PEER: Credential = [2; 32];
const OTHER: Credential = [3; 32];

fn run(log: &mut Log, auth: Credential, ticket: Ticket, action: Action) -> Reply {
    log.register(
        auth,
        Request {
            ticket,
            version: VERSION,
            action,
        },
    )
    .unwrap()
}

fn applicant(credential: Credential) -> Candidate {
    Candidate {
        device: Id::new_v4(),
        credential,
        proof: "q".repeat(90),
    }
}

fn accept(person: &Candidate) -> Action {
    Action::Approve {
        revision: Default::default(),
        candidate: person.clone(),
        grant: "g".repeat(200),
    }
}

fn owner() -> Result<(TempDir, Log, Id, Ticket)> {
    let dir = tempdir()?;
    let path = dir.path().join("relay.sqlite");
    let mut log = Log::create(&path)?;
    let ticket = log.first_device(ENDPOINT, false)?.ticket();
    assert!(log.recognizes_link(&ticket.permit)?);
    let initial = Candidate {
        proof: String::new(),
        ..applicant(OWNER)
    };
    let me = initial.device;
    assert!(run(&mut log, OTHER, ticket, Action::Apply(initial.clone())) == Reply::Denied);
    assert!(
        run(
            &mut log,
            ticket.permit,
            ticket,
            Action::Apply(applicant(OTHER))
        ) == Reply::Denied
    );
    for _ in 0..2 {
        assert!(
            run(
                &mut log,
                ticket.permit,
                ticket,
                Action::Apply(initial.clone())
            ) == Reply::Approved
        );
        assert!(log.authenticate(&OWNER)?.is_none());
    }
    assert!(run(&mut log, OWNER, ticket, Action::Activate(me)) == Reply::Active(me));
    assert!(!log.recognizes_link(&ticket.permit)?);
    assert!(log.first_device(ENDPOINT, true).is_err());
    assert_eq!(log.authenticate(&OWNER)?, Some(me));
    assert!(run(&mut log, OWNER, ticket, Action::Activate(me)) == Reply::Active(me));
    assert!(run(&mut log, ticket.permit, ticket, Action::Apply(initial)) == Reply::Denied);
    Ok((
        dir,
        log,
        me,
        Ticket {
            permit: [4; 32],
            ..ticket
        },
    ))
}

#[test]
fn approval_precedes_access_and_admission_survives_lost_replies() -> Result<()> {
    let (dir, mut log, me, t) = owner()?;
    let peer = applicant(PEER);
    let id = peer.device;
    let request = || Action::Apply(peer.clone());
    for _ in 0..2 {
        assert!(run(&mut log, OWNER, t, Action::Invite) == Reply::Pending);
    }
    let next = Ticket {
        permit: [5; 32],
        ..t
    };
    assert!(run(&mut log, OWNER, next, Action::Invite) == Reply::Busy);
    assert!(run(&mut log, t.permit, t, Action::Inspect) == Reply::Denied);
    assert!(run(&mut log, OWNER, t, request()) == Reply::Denied);
    assert!(run(&mut log, t.permit, t, Action::Apply(applicant(OWNER))) == Reply::Denied);
    assert!(run(&mut log, t.permit, t, Action::Apply(applicant(t.permit))) == Reply::Denied);
    assert!(
        run(
            &mut log,
            t.permit,
            t,
            Action::Apply(Candidate {
                proof: String::new(),
                ..peer.clone()
            })
        ) == Reply::Denied
    );
    assert!(
        run(
            &mut log,
            t.permit,
            t,
            Action::Apply(Candidate {
                device: me,
                ..peer.clone()
            })
        ) == Reply::Denied
    );
    for _ in 0..2 {
        assert!(run(&mut log, t.permit, t, request()) == Reply::Pending);
        assert!(run(&mut log, PEER, t, Action::Collect(id)) == Reply::Pending);
        assert!(run(&mut log, PEER, t, Action::Activate(id)) == Reply::Pending);
        assert!(run(&mut log, OWNER, t, Action::Inspect) == Reply::Review(peer.clone()));
    }
    let other = applicant(OTHER);
    assert!(run(&mut log, t.permit, t, Action::Apply(other.clone())) == Reply::Denied);
    assert!(run(&mut log, OWNER, t, accept(&other)) == Reply::Denied);
    assert!(run(&mut log, PEER, t, accept(&peer)) == Reply::Denied);
    let stale = Action::Approve {
        candidate: peer.clone(),
        revision: mellow_wire::devices::Revision {
            number: 1,
            id: Id::new_v4(),
        },
        grant: "Y".repeat(9000),
    };
    assert!(run(&mut log, OWNER, t, stale) == Reply::Denied);
    assert!(run(&mut log, OWNER, t, accept(&peer)) == Reply::Approved);
    assert!(
        run(
            &mut log,
            OWNER,
            t,
            Action::Approve {
                revision: Default::default(),
                candidate: peer.clone(),
                grant: "e".repeat(98)
            }
        ) == Reply::Approved
    );
    for auth in [OWNER, OTHER, t.permit] {
        assert!(run(&mut log, auth, t, Action::Collect(id)) == Reply::Denied);
        assert!(run(&mut log, auth, t, Action::Activate(id)) == Reply::Denied);
    }
    assert!(run(&mut log, PEER, t, Action::Collect(other.device)) == Reply::Denied);
    let path = dir.path().join("relay.sqlite");
    drop(log);
    let mut log = Log::open(&path)?;
    assert!(log.recognizes_link(&PEER)?);
    assert!(run(&mut log, PEER, t, Action::Collect(id)) == Reply::Grant("g".repeat(200)));
    assert_eq!(log.follow(id, t.stream, 0)?, Err(Stop::Access));
    assert!(log.authenticate(&PEER)?.is_none());
    assert!(run(&mut log, PEER, t, Action::Activate(id)) == Reply::Active(id));
    let mut log = Log::open(&path)?;
    assert!(run(&mut log, PEER, t, Action::Activate(id)) == Reply::Active(id));
    assert!(run(&mut log, OWNER, t, Action::Inspect) == Reply::Active(id));
    assert!(run(&mut log, t.permit, t, request()) == Reply::Denied);
    assert_eq!(log.follow(id, t.stream, 0)?, Ok(0));
    assert_eq!(log.authenticate(&PEER)?, Some(id));
    assert!(run(&mut log, PEER, next, Action::Invite) == Reply::Pending);
    assert!(run(&mut log, OWNER, next, Action::Inspect) == Reply::Denied);
    log.revoke(id)?;
    assert!(!log.recognizes_link(&PEER)? && !log.recognizes_link(&next.permit)?);
    assert!(run(&mut log, PEER, t, Action::Activate(id)) == Reply::Denied);
    assert!(run(&mut log, PEER, next, Action::Invite) == Reply::Denied);
    assert_eq!(log.follow(id, t.stream, 0)?, Err(Stop::Access));
    Ok(())
}

#[test]
fn cancelled_and_expired_links_stay_closed_after_retries() -> Result<()> {
    let (dir, mut log, me, t) = owner()?;
    let raw = Connection::open(dir.path().join("relay.sqlite"))?;
    for end in 0..5 {
        let t = Ticket {
            permit: [10 + end; 32],
            ..t
        };
        let peer = applicant(PEER);
        assert!(run(&mut log, OWNER, t, Action::Invite) == Reply::Pending);
        assert!(run(&mut log, t.permit, t, Action::Apply(peer.clone())) == Reply::Pending);

        assert!(run(&mut log, OWNER, t, accept(&peer)) == Reply::Approved);
        match end {
            0 => assert!(run(&mut log, OWNER, t, Action::Cancel) == Reply::Cancelled),
            1 => assert!(run(&mut log, PEER, t, Action::Withdraw(peer.device)) == Reply::Cancelled),
            2 => {
                raw.execute(
                    "UPDATE invitations SET created=unixepoch()-601,expires=unixepoch()",
                    [],
                )?;
            }
            3 => {
                raw.execute("UPDATE invitations SET created=unixepoch()+20", [])?;
            }
            _ => log.revoke(me)?,
        }
        assert!(!log.recognizes_link(&t.permit)?);
        assert!(run(&mut log, PEER, t, Action::Collect(peer.device)) == Reply::Denied);
        assert!(run(&mut log, PEER, t, Action::Activate(peer.device)) == Reply::Denied);
        assert!(run(&mut log, OWNER, t, Action::Invite) == Reply::Denied);
        assert!(!log.recognizes_link(&PEER)?);
    }
    assert!(log.first_device(ENDPOINT, true).is_err());
    Ok(())
}

#[test]
fn legacy_devices_and_other_streams_cannot_gain_approval_rights() -> Result<()> {
    let (_dir, mut log, _, t) = owner()?;
    let lab = log.add_stream()?;
    let (_, secret) = log.enroll(lab)?;
    let lab_auth = credential_digest(&secret);
    assert!(!log.recognizes_link(&lab_auth)?);
    assert!(run(&mut log, lab_auth, t, Action::Invite) == Reply::Denied);
    for stream in [
        lab,
        mellow_wire::Stream {
            server: Id::new_v4(),
            ..t.stream
        },
        mellow_wire::Stream {
            epoch: Id::new_v4(),
            ..t.stream
        },
    ] {
        let wrong = Ticket { stream, ..t };
        assert!(run(&mut log, OWNER, wrong, Action::Invite) == Reply::Denied);
        assert!(run(&mut log, lab_auth, wrong, Action::Invite) == Reply::Denied);
    }
    assert!(
        log.register(
            OWNER,
            Request {
                ticket: t,
                version: 0,
                action: Action::Invite
            }
        )? == Reply::Denied
    );
    assert!(!log.recognizes_link(&t.permit)?);
    Ok(())
}
#[test]
fn exactly_one_claimant_wins_across_two_relay_connections() -> Result<()> {
    let (dir, mut log, _, t) = owner()?;
    assert!(run(&mut log, OWNER, t, Action::Invite) == Reply::Pending);
    let path = dir.path().join("relay.sqlite");
    let barrier = std::sync::Arc::new(std::sync::Barrier::new(2));
    let jobs = [PEER, OTHER].map(|key| {
        let barrier = barrier.clone();
        let mut relay = Log::open(&path).unwrap();
        std::thread::spawn(move || {
            let item = applicant(key);
            barrier.wait();
            let reply = run(&mut relay, t.permit, t, Action::Apply(item.clone()));
            (item, reply)
        })
    });
    let results = jobs.map(|job| job.join().unwrap());
    assert_eq!(
        results.iter().filter(|(_, r)| *r == Reply::Denied).count(),
        1
    );
    let (winner, _) = results.iter().find(|(_, r)| *r == Reply::Pending).unwrap();
    assert!(run(&mut log, OWNER, t, Action::Inspect) == Reply::Review(winner.clone()));
    assert!(run(&mut log, OWNER, t, accept(winner)) == Reply::Approved);
    let raw = Connection::open(&path)?;
    // No half-activated credentials, even when the last write fails.
    raw.execute_batch("CREATE TRIGGER stop_admission BEFORE INSERT ON admissions BEGIN SELECT RAISE(ABORT,'stopped'); END;")?;
    let activate = || Action::Activate(winner.device);
    assert!(
        log.register(
            winner.credential,
            Request {
                ticket: t,
                version: VERSION,
                action: activate()
            }
        )
        .is_err()
    );
    assert!(log.authenticate(&winner.credential)?.is_none());
    raw.execute_batch("DROP TRIGGER stop_admission;")?;
    assert!(run(&mut log, winner.credential, t, activate()) == Reply::Active(winner.device));
    log.revoke(winner.device)?;
    assert!(run(&mut log, OWNER, t, Action::Inspect) == Reply::Denied);
    Ok(())
}
#[test]
fn operator_can_distinguish_revoked_devices_from_incomplete_requests() -> Result<()> {
    let (dir, mut log, owner, t) = owner()?;
    let peer = applicant(PEER);
    assert!(run(&mut log, OWNER, t, Action::Invite) == Reply::Pending);
    assert!(run(&mut log, t.permit, t, Action::Apply(peer.clone())) == Reply::Pending);
    assert_eq!(log.devices()?.len(), 1);

    assert!(run(&mut log, OWNER, t, accept(&peer)) == Reply::Approved);
    assert_eq!(log.devices()?.len(), 1);
    assert!(run(&mut log, PEER, t, Action::Activate(peer.device)) == Reply::Active(peer.device));
    log.revoke(peer.device)?;
    let records = log.devices()?;
    assert_eq!(records.len(), 2);
    assert_eq!(records[1].issuer, Some(owner));
    assert!(records[1].revoked);
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_mellow-relay"))
        .arg("devices")
        .arg(dir.path().join("relay.sqlite"))
        .output()?;
    assert!(output.status.success());
    let table = String::from_utf8(output.stdout)?;
    let words: Vec<_> = table.split_whitespace().collect();
    let a = owner.to_string();
    let b = peer.device.to_string();
    assert_eq!(
        words,
        [
            "DEVICE", "ACCESS", "APPROVED", "BY", &a, "Active", "Setup", &b, "Revoked", &a
        ]
    );
    Ok(())
}
fn admit(log: &mut Log, ticket: Ticket, credential: Credential) -> Candidate {
    let candidate = applicant(credential);
    assert!(run(log, OWNER, ticket, Action::Invite) == Reply::Pending);
    assert!(run(log, ticket.permit, ticket, Action::Apply(candidate.clone())) == Reply::Pending);
    assert!(run(log, OWNER, ticket, accept(&candidate)) == Reply::Approved);
    assert!(
        run(log, credential, ticket, Action::Activate(candidate.device))
            == Reply::Active(candidate.device)
    );
    candidate
}

#[test]
fn key_handoff_is_atomic_with_access_and_all_scopes() -> Result<()> {
    use mellow_wire::{Envelope, Header, Stream, devices as d};
    let (dir, mut log, me, t) = owner()?;
    let account = t.stream;
    let peer = admit(&mut log, t, PEER);
    let initial = d::Revision::default();
    let next = d::Revision {
        number: 1,
        id: Id::new_v4(),
    };
    let request = |action| d::Request {
        version: d::VERSION,
        account,
        action,
    };
    let change = |target, remaining| {
        d::Action::Remove(d::Removal {
            target,
            remaining,
            expected: initial,
            package: d::Package {
                revision: next,
                sealed: "A".repeat(256),
            },
        })
    };
    let register = |db: &mut Log, who, revision, value: &str| {
        db.register_card(who, account, revision, &value.repeat(100))
    };
    assert!(
        log.manage(OTHER, request(d::Action::List))
            .is_ok_and(|r| matches!(r, d::Reply::Denied))
    );
    assert!(matches!(
        log.manage(OWNER, request(change(peer.device, vec![me])))?,
        d::Reply::Changed
    ));
    for _ in 0..2 {
        assert!(register(&mut log, me, initial, "A")?.is_ok());
    }
    assert_eq!(register(&mut log, me, initial, "B")?, Err(Stop::Access));
    assert_eq!(
        register(&mut log, peer.device, initial, "A")?,
        Err(Stop::Invalid)
    );
    assert!(register(&mut log, peer.device, initial, "B")?.is_ok());
    assert!(matches!(
        log.manage(OWNER, request(change(me, vec![])))?,
        d::Reply::Denied
    ));

    // Another device arrives while the removal UI is open.
    let other_ticket = Ticket {
        permit: [7; 32],
        ..t
    };
    let other = admit(&mut log, other_ticket, OTHER);
    assert!(matches!(
        log.manage(OWNER, request(change(peer.device, vec![me])))?,
        d::Reply::Changed
    ));
    assert!(register(&mut log, other.device, initial, "C")?.is_ok());
    let future = Ticket {
        permit: [8; 32],
        ..t
    };
    assert!(run(&mut log, OWNER, future, Action::Invite) == Reply::Pending);
    let outstanding = applicant([9; 32]);
    assert!(
        run(
            &mut log,
            future.permit,
            future,
            Action::Apply(outstanding.clone())
        ) == Reply::Pending
    );
    assert!(run(&mut log, OWNER, future, accept(&outstanding)) == Reply::Approved);
    let child = Stream {
        scope: Id::new_v4(),
        epoch: Id::new_v4(),
        ..account
    };
    assert_eq!(log.follow_space(me, account, child, 0, true)?, Ok(0));
    let envelope = |stream| Envelope {
        header: Header {
            version: mellow_wire::VERSION,
            stream,
            author: me,
            counter: 1,
            op: Id::new_v4(),
        },
        sealed: "K".repeat(100),
    };
    assert!(
        matches!(log.manage(OWNER,request(change(peer.device,vec![me,other.device])))?,d::Reply::Removed(r) if r==next)
    );
    drop(log);
    let mut log = Log::open(&dir.path().join("relay.sqlite"))?;
    assert!(log.authenticate(&PEER)?.is_none());
    assert!(
        run(
            &mut log,
            [9; 32],
            future,
            Action::Activate(outstanding.device)
        ) == Reply::Denied
    );
    assert!(matches!(
        log.manage(PEER, request(d::Action::Fetch))?,
        d::Reply::Denied
    ));
    assert!(
        matches!(log.manage(OTHER,request(d::Action::Fetch))?,d::Reply::Current(Some(body)) if body.revision==next)
    );
    assert_eq!(register(&mut log, me, initial, "A")?, Err(Stop::Rekey));
    assert_eq!(
        register(
            &mut log,
            me,
            d::Revision {
                number: 1,
                id: Id::new_v4()
            },
            "A"
        )?,
        Err(Stop::Rollback)
    );
    assert_eq!(register(&mut log, me, next, "A")?, Ok(()));
    for stream in [account, child] {
        let mut op = envelope(stream);
        assert!(matches!(
            log.append(me, stream, op.clone())?,
            Err(Stop::Rekey)
        ));
        assert_eq!(log.follow(me, stream, 0)?, Ok(0));
        op.sealed = next.prefix(&op.sealed);
        assert!(matches!(
            log.append(me, stream, op.clone())?,
            Ok(mellow_relay::Commit::Fresh(_))
        ));
        assert!(matches!(
            log.append(me, stream, op)?,
            Ok(mellow_relay::Commit::Duplicate(1))
        ));
        assert_eq!(log.follow(peer.device, stream, 0)?, Err(Stop::Access));
    }
    assert!(matches!(
        log.manage(OWNER, request(change(other.device, vec![me])))?,
        d::Reply::Changed
    ));
    assert_eq!(log.authenticate(&OTHER)?, Some(other.device));
    let d::Reply::Devices(view) = log.manage(OWNER, request(d::Action::List))? else {
        panic!()
    };
    assert_eq!(view.members.len(), 2);
    assert_eq!(view.revision, next);
    Ok(())
}

#[test]
fn capacity_is_reserved_before_a_private_invitation_is_shared() -> Result<()> {
    let (_dir, mut log, _, t) = owner()?;
    for n in 1..mellow_wire::devices::LIMIT as u8 - 1 {
        admit(
            &mut log,
            Ticket {
                permit: [n + 50; 32],
                ..t
            },
            [n + 100; 32],
        );
    }
    assert!(run(&mut log, OWNER, t, Action::Invite) == Reply::Pending);
    assert!(
        run(
            &mut log,
            [101; 32],
            Ticket {
                permit: [34; 32],
                ..t
            },
            Action::Invite
        ) == Reply::Busy
    );
    assert!(run(&mut log, OWNER, t, Action::Cancel) == Reply::Cancelled);
    assert!(
        run(
            &mut log,
            [101; 32],
            Ticket {
                permit: [34; 32],
                ..t
            },
            Action::Invite
        ) == Reply::Pending
    );
    Ok(())
}
#[test]
fn recovery_permits_can_neither_follow_nor_activate_without_the_private_record() -> Result<()> {
    use mellow_wire::{devices as d, recovery as r};
    let (dir, mut log, issuer, ticket) = owner()?;
    let slot = Id::new_v4();
    let reserve = |proof, slot| d::Request {
        version: d::VERSION,
        account: ticket.stream,
        action: d::Action::Reserve(r::Create {
            revision: Default::default(),
            slot,
            permit: ticket.permit,
            proof,
            card: "a".repeat(80),
            body: "b".repeat(4096),
        }),
    };
    let proof = [5; 32];
    assert!(matches!(
        log.manage(OWNER, reserve(OWNER, slot))?,
        d::Reply::Denied
    ));
    assert!(matches!(
        log.manage(OWNER, reserve(proof, issuer))?,
        d::Reply::Denied
    ));
    assert!(matches!(
        log.manage(OWNER, reserve(proof, slot))?,
        d::Reply::Reserved
    ));
    assert!(matches!(
        log.manage(OWNER, reserve(proof, slot))?,
        d::Reply::Reserved
    ));
    assert!(matches!(
        log.manage(OWNER, reserve(proof, Id::new_v4()))?,
        d::Reply::Busy
    ));
    assert!(log.devices()?[1].recovery);
    assert_eq!(log.follow(slot, ticket.stream, 0)?, Err(Stop::Access));
    for auth in [ticket.permit, proof] {
        assert!(log.recognizes_recovery(&auth)?);
        assert!(log.authenticate(&auth)?.is_none() && !log.recognizes_link(&auth)?);
        assert!(matches!(
            log.manage(auth, reserve(proof, slot))?,
            d::Reply::Denied
        ));
        assert!(
            run(
                &mut log,
                OWNER,
                Ticket {
                    permit: auth,
                    ..ticket
                },
                Action::Invite
            ) == Reply::Denied
        );
    }
    let read = || r::Request {
        version: r::VERSION,
        ticket,
        action: r::Action::Read,
    };
    assert!(matches!(log.recover(proof, read())?, r::Reply::Denied));
    assert!(
        matches!(log.recover(ticket.permit,read())?,r::Reply::Sealed(s) if s=="b".repeat(4096))
    );
    let candidate = Id::new_v4();
    let claim = |device, credential| r::Request {
        version: r::VERSION,
        ticket,
        action: r::Action::Claim {
            device,
            credential,
            known: Default::default(),
        },
    };
    assert!(matches!(
        log.recover(ticket.permit, claim(candidate, PEER))?,
        r::Reply::Denied
    ));
    for wrong in [proof, OWNER, ticket.permit] {
        assert!(matches!(
            log.recover(proof, claim(candidate, wrong))?,
            r::Reply::Denied
        ));
    }
    let raw = Connection::open(dir.path().join("relay.sqlite"))?;
    raw.execute_batch(
        "CREATE TRIGGER stop_claim BEFORE UPDATE OF activated ON recovery
        BEGIN SELECT RAISE(ABORT,'pause'); END;",
    )?;
    assert!(log.recover(proof, claim(candidate, PEER)).is_err());
    assert_eq!(log.authenticate(&PEER)?, None);
    assert!(matches!(
        log.recover(ticket.permit, read())?,
        r::Reply::Sealed(_)
    ));
    raw.execute_batch("DROP TRIGGER stop_claim")?;
    for _ in 0..2 {
        assert!(
            matches!(log.recover(proof,claim(candidate,PEER))?,r::Reply::Active(id) if id==candidate)
        );
        assert_eq!(log.authenticate(&PEER)?, Some(candidate));
    }
    assert!(matches!(
        log.recover(proof, claim(Id::new_v4(), OTHER))?,
        r::Reply::Denied
    ));
    assert!(matches!(
        log.recover(proof, claim(candidate, OTHER))?,
        r::Reply::Denied
    ));
    assert!(matches!(
        log.recover(ticket.permit, read())?,
        r::Reply::Denied
    ));
    assert!(!log.recognizes_recovery(&ticket.permit)?);
    assert!(log.recognizes_recovery(&proof)?);
    assert_eq!(log.follow(candidate, ticket.stream, 0)?, Ok(0));
    log.revoke(candidate)?;
    assert!(matches!(
        log.recover(proof, claim(candidate, PEER))?,
        r::Reply::Denied
    ));
    assert!(log.authenticate(&PEER)?.is_none());
    Ok(())
}
#[cfg(feature = "restore")]
#[test]
fn archive_only_reads_the_verified_personal_snapshot() -> Result<()> {
    use mellow_relay::Archive;
    use mellow_wire::{Stream, devices as d, recovery as r};
    let (dir, mut log, issuer, ticket) = owner()?;
    let slot = Id::new_v4();
    let proof = [8; 32];
    let child = Stream {
        server: ticket.stream.server,
        scope: Id::new_v4(),
        epoch: Id::new_v4(),
    };
    assert_eq!(
        log.follow_space(issuer, ticket.stream, child, 0, true)?,
        Ok(0)
    );
    let reserve = d::Request {
        version: d::VERSION,
        account: ticket.stream,
        action: d::Action::Reserve(r::Create {
            revision: Default::default(),
            slot,
            permit: ticket.permit,
            proof,
            card: "a".repeat(80),
            body: "b".repeat(256),
        }),
    };
    assert!(matches!(log.manage(OWNER, reserve)?, d::Reply::Reserved));
    let backup = dir.path().join("archive.sqlite");
    log.backup(&backup)?;
    let bytes = std::fs::read(&backup)?;
    assert!(
        Archive::read(
            &backup,
            Ticket {
                permit: OTHER,
                ..ticket
            },
            |_| Ok(())
        )
        .is_err()
    );
    Archive::read(&backup, ticket, |db| {
        assert_eq!(db.sealed(), "b".repeat(256));
        assert_eq!(db.snapshot().streams, 2);
        assert!(db.package(issuer, proof).is_err());
        assert!(db.package(slot, OWNER).is_err());
        assert!(db.package(slot, proof)?.is_none());
        assert_eq!(db.visit(ticket.stream, |_| unreachable!())?, 0);
        assert_eq!(db.visit(child, |_| unreachable!())?, 0);
        for unknown in [
            Stream {
                epoch: Id::new_v4(),
                ..child
            },
            Stream {
                scope: Id::new_v4(),
                ..child
            },
            Stream {
                server: Id::new_v4(),
                ..child
            },
        ] {
            assert!(db.visit(unknown, |_| unreachable!()).is_err());
        }
        Ok(())
    })?;
    assert_eq!(bytes, std::fs::read(&backup)?);
    Log::verify_backup(&backup)?;
    log.revoke(slot)?;
    let revoked = dir.path().join("revoked.sqlite");
    log.backup(&revoked)?;
    assert!(Archive::read(&revoked, ticket, |_| Ok(())).is_err());
    Ok(())
}
