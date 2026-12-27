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
    assert!(run(&mut log, OWNER, t, accept(&peer)) == Reply::Approved);
    assert!(
        run(
            &mut log,
            OWNER,
            t,
            Action::Approve {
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
            "DEVICE", "ACCESS", "APPROVED", "BY", &a, "Active", "First", "device", &b, "Revoked",
            &a
        ]
    );
    Ok(())
}
