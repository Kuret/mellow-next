mod continuity;
mod crypto;
pub mod devices;
pub mod link;
mod records;
pub mod recovery;
mod replica;
#[cfg(all(feature = "restore", target_os = "linux"))]
pub mod restore;
pub use crypto::Key;
pub use replica::{Binding, LostEdit, Replica};
mod client;
mod frames;
mod health;
pub use frames::{FrameCheck, FrameHistory, FrameReading, FrameSample};
pub use health::{Health, Interruption};
mod transport;
pub use client::{Client, Connection, Profile, Snapshot};
pub use transport::{join_trial, validate_endpoint};
