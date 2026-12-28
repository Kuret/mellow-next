//! Wrap the already sealed journal record. Every device can still receive a
//! locked Space. Only the Space's own key can open the inner record.
use super::KeyHistory;
use crate::Key;
use anyhow::{Result, ensure};
use mellow_wire::checkpoint::{MAX_BYTES, Point};
use mellow_wire::{Envelope, MAX_PAYLOAD, Stop, Stream, devices::Revision};

impl KeyHistory {
    pub(crate) fn includes(&self, revision: Revision) -> bool {
        revision.valid()
            && (revision.number == 0
                || self
                    .0
                    .get(revision.number as usize - 1)
                    .is_some_and(|generation| generation.0 == revision.id))
    }

    pub(crate) fn wrap_checkpoint(
        &self,
        account: Stream,
        point: Point,
        inner: String,
    ) -> Result<String> {
        ensure!(point.revision == self.revision() && inner.len() <= MAX_BYTES);
        let Some(latest) = self.0.last() else {
            return Ok(inner);
        };
        let key = Key::decode(&latest.1)?;
        let context = ("personal-checkpoint", 1, account, point);
        let sealed = key.seal(context, &inner)?;
        ensure!(sealed.len() <= MAX_BYTES && key.open::<String>(context, &sealed)? == inner);
        Ok(sealed)
    }

    pub(crate) fn open_checkpoint(
        &self,
        account: Stream,
        point: Point,
        body: String,
    ) -> Result<String> {
        ensure!(point.revision == self.revision() && body.len() <= MAX_BYTES);
        let Some(latest) = self.0.last() else {
            return Ok(body);
        };
        let key = Key::decode(&latest.1)?;
        key.open(("personal-checkpoint", 1, account, point), &body)
    }

    pub(crate) fn wrap(&self, account: Stream, inner: &Envelope) -> Result<String> {
        let Some(latest) = self.0.last() else {
            return Ok(inner.sealed.clone());
        };
        let revision = self.revision();
        ensure!(inner.sealed.len() <= MAX_PAYLOAD, "Edit too large.");
        let body = Key::decode(&latest.1)?.seal(
            ("personal-delivery", 1, account, revision, inner.header),
            &inner.sealed,
        )?;
        let text = revision.prefix(&body);
        ensure!(Revision::split(&text).is_some(), "Invalid delivery record.");
        Ok(text)
    }

    pub(crate) fn unwrap_delivery(
        &self,
        account: Stream,
        item: &mut Envelope,
        minimum: Revision,
    ) -> Result<Revision, Stop> {
        let (revision, body) = Revision::split(&item.sealed).ok_or(Stop::Invalid)?;
        if revision.number < minimum.number
            || (revision.number == minimum.number && revision != minimum)
        {
            return Err(Stop::Rollback);
        }
        if revision.number == 0 {
            return Ok(revision);
        }
        let generation = self
            .0
            .get(revision.number as usize - 1)
            .ok_or(Stop::Rekey)?;
        if generation.0 != revision.id {
            return Err(Stop::Rollback);
        }
        let key = Key::decode(&generation.1).map_err(|_| Stop::Invalid)?;
        let inner: String = key
            .open(
                ("personal-delivery", 1, account, revision, item.header),
                body,
            )
            .map_err(|_| Stop::Invalid)?;
        if inner.len() > MAX_PAYLOAD || inner.contains('.') {
            return Err(Stop::Invalid);
        }
        item.sealed = inner;
        Ok(revision)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mellow_wire::{Header, Id, MAX_FRAME, Request};

    #[test]
    fn exact_header_and_stream_are_authenticated_on_the_largest_edit() {
        let account = Stream {
            server: Id::new_v4(),
            scope: Id::new_v4(),
            epoch: Id::new_v4(),
        };
        let child = Stream {
            scope: Id::new_v4(),
            ..account
        };
        let naive = KeyHistory::default();
        let current = naive.next().unwrap();
        let future = current.next().unwrap();
        let inner = Envelope {
            header: Header {
                version: 1,
                stream: child,
                author: Id::new_v4(),
                counter: 1,
                op: Id::new_v4(),
            },
            sealed: "a".repeat(MAX_PAYLOAD),
        };
        let mut wire = Envelope {
            header: inner.header,
            sealed: current.wrap(account, &inner).unwrap(),
        };
        assert!(
            serde_json::to_vec(&Request::Push(wire.clone()))
                .unwrap()
                .len()
                < MAX_FRAME
        );
        let zero = Revision::default();
        assert_eq!(
            future.unwrap_delivery(account, &mut wire.clone(), future.revision()),
            Err(Stop::Rollback)
        );
        assert_eq!(
            naive.unwrap_delivery(account, &mut wire.clone(), zero),
            Err(Stop::Rekey)
        );
        assert_eq!(
            future.unwrap_delivery(child, &mut wire.clone(), zero),
            Err(Stop::Invalid)
        );
        let mut altered = wire.clone();
        altered.header.counter += 1;
        assert_eq!(
            future.unwrap_delivery(account, &mut altered, zero),
            Err(Stop::Invalid)
        );
        assert_eq!(
            future.unwrap_delivery(account, &mut wire, zero),
            Ok(current.revision())
        );
        assert_eq!(wire, inner);
        assert_eq!(
            future.unwrap_delivery(account, &mut wire, current.revision()),
            Err(Stop::Rollback)
        );
    }
}
