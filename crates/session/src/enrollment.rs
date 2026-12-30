//! Local checkpoints make a server response repeatable after an interruption.
//! Keep transfer secrets out of the synced model, clipboard history API and
//! plaintext profile files. Only an ordinary managed browser can enroll.
mod devices;
pub use devices::SyncDevice;
mod page;
mod qr;
mod recovery;
mod server;
use crate::{LabError, Session, profile::PAIRED, storage::Storage};
use mellow_sync::devices::{DeviceError, KeyHistory};
use mellow_sync::link::{self, InviteStage, Inviting, JoinStage, Joining};
use mellow_wire::Id;
pub use page::{DeviceLink, LinkStep};
use serde::{Deserialize, Serialize};
pub(super) use server::ServerPrompt;
use std::sync::Arc;
use zeroize::Zeroizing;

const PENDING: u32 = 40;

type Result<T> = std::result::Result<T, LabError>;

#[derive(Debug, Copy, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum LinkCommand {
    Review,
    Invite,
    Next,
    Approve,
    Cancel,
    Backup,
    ChangeServer,
    ConfirmServer,
}

#[derive(Serialize, Deserialize)]
enum Role {
    New(Joining),
    Trusted(Inviting),
    Backup(Box<mellow_sync::devices::Backup>),
    Recovering(Box<mellow_sync::devices::Recovering>),
}

#[derive(Serialize, Deserialize)]
struct Pending {
    id: Id,
    submitted: bool,
    role: Role,
}

impl From<link::Error> for LabError {
    fn from(error: link::Error) -> Self {
        match error {
            link::Error::Invalid => Self::LinkInvalid,
            link::Error::Busy => Self::LinkBusy,
            link::Error::Offline => Self::LinkOffline,
            link::Error::Closed => Self::LinkClosed,
            link::Error::Mismatch => Self::LinkMismatch,
            link::Error::Changed => Self::LinkChanged,
        }
    }
}

impl From<DeviceError> for LabError {
    fn from(error: DeviceError) -> Self {
        match error {
            DeviceError::Offline => Self::LinkOffline,
            DeviceError::Closed => Self::DeviceAccess,
            DeviceError::Changed => Self::DeviceChanged,
            DeviceError::MissingCard => Self::DeviceMissing,
            DeviceError::Invalid => Self::DeviceInvalid,
            DeviceError::Full => Self::DeviceFull,
            DeviceError::Reserved => Self::RecoveryExists,
            DeviceError::RecoveryClosed => Self::RecoveryClosed,
            DeviceError::Storage => Self::Save,
        }
    }
}

impl Session {
    pub(super) fn prepare_personal(
        &self,
        profile: &mellow_sync::Profile,
        grant: Option<&KeyHistory>,
    ) -> anyhow::Result<()> {
        if grant.is_none() && !self.client.has_personal_binding()? {
            return Ok(());
        }
        anyhow::ensure!(
            matches!(self.files.storage, Storage::Device(_)),
            "The saved relay address does not match this profile."
        );
        self.client.enable_personal(profile, grant)
    }

    fn eligibility(&self) -> Result<Option<String>> {
        if self.is_isolated() || self.client.snapshot().model.is_none() {
            return Err(LabError::Locked);
        }
        if !matches!(self.files.storage, Storage::Device(_)) {
            return Ok(None);
        }
        if self.paired {
            return Ok(self.client.personal_endpoint());
        }
        if self
            .files
            .directory
            .join(PAIRED)
            .try_exists()
            .map_err(|_| LabError::Save)?
        {
            return Ok(None);
        }
        Ok(Some(String::new()))
    }

    fn enrollment(&self) -> Result<Option<Pending>> {
        let pending: Option<Pending> = self
            .client
            .read_local(PENDING)
            .map_err(|_| LabError::Save)?;
        // A crash between switching the address and discarding an invalid
        // invitation must never make that old invitation available again.
        if let Some(Pending {
            role: Role::Trusted(offer),
            ..
        }) = &pending
            && self.client.personal_endpoint() != Some(offer.endpoint()?)
        {
            return Ok(None);
        }
        Ok(pending)
    }

    pub(super) fn has_pending_link(&self) -> Result<bool> {
        Ok(self.enrollment()?.is_some())
    }

    fn checkpoint_link(&self, pending: &Pending) -> Result<()> {
        self.client
            .replace_local(PENDING, &Some(pending))
            .map_err(|_| LabError::Save)
    }
    fn clear_link(&self) -> Result<()> {
        self.client
            .forget_local(PENDING..=PENDING)
            .map_err(|_| LabError::Save)
    }

    fn begin_link(&self, command: LinkCommand, value: &str) -> Result<Pending> {
        let role = match command {
            LinkCommand::Review if !self.paired => {
                match mellow_sync::devices::Recovering::review(value) {
                    Some(restore) => Role::Recovering(Box::new(restore)),
                    None => Role::New(Joining::new(value)?),
                }
            }
            LinkCommand::Backup if self.paired => {
                Role::Backup(Box::new(mellow_sync::devices::Backup::new(&self.client)?))
            }
            LinkCommand::Invite if self.paired => Role::Trusted(Inviting::new(
                &self.device_profile().map_err(|_| LabError::Profile)?,
            )?),
            _ => return Err(LabError::LinkChanged),
        };
        let pending = Pending {
            id: Id::new_v4(),
            submitted: false,
            role,
        };
        self.checkpoint_link(&pending)?;
        Ok(pending)
    }

    fn advance_link(
        &self,
        mut pending: Pending,
        command: LinkCommand,
        value: &str,
    ) -> Result<Option<Arc<Self>>> {
        if command == LinkCommand::Cancel && !pending.submitted {
            self.clear_link()?;
            return Ok(None);
        }
        if self.paired && matches!(pending.role, Role::Backup(_)) {
            return self.advance_backup(pending, command);
        }
        if !self.paired && matches!(pending.role, Role::Recovering(_)) {
            return self.advance_recovery(pending, command);
        }
        if self.paired && !self.client.network_enabled() {
            return Err(LabError::LinkOffline);
        }
        if !pending.submitted {
            pending.submitted = true;
            self.checkpoint_link(&pending)?;
        }
        match &mut pending.role {
            Role::Trusted(invite) if self.paired => {
                let profile = self.device_profile().map_err(|_| LabError::Profile)?;
                if self.client.snapshot().model.is_none() {
                    return Err(LabError::Locked);
                }
                match command {
                    LinkCommand::Invite | LinkCommand::Next => {
                        self._runtime.block_on(invite.advance(&profile))?
                    }
                    LinkCommand::Approve => {
                        let keys = self._runtime.block_on(self.client.approval_keys())?;
                        if self.client.snapshot().model.is_none() {
                            return Err(LabError::Locked);
                        }
                        self._runtime
                            .block_on(invite.approve_with_history(&profile, value, &keys))?
                    }
                    LinkCommand::Cancel => self._runtime.block_on(invite.cancel(&profile))?,
                    _ => return Err(LabError::LinkChanged),
                }
                if matches!(
                    invite.stage(),
                    InviteStage::Cancelled | InviteStage::Complete
                ) {
                    self.clear_link()?;
                } else {
                    self.checkpoint_link(&pending)?;
                }
                Ok(None)
            }
            Role::New(_) if !self.paired => self.advance_recipient(pending, command),
            _ => Err(LabError::LinkChanged),
        }
    }

    fn advance_recipient(
        &self,
        mut pending: Pending,
        command: LinkCommand,
    ) -> Result<Option<Arc<Self>>> {
        loop {
            let Role::New(joining) = &mut pending.role else {
                return Err(LabError::LinkChanged);
            };
            if self.client.snapshot().model.is_none() {
                return Err(LabError::Locked);
            }
            if joining.stage() == JoinStage::Complete {
                let profile = joining.finish()?;
                return self.finish_link(&profile, joining.history()?);
            }
            match command {
                LinkCommand::Next => self._runtime.block_on(joining.advance())?,
                LinkCommand::Cancel => self._runtime.block_on(joining.cancel())?,
                _ => return Err(LabError::LinkChanged),
            }
            let stage = joining.stage();
            if stage == JoinStage::Cancelled {
                self.clear_link()?;
                return Ok(None);
            }
            // In particular, sync the vault key to the local journal before
            // activating its new network credential. No user confirmation is
            // skipped when a lost reply simply repeats a completed step.
            self.checkpoint_link(&pending)?;
            if stage == JoinStage::Waiting {
                return Ok(None);
            }
        }
    }
}

#[uniffi::export]
impl Session {
    /// This inexpensive view deliberately contains neither an invitation
    /// code nor the verification digits. Fetch those only in a visible sheet.
    pub fn device_link(&self) -> Result<DeviceLink> {
        let Some(endpoint) = self.eligibility()? else {
            return Ok(DeviceLink::unavailable());
        };
        let mut prompt = self.enrolling.try_lock().map_err(|_| LabError::LinkBusy)?;
        let pending = self.enrollment()?;
        let source = server::source(self.paired, &endpoint, pending.as_ref())?;
        if let Some(active) = prompt.as_ref() {
            if active.matches(&source, pending.as_ref()) {
                return active.page();
            }
            *prompt = None;
        }
        let mut page = DeviceLink::state(self.paired, endpoint, pending)?;
        page.can_change_server = source.is_some();
        Ok(page)
    }

    pub fn device_link_text(&self, id: String) -> Result<String> {
        let prompt = self.enrolling.try_lock().map_err(|_| LabError::LinkBusy)?;
        if prompt.is_some() {
            return Err(LabError::LinkChanged);
        }
        self.eligibility()?.ok_or(LabError::LinkChanged)?;
        let pending = self
            .enrollment()?
            .filter(|p| p.id.to_string() == id)
            .ok_or(LabError::LinkChanged)?;
        match &pending.role {
            Role::Trusted(offer) if self.paired => offer.share(),
            Role::Backup(backup) if self.paired => backup.code(),
            Role::New(pair) if !self.paired => pair.digits(),
            _ => None,
        }
        .map(str::to_owned)
        .ok_or(LabError::LinkChanged)
    }

    /// Inspect a waiting link on a worker. Only the visible sheet may take
    /// the next step. A late reply cannot register a device or write keys.
    pub fn link_ready(&self, id: String, step: LinkStep) -> Result<bool> {
        let pending = {
            let prompt = self.enrolling.try_lock().map_err(|_| LabError::LinkBusy)?;
            if prompt.is_some() {
                return Err(LabError::LinkChanged);
            }
            self.eligibility()?.ok_or(LabError::LinkChanged)?;
            self.enrollment()?
                .filter(|p| p.submitted && p.id.to_string() == id)
                .ok_or(LabError::LinkChanged)?
        };
        // Release the enrollment lock before network IO so Cancel and
        // manual checks stay responsive. Advance only a private snapshot,
        // restricted to Inspect or Collect. Both reads are repeatable.
        let ready = match pending.role {
            Role::Trusted(mut invite) if self.paired => {
                let expected = match step {
                    LinkStep::Share => InviteStage::Waiting,
                    LinkStep::Sent => InviteStage::Approved,
                    _ => return Err(LabError::LinkChanged),
                };
                if invite.stage() != expected {
                    return Err(LabError::LinkChanged);
                }
                if !self.client.network_enabled() {
                    return Err(LabError::LinkOffline);
                }
                let profile = self.device_profile().map_err(|_| LabError::Profile)?;
                self._runtime.block_on(invite.advance(&profile))?;
                invite.stage() != expected
            }
            Role::New(mut joining)
                if !self.paired
                    && step == LinkStep::Verify
                    && joining.stage() == JoinStage::Waiting =>
            {
                self._runtime.block_on(joining.advance())?;
                joining.stage() == JoinStage::Activate
            }
            _ => return Err(LabError::LinkChanged),
        };
        if ready {
            let current = self.device_link()?;
            if current.id != id || current.step != step {
                return Err(LabError::LinkChanged);
            }
        }
        Ok(ready)
    }

    /// May do network IO. Run on a worker, reload device_link after every
    /// result and replace the unpaired session only on a successful return.
    pub fn change_link(
        &self,
        id: String,
        command: LinkCommand,
        value: String,
    ) -> Result<Option<Arc<Session>>> {
        let value = Zeroizing::new(value);
        let mut prompt = self.enrolling.try_lock().map_err(|_| LabError::LinkBusy)?;
        let endpoint = self.eligibility()?.ok_or(LabError::LinkChanged)?;
        let pending = self.enrollment()?;
        if command == LinkCommand::ChangeServer
            || command == LinkCommand::ConfirmServer
            || prompt.is_some()
        {
            let source = server::source(self.paired, &endpoint, pending.as_ref())?;
            self.edit_server(
                &mut prompt,
                source,
                pending,
                server::Input {
                    id: &id,
                    command,
                    value: &value,
                },
            )?;
            return Ok(None);
        }
        match pending {
            Some(pending)
                if pending.id.to_string() == id
                    && matches!(
                        command,
                        LinkCommand::Next | LinkCommand::Approve | LinkCommand::Cancel
                    ) =>
            {
                self.advance_link(pending, command, &value)
            }
            None if id.is_empty() => {
                let pending = self.begin_link(command, &value)?;
                if matches!(command, LinkCommand::Review | LinkCommand::Backup) {
                    Ok(None)
                } else {
                    self.advance_link(pending, command, &value)
                }
            }
            _ => Err(LabError::LinkChanged),
        }
    }
}
#[cfg(test)]
mod tests;
