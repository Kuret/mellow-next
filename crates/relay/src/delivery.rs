//! Send a burst that is already available without waiting for more edits.
//! Keep each WebSocket frame intact so old clients need no protocol change.
use super::{IO, Message, Reply, Result, WebSocket, timeout};
use futures_util::SinkExt;
use mellow_wire::{Entry, Seq, Stream};
use std::sync::Arc;
use tokio::sync::broadcast::{Receiver, error::TryRecvError};

pub(super) const BUFFER: usize = 16 * 1024;

pub(super) async fn send_ready(
    ws: &mut WebSocket,
    compact: bool,
    replies: impl IntoIterator<Item = Reply>,
) -> Result<()> {
    for reply in replies {
        let frame = if compact && let Some(data) = mellow_wire::compact::reply(&reply) {
            Message::Binary(data.into())
        } else {
            Message::Text(serde_json::to_string(&reply)?.into())
        };
        timeout(IO, ws.feed(frame)).await??;
    }
    timeout(IO, ws.flush()).await??;
    Ok(())
}

// The caller checks membership and the durable head against the *last*
// sequence after collecting this group. A gap anywhere in it requires
// replay from the original cursor, before releasing even the first item.
pub(super) fn consecutive(
    first: Arc<Entry>,
    live: &mut Receiver<Arc<Entry>>,
    stream: Stream,
    mut cursor: Seq,
) -> Option<Vec<Arc<Entry>>> {
    const EVENTS: usize = 32;
    const BYTES: usize = 256 * 1024;
    let mut group = Vec::new();
    let mut bytes = 0;
    let mut current = first;
    for index in 0..EVENTS {
        if current.envelope.header.stream == stream && current.seq > cursor {
            if current.seq != cursor + 1 {
                return None;
            }
            cursor = current.seq;
            bytes += current.envelope.sealed.len();
            group.push(current);
        }
        // Never pop a further message when this turn's budget is spent.
        if bytes >= BYTES || index + 1 == EVENTS {
            break;
        }
        match live.try_recv() {
            Ok(next) => current = next,
            Err(TryRecvError::Lagged(_)) => return None,
            Err(TryRecvError::Empty | TryRecvError::Closed) => break,
        }
    }
    Some(group)
}
#[cfg(test)]
mod tests {
    use super::*;
    use mellow_wire::{Envelope, Header, Id, VERSION};
    use tokio::sync::broadcast::channel;

    fn stream() -> Stream {
        Stream {
            server: Id::new_v4(),
            scope: Id::new_v4(),
            epoch: Id::new_v4(),
        }
    }

    fn edit(stream: Stream, seq: Seq) -> Arc<Entry> {
        Arc::new(Entry {
            seq,
            envelope: Envelope {
                header: Header {
                    version: VERSION,
                    stream,
                    author: Id::new_v4(),
                    counter: seq,
                    op: Id::new_v4(),
                },
                sealed: "a".repeat(80),
            },
        })
    }

    #[test]
    fn buffered_edits_stay_in_their_stream_in_sequence() {
        let own = stream();
        let other = Stream {
            scope: Id::new_v4(),
            ..own
        };
        let old = Stream {
            epoch: Id::new_v4(),
            ..own
        };
        let (events, mut live) = channel(32);
        for next in [
            edit(other, 11),
            edit(old, 11),
            edit(own, 10),
            edit(own, 11),
            edit(own, 11),
            edit(other, 12),
            edit(own, 12),
        ] {
            events.send(next).unwrap();
        }
        let group = consecutive(edit(own, 9), &mut live, own, 10).unwrap();
        assert_eq!(group.iter().map(|e| e.seq).collect::<Vec<_>>(), [11, 12]);
        assert!(group.iter().all(|e| e.envelope.header.stream == own));
        assert!(live.is_empty());
    }

    #[test]
    fn a_gap_or_lag_needs_replay_from_the_original_cursor() {
        let own = stream();
        let (events, mut live) = channel(2);
        events.send(edit(own, 4)).unwrap();
        assert!(consecutive(edit(own, 2), &mut live, own, 1).is_none());
        for seq in 3..6 {
            events.send(edit(own, seq)).unwrap();
        }
        assert!(consecutive(edit(own, 2), &mut live, own, 1).is_none());
    }

    #[test]
    fn end_a_busy_turn_without_eating_the_next_message() {
        let own = stream();
        for (size, count) in [(80, 32), (65536, 4)] {
            let (events, mut live) = channel(64);
            for seq in 1..=35 {
                let mut next = edit(own, seq);
                Arc::make_mut(&mut next).envelope.sealed = "x".repeat(size);
                events.send(next).unwrap();
            }
            let first = live.try_recv().unwrap();
            let group = consecutive(first, &mut live, own, 0).unwrap();
            assert_eq!(group.len(), count);
            assert_eq!(live.try_recv().unwrap().seq, count as u64 + 1);
        }
    }

    #[test]
    fn off_stream_activity_also_obeys_the_event_limit() {
        let own = stream();
        let (events, mut live) = channel(64);
        for seq in 2..=32 {
            events.send(edit(stream(), seq)).unwrap();
        }
        events.send(edit(own, 1)).unwrap();
        assert!(
            consecutive(edit(stream(), 1), &mut live, own, 0)
                .unwrap()
                .is_empty()
        );
        assert_eq!(live.try_recv().unwrap().seq, 1);
    }
}
