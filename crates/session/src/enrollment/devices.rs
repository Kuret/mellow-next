use super::{Id, LabError, Result, Session};
use mellow_sync::{devices::LinkedDevice, link::Platform};
use mellow_wire::devices::Revision;

#[derive(Clone, Debug, uniffi::Record)]
pub struct SyncDevice {
    pub id: String,
    pub title: String,
    pub detail: String,
    pub current: bool,
    pub recovery: bool,
    pub confirmation: String,
    pub revision: String,
}

fn short(id: Id) -> String {
    id.simple().to_string()[..8].to_ascii_uppercase()
}

impl SyncDevice {
    fn new(peer: LinkedDevice, revision: Revision) -> Result<Self> {
        let kind = match peer.platform {
            Some(Platform::Android) => "Android",
            Some(Platform::Ios) => "iPhone or iPad",
            Some(Platform::Windows) => "Windows",
            Some(Platform::Linux) => "Linux",
            Some(Platform::Mac) => "Mac",
            Some(Platform::Recovery) => "Recovery code",
            _ => "Device",
        };
        let title = format!("{kind} · {}", short(peer.id));
        let detail = if peer.here {
            "This device".into()
        } else if peer.revoked {
            "Access revoked · Remove to change keys".into()
        } else if peer.platform == Some(Platform::Recovery) {
            "For one-time recovery".into()
        } else if peer.platform.is_none() {
            "Waiting to connect".into()
        } else if let Some(issuer) = peer.issuer {
            format!("Linked by {}", short(issuer))
        } else {
            "Started personal sync".into()
        };
        Ok(Self {
            id: peer.id.to_string(),
            title,
            detail,
            current: peer.here,
            recovery: peer.platform == Some(Platform::Recovery),
            confirmation: if peer.here {
                String::new()
            } else if peer.platform == Some(Platform::Recovery) {
                "You won’t be able to use this code again. Pending link codes will expire.".into()
            } else {
                "The removed device will lose access to future changes. Anything already saved on it stays there. Pending link codes will expire.".into()
            },
            revision: serde_json::to_string(&revision).map_err(|_| LabError::DeviceInvalid)?,
        })
    }
}

impl Session {
    fn check_management(&self) -> Result<()> {
        if !self.paired || self.eligibility()?.is_none() {
            return Err(LabError::DeviceAccess);
        }
        Ok(())
    }
}

#[uniffi::export]
impl Session {
    /// Network operation. No cards, keys or bearer credentials cross the FFI.
    pub fn linked_devices(&self) -> Result<Vec<SyncDevice>> {
        let _guard = self.enrolling.try_lock().map_err(|_| LabError::LinkBusy)?;
        self.check_management()?;
        let mut list = self._runtime.block_on(self.client.devices())?;
        self.check_management()?;
        list.devices.sort_by_key(|d| (!d.here, !d.revoked, d.id));
        list.devices
            .into_iter()
            .map(|d| SyncDevice::new(d, list.revision))
            .collect()
    }

    /// The caller confirms the chosen row. The relay rechecks the full
    /// membership and commits the removal with a fresh delivery key.
    pub fn remove_linked_device(&self, device: SyncDevice) -> Result<()> {
        let _guard = self.enrolling.try_lock().map_err(|_| LabError::LinkBusy)?;
        self.check_management()?;
        let id: Id = device.id.parse().map_err(|_| LabError::DeviceInvalid)?;
        if id == self.files.binding.device || device.current {
            return Err(LabError::DeviceChanged);
        }
        let known: Revision =
            serde_json::from_str(&device.revision).map_err(|_| LabError::DeviceInvalid)?;
        self._runtime
            .block_on(self.client.remove_device(id, known))?;
        // All pending approvals expired in the same commit, including ours.
        // Locking during the round-trip can postpone local cleanup to Cancel.
        if let Ok(Some(pending)) = self.enrollment()
            && !matches!(pending.role,super::Role::Backup(kit) if kit.slot()!=id)
        {
            let _ = self.clear_link();
        }
        Ok(())
    }
}
