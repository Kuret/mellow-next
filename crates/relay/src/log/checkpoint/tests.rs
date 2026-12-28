use super::*;
use mellow_wire::{
    Header,
    checkpoint::VERSION,
    link::{self, Action, Candidate, Reply, Ticket},
};
use tempfile::{TempDir, tempdir};

fn linked() -> Result<(TempDir, Log, Stream, Id, Id)> {
    let dir = tempdir()?;
    let mut log = Log::create(&dir.path().join("relay"))?;
    let ticket = log
        .first_device("wss://my.example/v1/live", false)?
        .ticket();
    let author = Id::new_v4();
    let reader = Id::new_v4();
    let mut register = |credential, ticket, action| {
        log.register(
            credential,
            link::Request {
                ticket,
                version: link::VERSION,
                action,
            },
        )
    };
    let candidate = Candidate {
        device: author,
        credential: [4; 32],
        proof: String::new(),
    };
    assert!(register(ticket.permit, ticket, Action::Apply(candidate))? == Reply::Approved);
    assert!(register([4; 32], ticket, Action::Activate(author))? == Reply::Active(author));
    let ticket = Ticket {
        permit: [6; 32],
        ..ticket
    };
    let peer = Candidate {
        device: reader,
        credential: [5; 32],
        proof: "q".repeat(90),
    };
    assert!(register([4; 32], ticket, Action::Invite)? == Reply::Pending);
    assert!(register(ticket.permit, ticket, Action::Apply(peer.clone()))? == Reply::Pending);
    assert!(
        register(
            [4; 32],
            ticket,
            Action::Approve {
                candidate: peer,
                grant: "g".repeat(200),
                revision: Revision::default()
            }
        )? == Reply::Approved
    );
    assert!(register([5; 32], ticket, Action::Activate(reader))? == Reply::Active(reader));
    Ok((dir, log, ticket.stream, author, reader))
}

fn fill(log: &mut Log, stream: Stream, author: Id, start: Seq, through: Seq) -> Result<Point> {
    let group: Vec<_> = (start..=through)
        .map(|counter| Envelope {
            header: Header {
                version: mellow_wire::VERSION,
                stream,
                author,
                counter,
                op: Id::new_v4(),
            },
            sealed: "g".repeat(60),
        })
        .collect();
    let op = group.last().unwrap().header.op;
    assert!(log.append_batch(author, stream, group)?.is_ok());
    Ok(Point {
        stream,
        author,
        seq: through,
        op,
        version: VERSION,
        revision: Revision::default(),
    })
}

#[test]
fn anchor_is_durable_and_an_existing_author_must_replay() -> Result<()> {
    let (dir, mut log, stream, author, reader) = linked()?;
    let revision = Revision::default();
    let checkpoint = fill(&mut log, stream, author, 1, INTERVAL)?;
    let bogus = Id::new_v4();
    for invalid in [
        Point {
            seq: INTERVAL - 1,
            ..checkpoint
        },
        Point {
            op: bogus,
            ..checkpoint
        },
        Point {
            author: reader,
            ..checkpoint
        },
        Point {
            version: VERSION + 1,
            ..checkpoint
        },
        Point {
            stream: Stream {
                epoch: bogus,
                ..stream
            },
            ..checkpoint
        },
        Point {
            revision: Revision {
                number: 1,
                id: bogus,
            },
            ..checkpoint
        },
    ] {
        assert!(!log.offers_checkpoint(author, invalid, 100)?);
    }
    assert!(!log.offers_checkpoint(author, checkpoint, 0)?);
    assert!(!log.offers_checkpoint(author, checkpoint, MAX_BYTES as u32 + 1)?);
    assert!(log.offers_checkpoint(author, checkpoint, 100)?);
    assert!(log.save_checkpoint(author, checkpoint, vec![b'a'; 100])?);
    assert!(!log.save_checkpoint(author, checkpoint, vec![b'b'; 128])?);
    let earlier = fill(&mut log, stream, author, INTERVAL + 1, INTERVAL * 2 - 1)?;
    assert!(!log.save_checkpoint(author, earlier, vec![b'b'; 200])?);
    let next = fill(&mut log, stream, author, INTERVAL * 2, INTERVAL * 2)?;
    assert!(log.save_checkpoint(author, next, vec![b'c'; 200])?);
    assert!(!log.save_checkpoint(author, checkpoint, vec![b'b'; 200])?);
    drop(log);
    let mut log = Log::open(&dir.path().join("relay"))?;
    let backup = dir.path().join("copy");
    log.backup(&backup)?;
    assert_eq!(Log::verify_backup(&backup)?.entries, next.seq);
    let saved = log.load_checkpoint(reader, stream, revision, 0)?.unwrap();
    assert_eq!(saved.point, next);
    assert!(next.matches(&saved.tip));
    assert_eq!(saved.sealed, vec![b'c'; 200]);
    assert!(log.load_checkpoint(author, stream, revision, 0)?.is_none());
    assert!(log.load_checkpoint(bogus, stream, revision, 0)?.is_none());
    fill(&mut log, stream, reader, 1, 1)?;
    assert!(log.load_checkpoint(reader, stream, revision, 0)?.is_none());
    assert_eq!(log.follow(reader, stream, 0)?, Ok(INTERVAL * 2 + 1));
    Ok(())
}

#[test]
fn child_access_follows_parent_including_during_transfers() -> Result<()> {
    let (_dir, mut log, parent, author, reader) = linked()?;
    let other = log.add_stream()?;
    let (outsider, _) = log.enroll(other)?;
    let stream = Stream {
        server: parent.server,
        scope: Id::new_v4(),
        epoch: Id::new_v4(),
    };
    let revision = Revision::default();
    assert_eq!(log.follow_space(author, parent, stream, 0, true)?, Ok(0));
    let first = fill(&mut log, stream, author, 1, INTERVAL)?;
    assert!(!log.checkpoint_access(author, other, revision)?);
    assert!(!log.checkpoint_access(outsider, other, revision)?);
    assert!(!log.checkpoint_access(outsider, stream, revision)?);
    assert!(log.save_checkpoint(author, first, vec![b'a'; 100])?);
    assert!(log.load_checkpoint(reader, parent, revision, 0)?.is_none());
    assert!(log.load_checkpoint(reader, stream, revision, 0)?.is_some());
    assert!(log.checkpoint_access(reader, stream, revision)?);
    let second = fill(&mut log, stream, author, INTERVAL + 1, INTERVAL * 2)?;
    assert!(log.offers_checkpoint(author, second, 100)?);
    log.revoke(author)?;
    assert!(!log.save_checkpoint(author, second, vec![b'b'; 100])?);
    assert!(log.load_checkpoint(reader, stream, revision, 0)?.is_none());
    log.revoke(reader)?;
    assert!(!log.checkpoint_access(reader, stream, revision)?);
    Ok(())
}

#[test]
fn a_cached_copy_cannot_conceal_a_missing_prefix() -> Result<()> {
    let (_dir, mut log, stream, author, reader) = linked()?;
    let point = fill(&mut log, stream, author, 1, INTERVAL)?;
    assert!(log.save_checkpoint(author, point, vec![b'a'; 100])?);
    log.db.execute("DELETE FROM log WHERE seq=10", [])?;
    assert!(
        log.load_checkpoint(reader, stream, point.revision, 0)?
            .is_none()
    );
    assert!(matches!(
        log.read(reader, stream, 0, INTERVAL)?,
        Err(mellow_wire::Stop::Expired)
    ));
    Ok(())
}
#[test]
fn returning_author_receives_the_exact_overlap_only_for_an_uncontested_gap() -> Result<()> {
    let (_dir, mut log, stream, author, reader) = linked()?;
    let revision = Revision::default();
    let local = fill(&mut log, stream, reader, 1, 1)?;
    let mut point = fill(&mut log, stream, author, 1, INTERVAL)?;
    point.seq += 1;
    assert!(log.save_checkpoint(author, point, vec![b'x'; 200])?);
    assert!(!log.has_checkpoint(reader, stream, revision, 0)?);
    assert!(log.has_checkpoint(reader, stream, revision, 1)?);
    assert!(!log.has_checkpoint(reader, stream, revision, 2)?);
    assert!(log.load_checkpoint(reader, stream, revision, 2)?.is_none());
    let saved = log.load_checkpoint(reader, stream, revision, 1)?.unwrap();
    let overlap = saved.overlap.unwrap();
    assert_eq!(overlap.seq, 1);
    assert_eq!(overlap.envelope.header.op, local.op);
    assert_eq!(
        overlap.envelope,
        log.read(reader, stream, 0, 1)?.unwrap()[0].envelope
    );
    assert!(point.matches(&saved.tip));

    // The device did not see its own commit. Even if the relay accepted
    // it after the checkpoint offer, only full replay can settle that ID.
    fill(&mut log, stream, reader, 2, 2)?;
    assert!(!log.has_checkpoint(reader, stream, revision, 1)?);
    assert!(log.load_checkpoint(reader, stream, revision, 1)?.is_none());
    Ok(())
}
#[test]
fn returning_reader_prefers_a_short_replay_to_a_large_checkpoint() -> Result<()> {
    let (_dir, mut log, stream, author, reader) = linked()?;
    let revision = Revision::default();
    let point = fill(&mut log, stream, author, 1, INTERVAL + 1)?;
    assert!(log.save_checkpoint(author, point, vec![b'a'; 1024 * 1024])?);
    assert!(!log.has_checkpoint(reader, stream, revision, 1)?);
    assert!(log.load_checkpoint(reader, stream, revision, 1)?.is_none());
    assert_eq!(log.follow(reader, stream, 1)?, Ok(point.seq));
    Ok(())
}
