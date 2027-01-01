//! Only the random file key crosses the platform boundary. The OS may keep
//! that key under a unique name or return a wrapped blob for the local file.
use crate::{Id, Key, Profile};
use anyhow::{Context, Result, ensure};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::{Read, Write},
    path::Path,
    sync::Arc,
};
use zeroize::Zeroizing;

#[cfg(test)]
pub(crate) mod tests;

#[cfg(target_vendor = "apple")]
mod apple;

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
use linux::LinuxStorage;

#[cfg(windows)]
mod windows;
#[cfg(windows)]
use windows::WindowsStorage;

pub(super) fn system() -> Result<Arc<dyn DeviceStorage>> {
    #[cfg(target_vendor = "apple")]
    let system = apple::AppleStorage;
    #[cfg(windows)]
    let system = WindowsStorage;
    #[cfg(target_os = "linux")]
    let system = LinuxStorage;
    #[cfg(any(windows, target_vendor = "apple", target_os = "linux"))]
    return Ok(Arc::new(system));
    #[cfg(not(any(windows, target_vendor = "apple", target_os = "linux")))]
    anyhow::bail!("The application must supply a device key store.")
}

const LIMIT: usize = 16 * 1024;
const MAX_RECORD: usize = 48 * 1024;

#[uniffi::export(callback_interface)]
pub trait DeviceStorage: Send + Sync {
    fn protect(&self, slot: String, key: Vec<u8>) -> Option<Vec<u8>>;
    fn recover(&self, slot: String, wrapped: Vec<u8>) -> Option<Vec<u8>>;
}

#[derive(Clone, Default)]
pub(super) enum Storage {
    /// Explicit test profiles and the independent synthetic lab.
    #[default]
    Test,
    Device(Arc<dyn DeviceStorage>),
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Record {
    #[serde(rename = "mellowDevice")]
    version: u8,
    slot: Id,
    wrapped: String,
    sealed: String,
}

pub(super) struct Loaded {
    pub profile: Profile,
    pub hint_key: Option<Key>,
    pub original: Option<Zeroizing<Vec<u8>>>,
}

fn read(path: &Path, limit: usize) -> Result<Zeroizing<Vec<u8>>> {
    ensure!(path.metadata()?.is_file(), "Choose a profile file.");
    let mut bytes = Zeroizing::new(Vec::new());
    fs::File::open(path)?
        .take(limit as u64)
        .read_to_end(&mut bytes)?;
    ensure!(
        !bytes.is_empty() && bytes.len() < limit,
        "Invalid profile size."
    );
    Ok(bytes)
}

pub(super) fn incoming(path: &Path) -> Result<Zeroizing<Vec<u8>>> {
    read(path, LIMIT)
}

pub(super) fn parse(bytes: &[u8]) -> Result<Profile> {
    ensure!(bytes.len() < LIMIT, "Invalid profile size.");
    serde_json::from_slice(bytes).map_err(|_| anyhow::anyhow!("Invalid device profile."))
}

impl Record {
    fn open(&self, vault: &dyn DeviceStorage, paired: bool) -> Result<(Profile, Key)> {
        ensure!(
            self.version == 1 && !self.slot.is_nil(),
            "Unknown device profile version."
        );
        let bytes = Zeroizing::new(
            vault
                .recover(
                    self.slot.to_string(),
                    URL_SAFE_NO_PAD.decode(&self.wrapped)?,
                )
                .context("The device key is unavailable.")?,
        );
        let key = Key::decode(std::str::from_utf8(&bytes)?)?;
        let profile = key.open_device(self.slot, paired, &self.sealed)?;
        Ok((profile, key.password_device_key(self.slot)?))
    }

    fn protect(
        vault: &dyn DeviceStorage,
        paired: bool,
        profile: &Profile,
    ) -> Result<(Vec<u8>, Key)> {
        let slot = Id::new_v4();
        let key = Key::generate();
        let sealed = key.seal_device(slot, paired, profile)?;
        let wrapped = vault
            .protect(slot.to_string(), key.encode().into_bytes())
            .context("The device couldn’t save the profile key.")?;
        let record = Self {
            version: 1,
            slot,
            wrapped: URL_SAFE_NO_PAD.encode(wrapped),
            sealed,
        };
        let bytes = serde_json::to_vec(&record)?;
        ensure!(bytes.len() < MAX_RECORD, "Invalid profile size.");
        // Do not replace a usable profile unless the OS can read back the key.
        let saved: Self = serde_json::from_slice(&bytes)?;
        let (restored, hint_key) = saved.open(vault, paired)?;
        ensure!(
            restored.binding == profile.binding
                && restored.endpoint == profile.endpoint
                && restored.key == profile.key
                && restored.token == profile.token,
            "Couldn’t verify the saved profile."
        );
        Ok((bytes, hint_key))
    }
}

impl Storage {
    pub fn legacy_local(&self, path: &Path) -> bool {
        matches!(self, Self::Device(_))
            && path.symlink_metadata().is_ok_and(|info| info.is_file())
            && incoming(path)
                .and_then(|bytes| parse(&bytes))
                .is_ok_and(|p| p.token.is_empty())
    }

    pub fn load(&self, path: &Path, paired: bool, migrate: bool) -> Result<Loaded> {
        if let Self::Device(vault) = self {
            ensure!(path.symlink_metadata()?.is_file(), "Choose a profile file.");
            let bytes = read(path, MAX_RECORD)?;
            if let Ok(saved) = serde_json::from_slice::<Record>(&bytes) {
                let (profile, key) = saved.open(vault.as_ref(), paired)?;
                return Ok(Loaded {
                    profile,
                    hint_key: Some(key),
                    original: None,
                });
            }
            ensure!(migrate, "The device profile changed.");
            return Ok(Loaded {
                hint_key: None,
                profile: parse(&bytes)?,
                original: Some(bytes),
            });
        }
        Ok(Loaded {
            hint_key: None,
            profile: parse(&incoming(path)?)?,
            original: None,
        })
    }

    /// Keep the temporary file in the same private directory as its target.
    /// On a managed install even that file contains only the sealed profile.
    pub fn save(
        &self,
        path: &Path,
        paired: bool,
        profile: &Profile,
        original: Option<&[u8]>,
    ) -> Result<Option<Key>> {
        let directory = path.parent().context("Invalid data directory.")?;
        let (bytes, hint_key) = match self {
            Self::Test => (serde_json::to_vec(profile)?, None),
            Self::Device(vault) => {
                let (bytes, key) = Record::protect(vault.as_ref(), paired, profile)?;
                (bytes, Some(key))
            }
        };
        let bytes = Zeroizing::new(bytes);
        let mut temp = tempfile::NamedTempFile::new_in(directory)?;
        temp.write_all(&bytes)?;
        temp.as_file().sync_all()?;
        if let Some(expected) = original {
            ensure!(
                path.symlink_metadata()?.is_file() && *incoming(path)? == expected,
                "The device profile changed."
            );
            temp.persist(path)?;
        } else {
            temp.persist_noclobber(path)?;
        }
        #[cfg(unix)]
        fs::File::open(directory)?.sync_all()?;
        Ok(hint_key)
    }
}
