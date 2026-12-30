//! A reconnect has to drain the outbox while still reading receipts, key
//! changes and edits from peers. Limit both the number of unconfirmed
//! pushes and their serialized size. Never delay a single edit to fill a batch.
use super::{IO, MAX_FRAME, Message, Request, Result, Shared, Socket, ensure, timeout};
use futures_util::SinkExt;
use mellow_wire::Id;
use std::{collections::BTreeMap, time::Instant};

const ENTRIES: usize = 256;
const BYTES: usize = 384 * 1024;
// Release the replica lock between reads, even during a large import.
const PAGE: usize = 32;
const _: () = assert!(MAX_FRAME <= BYTES / 2);

/// Connection-local only. A new connection starts at the beginning of
/// the durable outbox after validating its overlap with the relay.
#[derive(Default)]
pub(super) struct Upload {
    pub(super) compact: bool,
    after: u64,
    outstanding: BTreeMap<Id, (Instant, usize)>,
    bytes: usize,
}

impl Upload {
    fn room(&self) -> usize {
        if self.bytes > BYTES - MAX_FRAME {
            return 0;
        }
        PAGE.min(ENTRIES - self.outstanding.len())
    }

    pub(super) fn refill(&self) -> bool {
        self.outstanding.len() < ENTRIES / 2 && self.bytes < BYTES / 2
    }

    fn track(&mut self, op: Id, counter: u64, size: usize) {
        self.after = counter;
        self.outstanding.insert(op, (Instant::now(), size));
        self.bytes += size;
    }

    pub(super) fn acknowledge(&mut self, op: &Id) -> Option<Instant> {
        let (sent, size) = self.outstanding.remove(op)?;
        self.bytes -= size;
        Some(sent)
    }

    pub(super) async fn pump(&mut self, socket: &mut Socket, shared: &Shared) -> Result<()> {
        let history = shared.account.get().map(|account| account.history());
        loop {
            let limit = self.room();
            if limit == 0 || shared.continuity().paused() {
                return Ok(());
            }
            let pending = {
                let mut db = shared.db.lock().unwrap();
                let stream = shared.parent.unwrap_or(db.binding().stream);
                db.for_delivery(
                    self.after,
                    limit as i64,
                    history.as_deref().map(|keys| (stream, keys)),
                )?
            };
            if pending.is_empty() {
                return Ok(());
            }
            let last = pending.len() < limit;
            for envelope in pending {
                if self.room() == 0 || shared.continuity().paused() {
                    break;
                }
                let header = envelope.header;
                ensure!(
                    header.counter > self.after && !self.outstanding.contains_key(&header.op),
                    "Invalid operation header."
                );
                let frame = if self.compact
                    && let Some(data) = mellow_wire::compact::push(&envelope)
                {
                    Message::Binary(data.into())
                } else {
                    Message::Text(serde_json::to_string(&Request::Push(envelope))?.into())
                };
                ensure!(frame.len() <= MAX_FRAME, "Edit too large.");
                self.track(header.op, header.counter, frame.len());
                timeout(IO, socket.feed(frame)).await??;
            }
            // Flush immediately, even when the page holds a single edit.
            // No timer or future local write is needed to release a tail.
            timeout(IO, socket.flush()).await??;
            if last {
                return Ok(());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn large_writes_leave_room_for_incoming_messages() {
        let mut upload = Upload::default();
        for n in 1..=4 {
            assert_ne!(upload.room(), 0);
            upload.track(Id::from_u128(n), n as u64, MAX_FRAME);
        }
        assert_eq!(upload.bytes, BYTES);
        assert_eq!(upload.room(), 0);
        for n in [2, 1] {
            let op = Id::from_u128(n);
            assert!(upload.acknowledge(&op).is_some());
            assert!(upload.acknowledge(&op).is_none());
        }
        assert!(!upload.refill());
        assert_eq!(upload.bytes, 2 * MAX_FRAME);
        upload.acknowledge(&Id::from_u128(4));
        assert!(upload.refill());
        assert_eq!(upload.after, 4);
    }

    #[test]
    fn small_edits_have_a_bounded_window_across_pages() {
        let mut upload = Upload::default();
        for n in 1..=ENTRIES {
            assert_eq!(upload.room(), PAGE.min(ENTRIES + 1 - n));
            upload.track(Id::from_u128(n as u128), n as u64, 800);
        }
        assert_eq!(upload.room(), 0);
        assert!(!upload.refill());
        for n in 1..=ENTRIES {
            upload.acknowledge(&Id::from_u128(n as u128));
        }
        assert!(upload.refill());
        assert_eq!(upload.bytes, 0);
        assert_eq!(upload.after as usize, ENTRIES);
    }
}
