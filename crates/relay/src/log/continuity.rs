use super::{Id, Log, Result, Stop, Stream, params};
use mellow_wire::Position;
use std::collections::BTreeSet;

impl Log {
    /// Check established sibling streams before registering a card, creating
    /// a child or allowing an upload. In particular a restored ordinary
    /// stream can still be current even when a locked Space is missing.
    pub(crate) fn check_positions(
        &self,
        device: Id,
        account: Stream,
        current: Id,
        positions: &[Position],
    ) -> Result<Result<(), Stop>> {
        if let Err(stop) = self.follow(device, account, 0)? {
            return Ok(Err(stop));
        }
        Self::match_positions(&self.db, account, Some(current), positions)
    }

    /// During a key change the ordinary cursor has to match too. Use the
    /// same snapshot as the device roster and the server key history.
    pub(super) fn match_positions(
        db: &super::Connection,
        account: Stream,
        current: Option<Id>,
        positions: &[Position],
    ) -> Result<Result<(), Stop>> {
        if Self::is_child(db, account.scope)?
            || positions.len() + usize::from(current.is_some()) > 65
        {
            return Ok(Err(Stop::Invalid));
        }
        let mut seen = BTreeSet::from_iter(current);
        let mut check = db.prepare_cached(
            "SELECT EXISTS(SELECT 1 FROM streams s
               JOIN log l ON l.scope=s.scope AND l.seq=?3
               WHERE s.scope=?1 AND s.epoch=?2 AND s.head>=?3 AND l.op=?4
                 AND ((s.scope=?5 AND s.epoch=?6) OR EXISTS(
                   SELECT 1 FROM scopes c
                   WHERE c.child=s.scope AND c.parent=?5 AND c.parent_epoch=?6)))",
        )?;
        let root = account.scope.to_string();
        let epoch = account.epoch.to_string();
        for position in positions {
            if position.seq == 0
                || position.seq > i64::MAX as u64
                || position.scope.is_nil()
                || position.op.is_nil()
                || position.epoch.is_nil()
                || !seen.insert(position.scope)
            {
                return Ok(Err(Stop::Invalid));
            }
            let matches: bool = check.query_row(
                params![
                    position.scope.to_string(),
                    position.epoch.to_string(),
                    position.seq,
                    position.op.to_string(),
                    root,
                    epoch,
                ],
                |row| row.get(0),
            )?;
            if !matches {
                return Ok(Err(Stop::Rollback));
            }
        }
        Ok(Ok(()))
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use mellow_wire::{Envelope, Header, VERSION};

    #[test]
    fn only_a_position_in_the_same_account_at_that_epoch_can_match() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut log = Log::create(&dir.path().join("relay.sqlite"))?;
        let root = log.add_stream()?;
        let (device, _) = log.enroll(root)?;
        let other = log.add_stream()?;
        let (stranger, _) = log.enroll(other)?;
        let a = Stream {
            scope: Id::new_v4(),
            epoch: Id::new_v4(),
            ..root
        };
        assert_eq!(log.follow_space(device, root, a, 0, true)?, Ok(0));
        let append = |db: &mut Log, author, stream: Stream, counter| -> Result<Position> {
            let op = Id::new_v4();
            let envelope = Envelope {
                header: Header {
                    version: VERSION,
                    author,
                    counter,
                    stream,
                    op,
                },
                sealed: "a".repeat(56),
            };
            assert!(db.append(author, stream, envelope)?.is_ok());
            Ok(Position {
                scope: stream.scope,
                epoch: stream.epoch,
                seq: counter,
                op,
            })
        };
        let one = append(&mut log, device, a, 1)?;
        let two = append(&mut log, device, a, 2)?;
        let parent = append(&mut log, device, root, 1)?;
        let foreign = append(&mut log, stranger, other, 1)?;
        let check =
            |positions: &[Position]| log.check_positions(device, root, root.scope, positions);
        // A slower client can be behind the relay. The exact edit matters.
        assert_eq!(check(&[one])?, Ok(()));
        assert_eq!(check(&[two])?, Ok(()));
        assert_eq!(
            log.check_positions(device, root, a.scope, &[parent])?,
            Ok(())
        );
        for position in [
            foreign,
            Position { seq: 2, ..one },
            Position { seq: 3, ..two },
            Position {
                epoch: Id::new_v4(),
                ..two
            },
            Position {
                scope: Id::new_v4(),
                ..two
            },
        ] {
            assert_eq!(check(&[position])?, Err(Stop::Rollback));
        }
        for positions in [
            &[one, two][..],
            &[parent],
            &[Position { seq: 0, ..one }],
            &[one; 65],
        ] {
            assert_eq!(check(positions)?, Err(Stop::Invalid));
        }
        assert_eq!(
            log.check_positions(stranger, root, a.scope, &[parent])?,
            Err(Stop::Access)
        );
        log.revoke(device)?;
        assert_eq!(check(&[one])?, Err(Stop::Access));
        Ok(())
    }
}
