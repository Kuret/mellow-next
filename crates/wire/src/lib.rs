//! Wire protocol and transport identities. The relay has no dependency on the browser model or its keys.
pub mod checkpoint;
pub mod compact;
pub mod devices;
pub mod direct;
pub mod frames;
pub mod link;
pub mod recovery;
#[cfg(all(feature = "local-stages", target_os = "linux"))]
pub mod stages;
#[cfg(not(all(feature = "local-stages", target_os = "linux")))]
pub mod stages {
    #[inline]
    pub fn saved(_: super::Id) {}
    #[inline]
    pub fn relayed(_: super::Id) {}
    #[inline]
    pub fn applied(_: &[super::Entry], _: super::Seq) {}
}
use serde::{Deserialize, Serialize};
pub use uuid::Uuid as Id;

pub const VERSION: u16 = 1;
pub const MAX_FRAME: usize = 96 * 1024;
pub const MAX_PAYLOAD: usize = 64 * 1024;
pub type Seq = u64;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Stream {
    pub server: Id,
    pub scope: Id,
    pub epoch: Id,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Header {
    pub version: u16,
    pub stream: Stream,
    pub author: Id,
    pub counter: u64,
    pub op: Id,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Envelope {
    pub header: Header,
    pub sealed: String,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Entry {
    pub seq: Seq,
    pub envelope: Envelope,
}

/// Last stored position for another stream belonging to this device.
/// These fields are already visible to the relay on every edit.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Position {
    pub scope: Id,
    pub epoch: Id,
    pub seq: Seq,
    pub op: Id,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum Request {
    Follow {
        version: u16,
        stream: Stream,
        cursor: Seq,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        positions: Vec<Position>,
        /// The client can read this compact format from the first replay
        /// entry. Only the first watermark can enable compact uploads.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        compact: Option<u16>,
    },
    /// Independently sequenced encrypted stream. The device must be a
    /// member of the parent at the exact epoch it originally joined.
    FollowSpace {
        version: u16,
        parent: Stream,
        stream: Stream,
        cursor: Seq,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        positions: Vec<Position>,
        /// The client can read this compact format from the first replay
        /// entry. Only the first watermark can enable compact uploads.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        compact: Option<u16>,
        create: bool,
    },
    /// Register the local recipient on the account before following any
    /// linked stream. The original form stays available on test relays.
    FollowLinked {
        version: u16,
        parent: Option<Stream>,
        stream: Stream,
        cursor: Seq,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        positions: Vec<Position>,
        /// The client can read this compact format from the first replay
        /// entry. Only the first watermark can enable compact uploads.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        compact: Option<u16>,
        create: bool,
        card: String,
        revision: devices::Revision,
        /// Old clients omit this field and must only get regular replay.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        checkpoint: Option<u16>,
    },
    /// Only in response to a checkpoint offer, before the first watermark.
    Resume {
        cursor: Seq,
    },
    Push(Envelope),
    Ping,
    Frames(frames::Request),
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum Reply {
    Checkpoint {
        stream: Stream,
        version: u16,
    },
    Watermark {
        stream: Stream,
        head: Seq,
        /// Present on the first reply of a personal relay that accepts
        /// checkpoints. Zero means no checkpoint is currently stored.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        checkpoint: Option<Seq>,
        /// The first watermark can advertise frame checks without requiring
        /// older clients to understand any new reply variants.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        frames: Option<u16>,
        /// An older client can still start a check without receiving counts.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        frame_counts: Option<u16>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        compact: Option<u16>,
    },
    Frames(frames::Reply),
    Entry(Entry),
    Receipt {
        op: Id,
        seq: Seq,
    },
    Stop(Stop),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum Stop {
    Access,
    WrongStream,
    Rollback,
    Unsupported,
    Invalid,
    Expired,
    /// Refresh the private key package before following again.
    Rekey,
}
