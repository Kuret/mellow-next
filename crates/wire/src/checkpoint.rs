//! Hints for a personal client. A separate connection carries the
//! ciphertext. It must never hold the live edit socket behind a large frame.
use super::{Envelope, Id, Seq, Stream, devices::Revision};
use serde::{Deserialize, Serialize};

pub const VERSION: u16 = 1;
/// Handshake capability only. The published point and its seal stay v1.
/// A peer requesting v2 must also receive its exact last journal entry.
pub const RESUME: u16 = 2;
pub const PATH: &str = "/v1/checkpoint";
pub const INTERVAL: Seq = 512;
pub const CHUNK: usize = 64 * 1024;
pub const MAX_BYTES: usize = 8 * 1024 * 1024;

/// All fields also belong to the authenticated context inside the client.
/// The server can check the public anchor but has no browser code or key.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Point {
    pub version: u16,
    pub stream: Stream,
    pub seq: Seq,
    pub op: Id,
    pub author: Id,
    pub revision: Revision,
}

impl Point {
    pub fn valid(self) -> bool {
        self.version == VERSION
            && (INTERVAL..=i64::MAX as u64).contains(&self.seq)
            && !self.stream.server.is_nil()
            && !self.stream.scope.is_nil()
            && !self.stream.epoch.is_nil()
            && !self.op.is_nil()
            && !self.author.is_nil()
            && self.revision.valid()
    }

    pub fn matches(self, tip: &Envelope) -> bool {
        self.valid()
            && tip.header.stream == self.stream
            && tip.header.version == super::VERSION
            && tip.header.op == self.op
            && !tip.header.author.is_nil()
            && tip.header.counter > 0
    }
}

pub fn valid_length(bytes: u32) -> bool {
    (54..=MAX_BYTES).contains(&(bytes as usize))
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub enum Request {
    Load {
        version: u16,
        stream: Stream,
        revision: Revision,
    },
    Resume {
        version: u16,
        stream: Stream,
        revision: Revision,
        after: Seq,
    },
    Publish {
        point: Point,
        bytes: u32,
    },
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub enum Reply {
    /// Continue with normal replay. The full log remains authoritative.
    Replay,
    /// A v2 transfer starts with a separate frame for the overlap so that
    /// two maximum-sized envelopes never have to fit in one message.
    Overlap(Box<super::Entry>),
    /// The next frames are exactly `bytes` binary bytes in chunks.
    Found {
        point: Point,
        bytes: u32,
        tip: Box<Envelope>,
    },
    Send,
    Stored,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Header;

    #[test]
    fn bounded_offers_match_only_the_expected_stream_and_tip() {
        let stream = Stream {
            server: Id::new_v4(),
            scope: Id::new_v4(),
            epoch: Id::new_v4(),
        };
        let mut point = Point {
            version: VERSION,
            stream,
            seq: INTERVAL,
            op: Id::new_v4(),
            author: Id::new_v4(),
            revision: Revision::default(),
        };
        let mut tip = Envelope {
            header: Header {
                version: crate::VERSION,
                author: Id::new_v4(),
                stream,
                op: point.op,
                counter: 1,
            },
            sealed: String::new(),
        };
        assert!(point.matches(&tip));
        point.seq -= 1;
        assert!(!point.matches(&tip));
        point.seq += 1;
        tip.header.op = Id::new_v4();
        assert!(!point.matches(&tip));
        tip.header.op = point.op;
        tip.header.stream.epoch = Id::new_v4();
        assert!(!point.matches(&tip));
        assert!(valid_length(MAX_BYTES as u32));
        assert!(!valid_length(0));
        assert!(!valid_length(MAX_BYTES as u32 + 1));
    }
}
