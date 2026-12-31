use super::{Arc, KeyHistory, LabError, LinkCommand, Pending, Result, Role, Session};
use mellow_sync::Profile;
use mellow_wire::Id;

impl Session {
    pub(super) fn finish_link(
        &self,
        profile: &Profile,
        keys: &KeyHistory,
    ) -> Result<Option<Arc<Self>>> {
        if self.client.snapshot().model.is_none() {
            return Err(LabError::Locked);
        }
        let session = Self::install(
            &self.files.directory,
            self.files.storage.clone(),
            profile,
            Some(keys),
        )
        .map_err(|_| LabError::Save)?;
        // paired.mellow.json now owns the credential. Never discard an
        // installed profile if a later cleanup is interrupted.
        self.client.invalidate_prepared_edits();
        let _ = self.clear_link();
        Ok(Some(Arc::new(session)))
    }

    pub(super) fn advance_backup(
        &self,
        mut pending: Pending,
        command: LinkCommand,
    ) -> Result<Option<Arc<Self>>> {
        let Role::Backup(backup) = &mut pending.role else {
            return Err(LabError::LinkChanged);
        };
        if backup.code().is_some() && command == LinkCommand::Next {
            self.clear_link()?;
            return Ok(None);
        }
        if command != LinkCommand::Next {
            return Err(LabError::LinkChanged);
        }
        let profile = self.device_profile().map_err(|_| LabError::Profile)?;
        self._runtime
            .block_on(backup.reserve(&self.client, &profile))?;
        // Never let a double click on Create also acknowledge the code.
        pending.id = Id::new_v4();
        pending.submitted = true;
        self.checkpoint_link(&pending)?;
        Ok(None)
    }

    pub(super) fn advance_recovery(
        &self,
        mut pending: Pending,
        command: LinkCommand,
    ) -> Result<Option<Arc<Self>>> {
        // At most Read, catch-up, Claim and installation in the normal case.
        // Another device can rotate in between. Bound retries on a busy relay.
        for _ in 0..6 {
            let Role::Recovering(recovery) = &mut pending.role else {
                return Err(LabError::LinkChanged);
            };
            if self.client.snapshot().model.is_none() {
                return Err(LabError::Locked);
            }
            if command == LinkCommand::Cancel && recovery.can_cancel() {
                self.clear_link()?;
                return Ok(None);
            }
            if command != LinkCommand::Next {
                return Err(LabError::LinkChanged);
            }
            if recovery.complete() {
                let (profile, keys) = recovery.finish()?;
                return self.finish_link(&profile, keys);
            }
            let result = self._runtime.block_on(recovery.advance());
            pending.submitted = !recovery.can_cancel();
            // The new token and the key history must both be durable before
            // we let this installation consume the one-use recovery code.
            self.checkpoint_link(&pending)?;
            result?;
        }
        Err(LabError::DeviceChanged)
    }
}
