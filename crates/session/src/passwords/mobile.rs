//! Browser offers on phones. A platform provider cannot enforce a desktop
//! account subset, and a private partition cannot grant page approval.
use super::{PasswordAccess, available};
use crate::{LabError, Session};
use std::{
    hash::{DefaultHasher, Hash, Hasher},
    sync::{Arc, atomic::Ordering},
};

#[derive(Clone, Copy, Debug, Eq, PartialEq, uniffi::Enum)]
pub enum PasswordState {
    Off,
    Eligible,
    Restricted,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, uniffi::Enum)]
pub enum PasswordReason {
    Unconfigured,
    All,
    Disabled,
    Private,
    Subset,
    Locked,
    Device,
    Unavailable,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, uniffi::Record)]
pub struct PasswordPolicy {
    pub state: PasswordState,
    pub reason: PasswordReason,
}

#[derive(uniffi::Object)]
pub struct MobilePasswords {
    session: Arc<Session>,
}

impl MobilePasswords {
    fn enabled(&self) -> Result<bool, LabError> {
        self.session.password_directory()?;
        Ok(self
            .session
            .password_device
            .as_ref()
            .ok_or(LabError::Profile)?
            .offers
            .load(Ordering::Acquire))
    }

    fn resolve(&self, space: &str) -> Result<(PasswordState, PasswordReason), LabError> {
        use PasswordReason::*;
        use PasswordState::*;
        let id = self.session.password_space(space)?;
        if !self.enabled()? {
            return Ok((Off, Device));
        }
        let model = available(&self.session.client)?;
        let policy = &model.spaces.get(&id).ok_or(LabError::Space)?.passwords;
        Ok(match &policy.access.value {
            Some(PasswordAccess::Off) => (Off, Disabled),
            None if self.session.is_isolated() => (Off, Private),
            _ if self.session.is_isolated() => (Restricted, Private),
            Some(PasswordAccess::Only(_)) => (Restricted, Subset),
            _ if !model.password_accounts.values().any(|f| f.value.is_some()) => {
                (Eligible, Unconfigured)
            }
            _ => (Eligible, All),
        })
    }
}

#[uniffi::export]
impl MobilePasswords {
    #[uniffi::constructor]
    pub fn new(session: Arc<Session>) -> Arc<Self> {
        Arc::new(Self { session })
    }

    /// Local comparison token for pending page approvals. Unrelated tab
    /// activity must not invalidate an approval or cause a disk read.
    pub fn revision(&self, space: String) -> u64 {
        let session = &self.session;
        let mut token = DefaultHasher::new();
        space.hash(&mut token);
        if let Some(device) = &session.password_device {
            device.generation.load(Ordering::Acquire).hash(&mut token);
        }
        let Ok(directory) = session.password_directory() else {
            return token.finish();
        };
        let (Ok(shared), Ok(own), Ok(id)) = (
            available(&directory),
            available(&session.client),
            session.password_space(&space),
        ) else {
            return token.finish();
        };
        if let Some(settings) = own.spaces.get(&id).map(|s| &s.passwords) {
            session.files.binding.stream.scope.hash(&mut token);
            settings.access.revision.hash(&mut token);
            for site in settings.exclusions.values() {
                site.revision.hash(&mut token);
            }
            for account in shared.password_accounts.values() {
                account.revision.hash(&mut token);
            }
        }
        token.finish()
    }

    pub fn policy(&self, space: String) -> PasswordPolicy {
        let (state, reason) = match self.resolve(&space) {
            Ok(policy) => policy,
            Err(LabError::Locked) => (PasswordState::Off, PasswordReason::Locked),
            Err(_) => (PasswordState::Off, PasswordReason::Unavailable),
        };
        PasswordPolicy { state, reason }
    }

    pub fn offers_enabled(&self) -> bool {
        self.enabled().unwrap_or(false)
    }

    pub fn set_offers_enabled(&self, on: bool) -> Result<(), LabError> {
        self.session
            .update_password_local(|local| local.offers_disabled = !on)
    }
}
