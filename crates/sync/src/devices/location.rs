//! Slot 41 used to hold just the address from the OS-wrapped device file.
//! Keep that shape until a change is approved. A changed address has to
//! trace back to the same file. Older builds cannot read the new shape.
use super::{Account, DeviceError};
use crate::{Client, Profile, Replica};
use anyhow::{Result, ensure};
use mellow_wire::{
    Stream,
    devices::{Action, Reply},
    link::{Credential, LinkCode, ServerChange, Transport},
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

const PERSONAL: u32 = 41;

#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(untagged, deny_unknown_fields)]
pub(super) enum Location {
    Original(String),
    Changed {
        origin: String,
        endpoint: String,
        retired: Vec<Credential>,
    },
}

impl Location {
    fn endpoint(&self) -> &str {
        match self {
            Self::Original(address) => address,
            Self::Changed { endpoint, .. } => endpoint,
        }
    }

    fn matches(&self, source: &str) -> bool {
        match self {
            Self::Original(address) => address == source,
            Self::Changed {
                origin,
                endpoint,
                retired,
            } => {
                let (Some(Transport::Direct(first)), Some(Transport::Direct(current))) =
                    (Transport::parse(origin), Transport::parse(endpoint))
                else {
                    return false;
                };
                origin == source
                    && retired.first() == Some(&first)
                    && !retired.contains(&current)
                    && !retired.contains(&[0; 32])
                    && retired.iter().collect::<BTreeSet<_>>().len() == retired.len()
            }
        }
    }

    fn next(&self, stream: Stream, change: &ServerChange) -> Option<(Credential, Self)> {
        let endpoint = change.destination(stream, self.endpoint())?.to_owned();
        let Transport::Direct(previous) = Transport::parse(self.endpoint())? else {
            return None;
        };
        let (origin, mut retired) = match self {
            Self::Original(address) => (address, Vec::new()),
            Self::Changed {
                origin, retired, ..
            } => (origin, retired.clone()),
        };
        retired.push(previous);
        let next = Self::Changed {
            origin: origin.clone(),
            endpoint,
            retired,
        };
        next.matches(origin).then_some((previous, next))
    }

    pub(super) fn load(db: &Replica, profile: &Profile) -> Result<Self> {
        if let Some(saved) = db.read_local::<Option<Self>>(PERSONAL)? {
            ensure!(
                saved.matches(&profile.endpoint),
                "The saved relay address does not match this profile."
            );
            Ok(saved)
        } else {
            let first = Self::Original(profile.endpoint.clone());
            db.write_local(PERSONAL, &first)?;
            Ok(first)
        }
    }
}

/// An interrupted enrollment must keep its original ticket and associated
/// data intact. Only the owner-confirmed network address may change.
#[derive(Default, Serialize, Deserialize)]
pub(crate) struct Redirect(Option<Location>);

impl Redirect {
    pub fn address<'a>(&'a self, code: &'a LinkCode) -> Option<&'a str> {
        match &self.0 {
            None => Some(&code.endpoint),
            Some(route) if route.matches(&code.endpoint) => Some(route.endpoint()),
            Some(_) => None,
        }
    }

    fn next(&self, code: &LinkCode, change: &ServerChange) -> Option<Location> {
        self.address(code)?;
        let route = self
            .0
            .clone()
            .unwrap_or_else(|| Location::Original(code.endpoint.clone()));
        Some(route.next(code.stream, change)?.1)
    }

    pub fn destination(&self, code: &LinkCode, change: &ServerChange) -> Option<String> {
        Some(self.next(code, change)?.endpoint().to_owned())
    }

    pub fn accept(&mut self, code: &LinkCode, change: &ServerChange) -> Option<()> {
        self.0 = Some(self.next(code, change)?);
        Some(())
    }
}

impl Account {
    pub(crate) fn endpoint(&self) -> String {
        self.location.read().unwrap().endpoint().to_owned()
    }
}

impl Client {
    /// Ordinary profile files can also describe a disposable trial.
    pub fn has_personal_binding(&self) -> Result<bool> {
        Ok(self.read_local::<Option<Location>>(PERSONAL)?.is_some())
    }

    pub fn personal_endpoint(&self) -> Option<String> {
        if self.shared.parent.is_some() {
            return None;
        }
        self.shared.account.get().map(|account| account.endpoint())
    }

    /// Local inspection only. A change code is public and does not by
    /// itself authorize a connection or provide a new device credential.
    pub fn server_destination(&self, change: &ServerChange) -> Option<String> {
        if !self.is_personal_root() || self.snapshot().model.is_none() {
            return None;
        }
        let account = self.shared.account.get()?;
        let location = account.location.read().ok()?;
        let (_, next) = location.next(account.auth.binding.stream, change)?;
        Some(next.endpoint().to_owned())
    }

    /// The owner must first match the address and server ID with the
    /// operator's trusted display. Never call this on receipt of a code.
    pub async fn confirm_server(&self, change: &ServerChange) -> Result<(), DeviceError> {
        let account = self.manage()?;
        let previous = account
            .location
            .read()
            .map_err(|_| DeviceError::Storage)?
            .clone();
        let (pin, next) = previous
            .next(account.auth.binding.stream, change)
            .ok_or(DeviceError::Invalid)?;
        let continuity = self.shared.continuity();
        let change = continuity.begin_switch().ok_or(DeviceError::Changed)?;
        let _connections = continuity.connections.write().await;
        let _admin = account.refresh.lock().await;
        self.manage()?;
        let check = Action::CheckServer {
            previous: pin,
            positions: continuity.positions(),
        };
        let Reply::Devices(roster) = account.request_at(next.endpoint(), check).await? else {
            return Err(DeviceError::Invalid);
        };
        let revision = roster.revision;
        account.check_members(roster)?;
        let current = account.history();
        if revision != current.revision() {
            if revision.number <= current.revision().number {
                return Err(DeviceError::Changed);
            }
            // A device can miss a removal at the same time as a key
            // change. Verify the key history without installing it. Normal
            // replay fetches it again after the new address is durable.
            let Reply::Current(Some(package)) =
                account.request_at(next.endpoint(), Action::Fetch).await?
            else {
                return Err(DeviceError::Invalid);
            };
            let history = account
                .installation
                .receive(&account.key, account.auth.binding.stream, &package)
                .map_err(|_| DeviceError::Invalid)?;
            if history.revision() != revision || !history.extends(&current) {
                return Err(DeviceError::Changed);
            }
        }
        self.manage()?;
        let db = self.shared.db.lock().map_err(|_| DeviceError::Storage)?;
        let mut active = account.location.write().map_err(|_| DeviceError::Storage)?;
        if *active != previous
            || db
                .read_local::<Option<Location>>(PERSONAL)
                .map_err(|_| DeviceError::Storage)?
                .as_ref()
                != Some(&previous)
        {
            return Err(DeviceError::Changed);
        }
        db.write_local(PERSONAL, &next)
            .map_err(|_| DeviceError::Storage)?;
        *active = next;
        change.confirmed();
        Ok(())
    }

    /// The original address and token in the OS-wrapped profile stay fixed.
    /// Always issue invitations for the last endpoint the owner confirmed.
    pub fn resolve_device_profile(&self, profile: &mut Profile) -> Result<()> {
        if let Some(account) = self.shared.account.get() {
            ensure!(
                self.shared.parent.is_none()
                    && account.auth.binding == profile.binding
                    && account.auth.endpoint == profile.endpoint
                    && account.auth.token == profile.token,
                "The device profile changed."
            );
            profile.endpoint = account.endpoint();
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn address(i: u8) -> String {
        Transport::direct_endpoint("localhost:8443", [i; 32]).unwrap()
    }
    #[test]
    fn only_a_complete_history_extends_the_device_file() {
        let start = address(1);
        let old_json = serde_json::to_string(&Some(&start)).unwrap();
        let initial: Location = serde_json::from_str(&old_json).unwrap();
        assert!(initial.matches(&start));
        assert_eq!(serde_json::to_string(&initial).unwrap(), old_json);
        assert!(!initial.matches(&address(2)));
        for (history, valid) in [
            (vec![1, 2], true),
            (vec![1], true),
            (vec![], false),
            (vec![2, 1], false),
            (vec![1, 0], false),
            (vec![1, 2, 2], false),
            (vec![1, 3], false),
        ] {
            let changed = Location::Changed {
                origin: start.clone(),
                endpoint: address(3),
                retired: history.into_iter().map(|n| [n; 32]).collect(),
            };
            let json = serde_json::to_string(&changed).unwrap();
            assert!(serde_json::from_str::<Option<String>>(&json).is_err());
            let saved: Location = serde_json::from_str(&json).unwrap();
            assert_eq!(saved.matches(&start), valid);
            assert!(!saved.matches(&address(4)));
        }
        let proxy = Location::Changed {
            origin: start.clone(),
            endpoint: "wss://server.test/v1/live".into(),
            retired: vec![[1; 32]],
        };
        assert!(!proxy.matches(&start));
    }
}
