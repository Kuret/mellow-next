use super::*;
use crate::{LostEdit, Replica};
use mellow_model::{Conflict, HOME, Placement};
use mellow_wire::{Entry, Id};
use std::path::Path;

fn client(stream: Stream, secret: &str) -> Result<Replica> {
    Replica::open(
        Path::new(":memory:"),
        Binding {
            device: Id::new_v4(),
            stream,
        },
        Key::decode(secret)?,
    )
}

fn pair() -> Result<(Replica, Replica)> {
    let stream = Stream {
        server: Id::new_v4(),
        scope: Id::new_v4(),
        epoch: Id::new_v4(),
    };
    let secret = Key::generate().encode();
    let mut device = client(stream, &secret)?;
    let id = Id::new_v4();
    device.local_batch(|_, add| {
        for i in 0..INTERVAL / 2 {
            let item = if i == 0 { id } else { Id::new_v4() };
            add(Command::Open {
                id: item,
                title: "Example".into(),
                url: "https://control.test/".into(),
                at: Placement::end(HOME),
            });
            add(Command::close(item));
        }
        Ok(())
    })?;
    let entries: Vec<_> = device
        .pending()?
        .into_iter()
        .enumerate()
        .map(|(i, envelope)| Entry {
            seq: 1 + i as u64,
            envelope,
        })
        .collect();
    device.receive_batch(&entries)?;
    assert!(device.view().unwrap().closed.contains(&id));
    device.write_local(6, &"Only on this device")?;
    Arc::make_mut(&mut device.state.as_mut().unwrap().base.lost).push(LostEdit {
        op: Id::new_v4(),
        reason: Conflict::Stale,
        command: Command::CreateSpace {
            id: Id::new_v4(),
            name: "Private recovery".into(),
        },
    });
    Ok((device, client(stream, &secret)?))
}

#[test]
fn sealed_data_matches_only_the_committed_model_and_the_exact_cut() -> Result<()> {
    let (mut owner, mut fresh) = pair()?;
    let stream = owner.binding.stream;
    let zero = KeyHistory::default();
    let source = owner.source(&zero)?;
    let tip = source.tip.clone();
    let (point, body) = source.seal(stream, &zero)?;
    let mut payload: serde_json::Value = owner
        .state
        .as_ref()
        .unwrap()
        .key
        .open(context(stream, point, Revision::default(), &tip), &body)?;
    let trail = payload.as_object_mut().unwrap().remove("trail").unwrap();
    let trail: Trail = serde_json::from_value(trail)?;
    assert!(trail.covers(point.seq, tip.header, owner.view().unwrap()));
    assert_eq!(payload, serde_json::to_value(owner.view().unwrap())?);
    let read_by_older_client: Model = owner
        .state
        .as_ref()
        .unwrap()
        .key
        .open(context(stream, point, Revision::default(), &tip), &body)?;
    assert_eq!(owner.view(), Some(&read_by_older_client));
    let verify = |account, keys: &KeyHistory, p, t| {
        fresh
            .new_recipient()?
            .verify(account, keys, p, t, body.clone())
    };
    assert!(
        verify(
            stream,
            &zero,
            Point {
                seq: point.seq + 1,
                ..point
            },
            tip.clone()
        )
        .is_err()
    );
    assert!(
        verify(
            stream,
            &zero,
            Point {
                author: Id::new_v4(),
                ..point
            },
            tip.clone()
        )
        .is_err()
    );
    let other = Stream {
        epoch: Id::new_v4(),
        ..stream
    };
    assert!(verify(other, &zero, point, tip.clone()).is_err());
    let mut changed = tip.clone();
    // A perfectly authentic, different encryption of the same command is
    // still a divergent tip. It must not be used as evidence for this cut.
    let key = &owner.state.as_ref().unwrap().key;
    let command = key.open::<Command>(("command", tip.header), &tip.sealed)?;
    changed.sealed = key.seal(("command", tip.header), &command)?;
    assert!(verify(stream, &zero, point, changed).is_err());
    let next = zero.next().unwrap();
    assert!(verify(stream, &next, point, tip.clone()).is_err());
    let verified = verify(stream, &zero, point, tip.clone())?;
    fresh.install(verified)?;
    assert_eq!(fresh.view(), owner.view());
    assert!(fresh.lost().unwrap().is_empty());
    assert!(fresh.read_local::<Option<String>>(6)?.is_none());
    assert!(fresh.new_recipient().is_err());
    fresh.receive(Entry {
        seq: point.seq,
        envelope: tip,
    })?;
    owner.local(Command::NewSpace { id: Id::new_v4() })?;
    assert!(owner.source(&zero).is_err());
    owner.lock();
    assert!(owner.source(&zero).is_err());
    Ok(())
}

#[test]
fn late_join_cannot_discard_work_or_overwrite_a_new_unlock() -> Result<()> {
    let (owner, mut fresh) = pair()?;
    let keys = KeyHistory::default();
    let stream = owner.binding.stream;
    let source = owner.source(&keys)?;
    let tip = source.tip.clone();
    let (point, body) = source.seal(stream, &keys)?;
    let make = |fresh: &Replica| {
        fresh
            .new_recipient()?
            .verify(stream, &keys, point, tip.clone(), body.clone())
    };
    let verified = make(&fresh)?;
    let secret = fresh.state.as_ref().unwrap().key.encode();
    fresh.lock();
    assert!(fresh.new_recipient().is_err());
    fresh.unlock(Key::decode(&secret)?)?;
    assert!(fresh.install(verified).is_err());
    let verified = make(&fresh)?;
    let pending = fresh.local(Command::NewSpace { id: Id::new_v4() })?;
    assert!(fresh.install(verified).is_err());
    assert_eq!(fresh.received(), 0);
    assert_eq!(fresh.pending()?, vec![pending]);
    assert_eq!(fresh.view().unwrap().spaces.len(), 2);
    Ok(())
}

#[test]
fn disk_full_rolls_back_the_origin_cursor_and_cached_state() -> Result<()> {
    let (owner, mut fresh) = pair()?;
    let keys = KeyHistory::default();
    let stream = owner.binding.stream;
    let source = owner.source(&keys)?;
    let tip = source.tip.clone();
    let (point, body) = source.seal(stream, &keys)?;
    let verified = fresh
        .new_recipient()?
        .verify(stream, &keys, point, tip, body)?;
    let pages: i32 = fresh
        .db
        .query_row("PRAGMA page_count", [], |row| row.get(0))?;
    fresh
        .db
        .execute_batch(&format!("PRAGMA max_page_count={pages}"))?;
    let err = fresh.install(verified).unwrap_err();
    assert_eq!(
        err.downcast_ref::<rusqlite::Error>()
            .unwrap()
            .sqlite_error_code(),
        Some(rusqlite::ErrorCode::DiskFull)
    );
    assert_eq!(fresh.view(), Some(&Model::default()));
    assert_eq!(fresh.received(), 0);
    assert_eq!(bootstrap::origin(&fresh.db)?, 0);
    assert!(fresh.db.query_row(
        "SELECT received=0 AND applied=0 AND NOT EXISTS(SELECT 1 FROM journal)
        AND NOT EXISTS(SELECT 1 FROM checkpoint) FROM identity",
        [],
        |r| r.get::<_, bool>(0)
    )?);
    Ok(())
}
#[test]
fn old_payloads_still_bootstrap_but_incomplete_author_counts_are_rejected() -> Result<()> {
    let (owner, mut fresh) = pair()?;
    let stream = owner.binding.stream;
    let keys = KeyHistory::default();
    let source = owner.source(&keys)?;
    let point = source.point;
    let tip = source.tip;
    let context = context(stream, point, source.delivery, &tip);
    let invalid = Snapshot {
        model: source.model,
        trail: Some(Arc::new(Trail::default())),
    };
    let body = source.key.seal(&context, &invalid)?;
    assert!(
        fresh
            .new_recipient()?
            .verify(stream, &keys, point, tip.clone(), body)
            .is_err()
    );
    let body = source.key.seal(&context, &invalid.model)?;
    let legacy = fresh
        .new_recipient()?
        .verify(stream, &keys, point, tip.clone(), body)?;
    assert_eq!(*legacy.base.trail, Trail::default());
    fresh.install(legacy)?;
    assert_eq!(owner.view(), fresh.view());
    Ok(())
}
#[test]
fn returning_requires_the_exact_prior_edit_and_an_unchanged_pending_queue() -> Result<()> {
    use crate::recovery::{CLOSED, ClosedTab};
    let (mut owner, mut phone) = pair()?;
    let keys = KeyHistory::default();
    let stream = owner.binding.stream;
    let raw: Vec<u8> =
        owner
            .db
            .query_row("SELECT envelope FROM journal WHERE seq=1", [], |row| {
                row.get(0)
            })?;
    let overlap = Entry {
        seq: 1,
        envelope: serde_json::from_slice(&raw)?,
    };
    phone.receive(overlap.clone())?;
    let first = phone.local(Command::NewSpace { id: Id::new_v4() })?;
    let last = owner.local(Command::NewSpace { id: Id::new_v4() })?;
    owner.receive(Entry {
        seq: INTERVAL + 1,
        envelope: last,
    })?;
    let source = owner.source(&keys)?;
    let tip = source.tip.clone();
    let (point, body) = source.seal(stream, &keys)?;
    let make = |device: &Replica| {
        device.returning(stream, &keys, overlap.clone())?.verify(
            stream,
            &keys,
            point,
            tip.clone(),
            body.clone(),
        )
    };
    let mut different = overlap.clone();
    different.envelope.sealed.push('a');
    assert!(phone.returning(stream, &keys, different).is_err());
    let mut different = overlap.clone();
    different.seq = 2;
    assert!(phone.returning(stream, &keys, different).is_err());
    let before = make(&phone)?;
    let second = phone.local(Command::NewSpace { id: Id::new_v4() })?;
    assert!(phone.install(before).is_err());
    let before = make(&phone)?;
    let secret = phone.state.as_ref().unwrap().key.encode();
    phone.lock();
    assert!(make(&phone).is_err());
    phone.unlock(Key::decode(&secret)?)?;
    assert!(phone.install(before).is_err());

    // A write failure after undo and the new interval have been inserted
    // must roll everything back. The original outbox can still be sent.
    phone.db.execute_batch("CREATE TRIGGER full BEFORE INSERT ON checkpoint BEGIN SELECT RAISE(FAIL,'disk full'); END;")?;
    let before = make(&phone)?;
    assert!(phone.install(before).is_err());
    assert_eq!(phone.received(), 1);
    assert_eq!(phone.pending()?, vec![first.clone(), second.clone()]);
    assert!(phone.read_local::<Vec<ClosedTab>>(CLOSED)?.is_empty());
    assert_eq!(
        phone
            .db
            .query_row("SELECT count(*) FROM journal", [], |r| r.get::<_, usize>(0))?,
        3
    );
    phone.db.execute_batch("DROP TRIGGER full;")?;

    // Late acceptance of the first command prevents a shortcut even if
    // the relay had already offered and sent the encrypted copy.
    let before = make(&phone)?;
    phone.receipt(first.header.op, 2)?;
    assert!(phone.install(before).is_err());
    assert_eq!(phone.received(), 1);
    assert!(phone.matches_receipt(first.header.op, 2)?);
    assert_eq!(phone.pending()?, vec![first, second]);
    Ok(())
}

/// No build that could write blocker settings has shared a checkpoint
/// without marking them. So an unmarked one has none, and is adopted as
/// ever. Only a device that knows better refuses a copy that lost them.
#[test]
fn a_copy_that_lost_settings_is_refused_by_a_device_that_has_them() -> Result<()> {
    use mellow_model::{FilterEdit, Filters};
    let stream = Stream {
        server: Id::new_v4(),
        scope: Id::new_v4(),
        epoch: Id::new_v4(),
    };
    let secret = Key::generate().encode();
    let keys = KeyHistory::default();
    let mut owner = client(stream, &secret)?;
    let mut author = client(stream, &secret)?;
    let first = owner.local(Command::Filter(FilterEdit::Enabled {
        prior: HOME,
        on: false,
    }))?;
    let first = Entry {
        seq: 1,
        envelope: first,
    };
    owner.receive(first.clone())?;
    author.receive(first.clone())?;
    author.local_batch(|_, add| {
        for _ in 0..=INTERVAL {
            add(Command::NewSpace { id: Id::new_v4() });
        }
        Ok(())
    })?;
    let tail: Vec<_> = (2..)
        .zip(author.pending()?)
        .map(|(seq, envelope)| Entry { seq, envelope })
        .collect();
    author.receive_batch(&tail)?;
    let good = author.source(&keys)?;
    let tip = good.tip.clone();
    let (point, body) = good.seal(stream, &keys)?;
    // What an earlier build would have shared from the same position.
    let mut source = author.source(&keys)?;
    let model = Arc::make_mut(&mut source.model);
    model.filters = Filters::default();
    let (_, stripped) = source.seal(stream, &keys)?;
    let adopt = |device: &mut Replica, start: Option<Entry>, body: &String| {
        let recipient = match start {
            Some(entry) => device.returning(stream, &keys, entry)?,
            None => device.new_recipient()?,
        };
        let verified = recipient.verify(stream, &keys, point, tip.clone(), body.clone())?;
        device.install(verified)
    };
    assert!(adopt(&mut owner, Some(first.clone()), &stripped).is_err());
    assert_eq!(owner.received(), 1);
    assert!(!owner.view().unwrap().filters.enabled.value);
    adopt(&mut owner, Some(first), &body)?;
    assert_eq!(owner.view(), author.view());
    let mut fresh = client(stream, &secret)?;
    adopt(&mut fresh, None, &stripped)?;
    assert_eq!(fresh.view().unwrap().filters, Filters::default());
    let mut fresh = client(stream, &secret)?;
    adopt(&mut fresh, None, &body)?;
    assert_eq!(fresh.view(), author.view());
    Ok(())
}
