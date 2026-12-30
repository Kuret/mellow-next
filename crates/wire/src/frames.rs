//! Optional, transient sidebar timing messages. A frame report is never
//! evidence of a commit, membership, an upload receipt, or a safe checkpoint.
use super::{Id, Seq};
use serde::{Deserialize, Serialize};
use std::time::Duration;

pub const VERSION: u16 = 1;
pub const COUNTS: u16 = 1;
pub const LIFETIME: Duration = Duration::from_secs(120);

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum Request {
    Start(Id),
    /// Request the number of participating viewers at each local commit.
    StartCounted(Id),
    Stop,
    Frame {
        run: Id,
        seq: Seq,
    },
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum Reply {
    Started(Id),
    Viewers { run: Id, seq: Seq, count: u32 },
    Frame { run: Id, seq: Seq, viewer: Id },
}
