//! Opt-in recovery of the ordinary vault. The permit only retrieves the
//! encrypted record. Consuming it requires the separate proof inside it.
use super::{
    Id,
    devices::{Package, Revision},
    link::{Credential, Ticket},
};
use serde::{Deserialize, Serialize};

pub const VERSION: u16 = 1;
pub const MAX_RECORD: usize = 48 * 1024;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Create {
    pub revision: Revision,
    pub slot: Id,
    pub permit: Credential,
    pub proof: Credential,
    pub card: String,
    pub body: String,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Request {
    pub version: u16,
    pub ticket: Ticket,
    pub action: Action,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub enum Action {
    Read,
    Claim {
        device: Id,
        credential: Credential,
        known: Revision,
    },
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub enum Reply {
    Sealed(String),
    NewKeys(Package),
    Active(Id),
    Denied,
}
