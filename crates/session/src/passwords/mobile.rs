//! Browser offers on phones. A platform provider cannot enforce a desktop
//! account subset, and a private partition cannot grant page approval.
use super::{LOCAL, Local, PasswordAccess, available};
use crate::{LabError, Session};
use std::sync::Arc;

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
        let directory = self.session.password_directory()?;
        let local: Local = directory.read_local(LOCAL).map_err(super::save_error)?;
        Ok(!local.offers_disabled)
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
