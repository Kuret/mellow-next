use super::{Account, KeyHistory, handoff::recipient};
use crate::{
    Binding, Client,
    link::{self, Platform},
};
use age::pq::Recipient;
use mellow_wire::{Id, MAX_FRAME, devices::*};
use std::sync::Arc;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeviceError {
    Offline,
    Closed,
    Changed,
    MissingCard,
    Invalid,
    Full,
    Storage,
    Reserved,
    RecoveryClosed,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LinkedDevice {
    pub id: Id,
    pub issuer: Option<Id>,
    pub here: bool,
    pub platform: Option<Platform>,
    pub revoked: bool,
}

#[derive(Debug)]
pub struct DeviceList {
    pub revision: Revision,
    pub devices: Vec<LinkedDevice>,
}

type Result<T> = std::result::Result<T, DeviceError>;

impl Account {
    pub(super) async fn request(&self, action: Action) -> Result<Reply> {
        self.request_at(&self.endpoint(), action).await
    }

    pub(super) async fn request_at(&self, endpoint: &str, action: Action) -> Result<Reply> {
        let request = Request {
            version: VERSION,
            account: self.auth.binding.stream,
            action,
        };
        match link::remote::exchange(
            endpoint,
            "/v1/devices",
            &self.auth.token,
            &request,
            MAX_FRAME,
        )
        .await
        {
            Err(link::Error::Offline) => Err(DeviceError::Offline),
            Err(link::Error::Closed) | Ok(Reply::Denied) => Err(DeviceError::Closed),
            Err(_) => Err(DeviceError::Invalid),
            Ok(Reply::Changed) => Err(DeviceError::Changed),
            Ok(reply) => Ok(reply),
        }
    }

    /// The account and its Spaces can all observe a key change at once.
    /// Fetch it only once and authenticate its full prefix before use.
    pub(crate) async fn refresh_after(&self, known: Revision) -> Result<Revision> {
        let _fetch = self.refresh.lock().await;
        let current = self.history().revision();
        if current.number > known.number {
            return Ok(current);
        }
        let Reply::Current(Some(package)) = self.request(Action::Fetch).await? else {
            return Err(DeviceError::Invalid);
        };
        if package.revision.number <= current.number {
            return Err(DeviceError::Invalid);
        }
        let history = self
            .installation
            .receive(&self.key, self.auth.binding.stream, &package)
            .map_err(|_| DeviceError::Invalid)?;
        self.install(history)
    }

    pub(super) async fn read(&self) -> Result<(DeviceList, Vec<Option<Recipient>>)> {
        let Reply::Devices(roster) = self.request(Action::List).await? else {
            return Err(DeviceError::Invalid);
        };
        let current = self.history().revision();
        if !roster.revision.valid() || !(1..=LIMIT).contains(&roster.members.len()) {
            return Err(DeviceError::Invalid);
        }
        if roster.revision.number > current.number {
            self.refresh_after(current).await?;
        }
        if roster.revision != self.history().revision() {
            return Err(DeviceError::Changed);
        }
        self.check_members(roster)
    }

    pub(super) fn check_members(
        &self,
        roster: Roster,
    ) -> Result<(DeviceList, Vec<Option<Recipient>>)> {
        if !roster.revision.valid() || !(1..=LIMIT).contains(&roster.members.len()) {
            return Err(DeviceError::Invalid);
        }
        let me = self.auth.binding;
        let mut keys = vec![];
        let mut devices: Vec<LinkedDevice> = vec![];
        for peer in roster.members {
            let here = peer.device == me.device;
            if peer.device.is_nil()
                || devices.iter().any(|d| d.id == peer.device)
                || here && (peer.revoked || peer.card.as_ref().is_some_and(|s| s != self.card()))
            {
                return Err(DeviceError::Invalid);
            }
            let binding = Binding {
                device: peer.device,
                stream: me.stream,
            };
            let (platform, to) = match peer.card {
                None => (None, None),
                Some(data) => {
                    let (os, key) =
                        recipient(&self.key, binding, &data).map_err(|_| DeviceError::Invalid)?;
                    if keys.iter().flatten().any(|k| k == &key) {
                        return Err(DeviceError::Invalid);
                    }
                    (Some(os), Some(key))
                }
            };
            keys.push(to);
            devices.push(LinkedDevice {
                id: peer.device,
                issuer: peer.issuer,
                here,
                platform,
                revoked: peer.revoked,
            });
        }
        if !devices.iter().any(|d| d.here) {
            return Err(DeviceError::Invalid);
        }
        Ok((
            DeviceList {
                revision: roster.revision,
                devices,
            },
            keys,
        ))
    }

    async fn remove(&self, target: Id, seen: Revision) -> Result<Revision> {
        if target == self.auth.binding.device || target.is_nil() {
            return Err(DeviceError::Invalid);
        }
        let (list, keys) = self.read().await?;
        let current = self.history();
        if seen != list.revision
            || current.revision() != seen
            || !list.devices.iter().any(|d| d.id == target)
        {
            return Err(DeviceError::Changed);
        }
        let mut recipients = vec![];
        let mut remaining = vec![];
        for (device, key) in list.devices.into_iter().zip(keys) {
            // The operator may have already disabled a stolen credential.
            if device.id != target && !device.revoked {
                remaining.push(device.id);
                recipients.push(key.ok_or(DeviceError::MissingCard)?);
            }
        }
        let next = current.next().map_err(|_| DeviceError::Full)?;
        let package = next
            .package(&self.key, self.auth.binding.stream, &recipients)
            .map_err(|_| DeviceError::Invalid)?;
        let request = Removal {
            target,
            expected: seen,
            remaining,
            package,
        };
        match self.request(Action::Remove(request)).await? {
            Reply::Removed(revision) if next.revision() == revision => self.install(next),
            _ => Err(DeviceError::Invalid),
        }
    }
}

impl Client {
    pub(super) fn manage(&self) -> Result<&Arc<Account>> {
        if self.shared.parent.is_some() || self.snapshot().model.is_none() {
            return Err(DeviceError::Closed);
        }
        if !self.network_enabled() {
            return Err(DeviceError::Offline);
        }
        self.shared.account.get().ok_or(DeviceError::Closed)
    }

    pub async fn devices(&self) -> Result<DeviceList> {
        self.manage()?.read().await.map(|p| p.0)
    }

    pub async fn remove_device(&self, target: Id, seen: Revision) -> Result<Revision> {
        self.manage()?.remove(target, seen).await
    }

    pub async fn approval_keys(&self) -> Result<Arc<KeyHistory>> {
        let account = self.manage()?;
        account.read().await?;
        Ok(account.history())
    }
}
