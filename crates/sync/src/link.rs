//! Local-only transfer between two browsers. The encrypted device journal
//! checkpoints each step before the next network operation. Only types in
//! mellow_wire::link can cross the network.
mod recipient;
pub(crate) mod remote;
mod trusted;

use crate::{Binding, Key, Profile};
use mellow_wire::{
    Id,
    link::{Candidate, LinkCode, VERSION, credential_digest},
};
pub use recipient::{JoinStage, Joining};
use serde::{Deserialize, Serialize};
pub use trusted::{InviteStage, Inviting};
use zeroize::ZeroizeOnDrop;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    Invalid,
    Busy,
    Closed,
    Offline,
    Mismatch,
    Changed,
}

pub type Result<T> = std::result::Result<T, Error>;

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub enum Platform {
    Android,
    Ios,
    Linux,
    Mac,
    Windows,
    Other,
    Recovery,
}

impl Platform {
    pub(crate) fn current() -> Self {
        match std::env::consts::OS {
            "android" => Self::Android,
            "ios" => Self::Ios,
            "linux" => Self::Linux,
            "macos" => Self::Mac,
            "windows" => Self::Windows,
            _ => Self::Other,
        }
    }
}

#[derive(Serialize, Deserialize, ZeroizeOnDrop)]
#[serde(deny_unknown_fields)]
struct Check {
    digits: String,
    #[zeroize(skip)]
    platform: Platform,
}

#[derive(Serialize, Deserialize, ZeroizeOnDrop)]
#[serde(deny_unknown_fields)]
struct Grant {
    digits: String,
    vault: String,
    #[serde(default)]
    #[zeroize(skip)]
    history: crate::devices::KeyHistory,
}

fn transfer_key(code: &LinkCode) -> Result<Key> {
    Key::decode(code.transfer_key().ok_or(Error::Invalid)?).map_err(|_| Error::Invalid)
}

fn context<'a>(code: &'a LinkCode, applicant: &Candidate) -> impl Serialize + use<'a> {
    (
        VERSION,
        &code.endpoint,
        code.ticket(),
        applicant.device,
        applicant.credential,
    )
}

fn read_check(code: &LinkCode, candidate: &Candidate) -> Result<Check> {
    let details: Check = transfer_key(code)?
        .open(("link-request", context(code, candidate)), &candidate.proof)
        .map_err(|_| Error::Invalid)?;
    if details.digits.len() != 8 || !details.digits.bytes().all(|d| d.is_ascii_digit()) {
        return Err(Error::Invalid);
    }
    Ok(details)
}

fn binding(code: &LinkCode, device: Id) -> Binding {
    Binding {
        stream: code.stream,
        device,
    }
}

/// Inspect a pasted code without touching DNS, the relay or the clipboard.
pub fn preview(raw: &str) -> Result<(String, bool)> {
    let code = LinkCode::parse(raw).ok_or(Error::Invalid)?;
    let first = code.transfer_key().is_none();
    Ok((code.endpoint, first))
}
#[cfg(test)]
mod tests;
