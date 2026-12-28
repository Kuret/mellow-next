//! Slot 41 used to hold just the address from the OS-wrapped device file.
//! Keep that shape until a change is approved. A changed address has to
//! trace back to the same file. Older builds cannot read the new shape.
use super::Account;
use crate::{Client, Profile, Replica};
use anyhow::{Result, ensure};
use mellow_wire::link::{Credential, Transport};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

const PERSONAL: u32 = 41;

#[derive(Clone, Serialize, Deserialize)]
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

    pub(super) fn load(db: &Replica, profile: &Profile) -> Result<Self> {
        if let Some(saved) = db.read_local::<Option<Self>>(PERSONAL)? {
            ensure!(
                saved.matches(&profile.endpoint),
                "The personal relay changed."
            );
            Ok(saved)
        } else {
            let first = Self::Original(profile.endpoint.clone());
            db.write_local(PERSONAL, &first)?;
            Ok(first)
        }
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
