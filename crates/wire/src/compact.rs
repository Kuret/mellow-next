//! One already sealed operation per binary WebSocket message. The JSON
//! handshake negotiates each direction for this connection. The operation
//! version, stream, author, counter, ID and sealed bytes survive byte for
//! byte. The relay and the local journals continue to use their existing
//! formats, authorization checks and replay rules.
//!
//! All numbers are big endian. Each message starts with MN, a u16 format
//! version and a one-byte kind. Entries and receipts then carry a u64
//! sequence. A receipt ends in its operation UUID. Pushes and entries
//! carry the full header, a u32 key revision (plus its UUID if nonzero),
//! a u32 byte count and the unmodified ciphertext.
use super::{
    Entry, Envelope, Header, Id, MAX_FRAME, Reply, Request, Stop, Stream, devices::Revision,
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};

pub const VERSION: u16 = 1;
const PUSH: u8 = 1;
const ENTRY: u8 = 2;
const RECEIPT: u8 = 3;

pub fn push(item: &Envelope) -> Option<Vec<u8>> {
    frame(item, None)
}

/// Control messages, including the first watermark, always remain JSON.
pub fn reply(reply: &Reply) -> Option<Vec<u8>> {
    match reply {
        Reply::Entry(entry) => frame(&entry.envelope, Some(entry.seq)),
        Reply::Receipt { op, seq } => {
            let mut out = prefix(RECEIPT, 29);
            out.extend(seq.to_be_bytes());
            out.extend(op.as_bytes());
            Some(out)
        }
        _ => None,
    }
}

fn prefix(kind: u8, capacity: usize) -> Vec<u8> {
    let mut out = Vec::with_capacity(capacity);
    out.extend(b"MN");
    out.extend(VERSION.to_be_bytes());
    out.push(kind);
    out
}

fn frame(item: &Envelope, seq: Option<u64>) -> Option<Vec<u8>> {
    let (revision, body) = Revision::split(&item.sealed)?;
    let h = &item.header;
    let mut out = prefix(
        if seq.is_some() { ENTRY } else { PUSH },
        128 + body.len() * 3 / 4,
    );
    if let Some(seq) = seq {
        out.extend(seq.to_be_bytes());
    }
    out.extend(h.version.to_be_bytes());
    for id in [h.stream.server, h.stream.scope, h.stream.epoch, h.author] {
        out.extend(id.as_bytes());
    }
    out.extend(h.counter.to_be_bytes());
    out.extend(h.op.as_bytes());
    out.extend(revision.number.to_be_bytes());
    if revision.number != 0 {
        out.extend(revision.id.as_bytes());
    }
    // Revision::split bounds the input before allocating any body buffer.
    // The strict decoder rejects padding and non-canonical trailing bits.
    let at = out.len();
    out.extend(0_u32.to_be_bytes());
    URL_SAFE_NO_PAD.decode_vec(body, &mut out).ok()?;
    let count = u32::try_from(out.len() - at - 4).ok()?;
    out[at..at + 4].copy_from_slice(&count.to_be_bytes());
    (out.len() <= MAX_FRAME).then_some(out)
}

struct Reader<'a>(&'a [u8]);

impl Reader<'_> {
    fn take<const N: usize>(&mut self) -> Result<[u8; N], Stop> {
        let (chunk, rest) = self.0.split_first_chunk().ok_or(Stop::Invalid)?;
        self.0 = rest;
        Ok(*chunk)
    }

    fn kind(&mut self) -> Result<u8, Stop> {
        if self.0.len() > MAX_FRAME {
            return Err(Stop::Invalid);
        }
        if &self.take::<2>()? != b"MN" || u16::from_be_bytes(self.take()?) != VERSION {
            return Err(Stop::Unsupported);
        }
        Ok(self.take::<1>()?[0])
    }

    fn id(&mut self) -> Result<Id, Stop> {
        let id = Id::from_bytes(self.take()?);
        (!id.is_nil()).then_some(id).ok_or(Stop::Invalid)
    }

    fn sequence(&mut self) -> Result<u64, Stop> {
        let n = u64::from_be_bytes(self.take()?);
        (1..=i64::MAX as u64)
            .contains(&n)
            .then_some(n)
            .ok_or(Stop::Invalid)
    }

    fn envelope(mut self) -> Result<Envelope, Stop> {
        let version = u16::from_be_bytes(self.take()?);
        if version != super::VERSION {
            return Err(Stop::Unsupported);
        }
        let stream = Stream {
            server: self.id()?,
            scope: self.id()?,
            epoch: self.id()?,
        };
        let header = Header {
            version,
            stream,
            author: self.id()?,
            counter: self.sequence()?,
            op: self.id()?,
        };
        let number = u32::from_be_bytes(self.take()?);
        let id = if number == 0 { Id::nil() } else { self.id()? };
        let revision = Revision { id, number };
        let size = u32::from_be_bytes(self.take()?) as usize;
        let limit = if number == 0 {
            super::MAX_PAYLOAD
        } else {
            super::devices::MAX_WRAPPED
        };
        if !revision.valid() || self.0.len() != size || size < 42 || size > limit * 3 / 4 {
            return Err(Stop::Invalid);
        }
        let body = URL_SAFE_NO_PAD.encode(self.0);
        let sealed = if number == 0 {
            body
        } else {
            revision.prefix(&body)
        };
        Ok(Envelope { header, sealed })
    }
}

/// The receiver must still run all ordinary append checks.
pub fn request(input: &[u8]) -> Result<Request, Stop> {
    let mut reader = Reader(input);
    match reader.kind()? {
        PUSH => reader.envelope().map(Request::Push),
        _ => Err(Stop::Invalid),
    }
}

pub fn response(input: &[u8]) -> Result<Reply, Stop> {
    let mut reader = Reader(input);
    match reader.kind()? {
        ENTRY => Ok(Reply::Entry(Entry {
            seq: reader.sequence()?,
            envelope: reader.envelope()?,
        })),
        RECEIPT => {
            let seq = reader.sequence()?;
            let op = reader.id()?;
            if !reader.0.is_empty() {
                return Err(Stop::Invalid);
            }
            Ok(Reply::Receipt { op, seq })
        }
        _ => Err(Stop::Invalid),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn item(n: usize, rotated: bool) -> Envelope {
        let body = URL_SAFE_NO_PAD.encode((0..n).map(|i| (i % 251) as u8).collect::<Vec<_>>());
        let sealed = if rotated {
            Revision {
                number: 256,
                id: Id::from_u128(6),
            }
            .prefix(&body)
        } else {
            body
        };
        Envelope {
            header: Header {
                version: super::super::VERSION,
                stream: Stream {
                    server: Id::from_u128(1),
                    scope: Id::from_u128(2),
                    epoch: Id::from_u128(3),
                },
                author: Id::from_u128(4),
                counter: 0x1234_5678_89ab_cdef,
                op: Id::from_u128(5),
            },
            sealed,
        }
    }

    #[test]
    fn both_delivery_generations_round_trip_at_the_size_limits() {
        for rotated in [false, true] {
            let max = if rotated {
                super::super::devices::MAX_WRAPPED
            } else {
                super::super::MAX_PAYLOAD
            } * 3
                / 4;
            for n in [42, 43, 44, 45, 217, max - 1, max] {
                let edit = item(n, rotated);
                let bytes = push(&edit).unwrap();
                assert_eq!(request(&bytes), Ok(Request::Push(edit.clone())));
                assert!(response(&bytes).is_err());
                let message = Reply::Entry(Entry {
                    seq: i64::MAX as u64,
                    envelope: edit,
                });
                let frame = reply(&message).unwrap();
                assert_eq!(frame.len(), bytes.len() + 8);
                assert!(frame.len() < MAX_FRAME);
                assert_eq!(response(&frame), Ok(message));
                assert!(request(&frame).is_err());
            }
            assert!(push(&item(max + 1, rotated)).is_none());
        }
    }

    #[test]
    fn one_message_cannot_be_a_prefix_of_another_or_change_direction() {
        let edit = item(161, true);
        let upload = push(&edit).unwrap();
        let delivered = reply(&Reply::Entry(Entry {
            seq: 1,
            envelope: edit.clone(),
        }))
        .unwrap();
        let receipt = Reply::Receipt {
            op: edit.header.op,
            seq: 7,
        };
        let ack = reply(&receipt).unwrap();
        assert_eq!(response(&ack), Ok(receipt));
        assert_eq!(ack.len(), 29);
        assert!(request(&ack).is_err());
        for mut bytes in [upload, delivered, ack] {
            for cut in 0..bytes.len() {
                assert!(request(&bytes[..cut]).is_err());
                assert!(response(&bytes[..cut]).is_err());
            }
            bytes.push(0);
            assert!(request(&bytes).is_err());
            assert!(response(&bytes).is_err());
        }
        assert!(reply(&Reply::Stop(Stop::Access)).is_none());
    }

    #[test]
    fn malformed_fields_are_rejected_before_handing_any_entry_to_sync() {
        let edit = item(48, false);
        let original = push(&edit).unwrap();
        let replace = |pos: usize, value: &[u8]| {
            let mut bytes = original.clone();
            bytes[pos..pos + value.len()].copy_from_slice(value);
            request(&bytes)
        };
        assert_eq!(replace(2, &[0, 2]), Err(Stop::Unsupported));
        assert_eq!(replace(4, &[4]), Err(Stop::Invalid));
        assert_eq!(replace(5, &[0, 2]), Err(Stop::Unsupported));
        for start in [7, 23, 39, 55, 79] {
            assert_eq!(replace(start, &[0; 16]), Err(Stop::Invalid));
        }
        assert_eq!(replace(71, &[0; 8]), Err(Stop::Invalid));
        assert_eq!(replace(71, &[255; 8]), Err(Stop::Invalid));
        assert_eq!(replace(95, &[255; 4]), Err(Stop::Invalid));
        assert_eq!(replace(99, &[255; 4]), Err(Stop::Invalid));
        assert_eq!(request(&vec![0; MAX_FRAME + 1]), Err(Stop::Invalid));
        let short = push(&item(41, false)).unwrap();
        assert!(request(&short).is_err());
        let mut bad = edit;
        bad.sealed.push('=');
        assert!(push(&bad).is_none());
    }
}
