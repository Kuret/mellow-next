use super::{DeviceError, KeyHistory, handoff::Installation};
use crate::{Client, Key, Profile, client::Shared, link::Platform};
use anyhow::{Result, anyhow, ensure};
use mellow_wire::devices::Revision;
use std::sync::{Arc, RwLock, Weak};

const INSTALLATION: u32 = 42;
const HISTORY: u32 = 43;

pub(crate) struct Account {
    pub(super) auth: Profile,
    pub(super) location: RwLock<super::location::Location>,
    pub(super) key: Key,
    pub(super) installation: Installation,
    owner: Weak<Shared>,
    history: RwLock<Arc<KeyHistory>>,
    pub(super) refresh: tokio::sync::Mutex<()>,
}

impl Account {
    pub(crate) fn history(&self) -> Arc<KeyHistory> {
        self.history.read().unwrap().clone()
    }

    pub(crate) fn card(&self) -> &str {
        &self.installation.card
    }

    // One writer for all streams on this device. A reply received in the
    // meantime may already cover the requested change. Never shorten a chain.
    pub(super) fn install(&self, next: KeyHistory) -> Result<Revision, DeviceError> {
        let owner = self.owner.upgrade().ok_or(DeviceError::Closed)?;
        let db = owner.db.lock().map_err(|_| DeviceError::Storage)?;
        let mut state = self.history.write().map_err(|_| DeviceError::Storage)?;
        if state.extends(&next) {
            return Ok(state.revision());
        }
        if !next.extends(&state) {
            return Err(DeviceError::Invalid);
        }
        db.delivery_records(&self.key)
            .write(HISTORY, &next)
            .map_err(|_| DeviceError::Storage)?;
        *state = Arc::new(next);
        Ok(state.revision())
    }
}

impl Client {
    /// An admitted ordinary account. File-based trials and child streams
    /// must never offer to publish another local profile.
    pub fn is_personal_root(&self) -> bool {
        self.shared.parent.is_none() && self.shared.account.get().is_some()
    }

    /// Configure an admitted personal account before its first connection.
    /// Upgrading an older profile creates one recipient on first open.
    pub fn enable_personal(&self, profile: &Profile, grant: Option<&KeyHistory>) -> Result<()> {
        ensure!(
            !self.network_enabled()
                && self.shared.parent.is_none()
                && self.shared.account.get().is_none(),
            "Expected an offline personal profile."
        );
        let db = self
            .shared
            .db
            .lock()
            .map_err(|_| anyhow!("Storage unavailable."))?;
        let binding = db.binding();
        ensure!(
            binding == profile.binding && db.view().is_some(),
            "Wrong profile."
        );
        let key = Key::decode(&profile.key)?.management(binding.stream)?;
        let installation = match db.read_local::<Option<Installation>>(INSTALLATION)? {
            Some(installed) => {
                installed
                    .validate(&key, binding)
                    .map_err(|_| anyhow!("Invalid device record."))?;
                installed
            }
            None => {
                let new = Installation::new(&key, binding, Platform::current())
                    .map_err(|_| anyhow!("Cannot prepare this device."))?;
                db.write_local(INSTALLATION, &new)?;
                new
            }
        };
        let delivery = db.delivery_records(&key);
        let mut history: KeyHistory = delivery.read(HISTORY)?;
        history
            .check()
            .map_err(|_| anyhow!("Invalid delivery history."))?;
        if let Some(initial) = grant {
            initial
                .check()
                .map_err(|_| anyhow!("Invalid link history."))?;
            if !history.extends(initial) {
                ensure!(initial.extends(&history), "Unexpected delivery history.");
                delivery.write(HISTORY, initial)?;
                history = initial.clone();
            }
        }
        let account = Account {
            auth: profile.credential(),
            location: RwLock::new(super::location::Location::load(&db, profile)?),
            key,
            installation,
            owner: Arc::downgrade(&self.shared),
            history: RwLock::new(Arc::new(history)),
            refresh: tokio::sync::Mutex::new(()),
        };
        self.shared
            .account
            .set(Arc::new(account))
            .map_err(|_| anyhow!("Device already configured."))
    }

    /// The child keeps its own data key and cursor. Only the account's
    /// delivery layer and network membership are shared.
    pub fn inherit_delivery(&self, root: &Client) -> Result<()> {
        let binding = root
            .shared
            .db
            .lock()
            .map_err(|_| anyhow!("Storage unavailable."))?
            .binding();
        let db = self
            .shared
            .db
            .lock()
            .map_err(|_| anyhow!("Storage unavailable."))?;
        ensure!(
            !self.network_enabled()
                && root.shared.parent.is_none()
                && self.shared.parent == Some(binding.stream)
                && db.binding().device == binding.device,
            "Wrong parent for this Space."
        );
        self.shared
            .continuity
            .set(root.shared.continuity().clone())
            .map_err(|_| anyhow!("Space already configured."))?;
        self.shared.continuity().load(&db)?;
        if let Some(account) = root.shared.account.get() {
            self.shared
                .account
                .set(account.clone())
                .map_err(|_| anyhow!("Space already configured."))?;
        }
        Ok(())
    }
}
