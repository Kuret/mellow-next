//! Additional transport keys for personal profiles. The browser's original
//! account key, protected Space keys and encrypted local journal never rotate
//! through this interface. The old log remains readable by a new trusted device.
mod account;
mod envelope;
mod handoff;
mod location;
mod management;
mod recovery;
pub(crate) use account::Account;
pub(crate) use location::Redirect;
pub use management::{DeviceError, DeviceList, LinkedDevice};
#[cfg(all(feature = "restore", target_os = "linux"))]
pub(crate) use recovery::offline;
pub use recovery::{Backup, Recovering};

use crate::{Key, link::Error};
use mellow_wire::{
    Id,
    devices::{GENERATIONS, Revision},
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use zeroize::ZeroizeOnDrop;

#[derive(Clone, Serialize, Deserialize, PartialEq, Eq, ZeroizeOnDrop)]
struct Generation(#[zeroize(skip)] Id, String);

/// Store only inside the client journal or a sealed handoff.
#[derive(Clone, Default, Serialize, Deserialize, PartialEq, Eq, ZeroizeOnDrop)]
pub struct KeyHistory(Vec<Generation>);

impl KeyHistory {
    pub fn revision(&self) -> Revision {
        self.0
            .last()
            .map(|g| Revision {
                number: self.0.len() as u32,
                id: g.0,
            })
            .unwrap_or_default()
    }

    pub(crate) fn check(&self) -> Result<(), Error> {
        if self.0.len() > GENERATIONS {
            return Err(Error::Invalid);
        }
        let mut ids = BTreeSet::new();
        for entry in &self.0 {
            if entry.0.is_nil() || !ids.insert(entry.0) || Key::decode(&entry.1).is_err() {
                return Err(Error::Invalid);
            }
        }
        Ok(())
    }
}
