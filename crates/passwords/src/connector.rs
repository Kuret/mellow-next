//! Synchronous, single-account worker. The owner supervises the process,
//! including cancellation and deadlines while a pipe or SDK call is blocked.
use serde::{Deserialize, Serialize};
use std::fmt;
use zeroize::Zeroizing;

pub const PROTOCOL: &str = "MellowNext-Passwords-v1";
pub const HELPER_VERSION: &str = "1";
pub const SDK_VERSION: &str = "v0.5.0";

#[derive(Clone, Copy, PartialEq, Eq, Debug, Deserialize, thiserror::Error)]
#[serde(rename_all = "snake_case")]
#[error("{self:?}")]
pub enum Error {
    #[serde(skip)]
    Io,
    #[serde(skip)]
    Protocol,
    #[serde(skip)]
    Busy,
    Unavailable,
    Denied,
    Locked,
    Stale,
    Invalid,
    UnknownOutcome,
    Timeout,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    Username,
    Password,
    Otp,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Behavior {
    Anywhere,
    Exact,
    Never,
}

// Do not include origins, display text, selectors or identifiers in diagnostics.
macro_rules! record {
    ($(#[$attr:meta])* $name:ident { $($field:ident: $ty:ty),+ $(,)? }) => {
        #[derive(Clone, PartialEq, Eq)]
        $(#[$attr])*
        pub struct $name { $(pub $field: $ty),+ }
        impl fmt::Debug for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.debug_struct(stringify!($name)).finish_non_exhaustive()
            }
        }
    };
}

record! { #[derive(Serialize)] Destination { origin: String, domain: Option<String> } }
record! { #[derive(Deserialize)] #[serde(deny_unknown_fields)] Site { origin: String, behavior: Behavior } }
record! { #[derive(Deserialize)] #[serde(deny_unknown_fields)] Vault { id: String, label: String } }
record! { Load { vaults: Vec<Vault>, partial: bool } }
record! { #[derive(Hash, Serialize, Deserialize)] #[serde(deny_unknown_fields)] ItemRef {
    vault: String, item: String, snapshot: u64,
} }
record! { #[derive(Deserialize)] #[serde(deny_unknown_fields)] Page {
    items: Vec<Candidate>, next: Option<u64>,
} }
record! { #[derive(Deserialize)] #[serde(deny_unknown_fields)] Candidate {
    reference: ItemRef, title: String, vault_label: String, sites: Vec<Site>,
} }

pub struct Secret(Zeroizing<Vec<u8>>);

impl Secret {
    pub fn new(bytes: Vec<u8>) -> Result<Self, Error> {
        let bytes = Zeroizing::new(bytes);
        if bytes.is_empty()
            || bytes.len() > 4096
            || bytes.contains(&0)
            || std::str::from_utf8(&bytes).is_err()
        {
            return Err(Error::Invalid);
        }
        Ok(Self(bytes))
    }

    pub fn expose(&self) -> &[u8] {
        &self.0
    }
}

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Secret([redacted])")
    }
}

mod client;
mod wire;
pub use client::Client;

#[cfg(test)]
mod tests;
