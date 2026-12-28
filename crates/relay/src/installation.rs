//! Files for a direct TLS relay. A backup can rebuild the encrypted log,
//! but never contains the TLS identity of this installation.
mod renew;
use crate::Log;
use anyhow::{Context, Result, ensure};
use mellow_wire::{direct::Identity, link::Transport};
use rand::{RngCore, rngs::OsRng};
pub use renew::{DirectService, renew};
use rustix::{fs::OFlags, process::geteuid};
use std::{
    fs::{self, File},
    io::{Read, Write},
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::Path,
};
use zeroize::Zeroizing;

pub const PORT: u16 = 8443;
const KEY: &str = "relay.key";
const ADDRESS: &str = "endpoint";
const DATABASE: &str = "relay.sqlite";

fn private(metadata: fs::Metadata, directory: bool) -> Result<()> {
    ensure!(
        if directory {
            metadata.is_dir() && metadata.mode() & 0o7777 == 0o700
        } else {
            metadata.is_file() && metadata.mode() & 0o7777 == 0o600 && metadata.nlink() == 1
        } && metadata.uid() == geteuid().as_raw(),
        "Use a directory you own with mode 700 and private files with mode 600."
    );
    Ok(())
}

pub fn directory(path: &Path) -> Result<File> {
    let dir = File::options()
        .read(true)
        .custom_flags((OFlags::NOFOLLOW | OFlags::DIRECTORY).bits() as i32)
        .open(path)?;
    private(dir.metadata()?, true)?;
    Ok(dir)
}

pub fn private_file(path: &Path) -> Result<File> {
    let file = File::options()
        .read(true)
        .custom_flags((OFlags::NOFOLLOW | OFlags::NONBLOCK).bits() as i32)
        .open(path)?;
    private(file.metadata()?, false)?;
    Ok(file)
}

fn write(path: &Path, contents: &[u8]) -> Result<()> {
    let mut file = File::options()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)?;
    file.write_all(contents)?;
    file.sync_all()?;
    Ok(())
}

fn endpoint(authority: &str, identity: &Identity) -> Result<String> {
    // Listen on an unprivileged port by default. An explicit public port
    // can differ from the local one (a container or TCP forwarder).
    let advertised = if authority.ends_with(']') || !authority.contains(':') {
        format!("{authority}:{PORT}")
    } else {
        authority.to_owned()
    };
    Transport::direct_endpoint(&advertised, identity.fingerprint())
        .context("Use a hostname or IP address, optionally followed by a port.")
}

/// Call only inside a new, private staging directory. The caller publishes
/// this directory together with its database in one atomic rename.
pub fn provision_direct(dir: &Path, authority: &str) -> Result<String> {
    let home = directory(dir)?;
    let mut seed = Zeroizing::new([0u8; 32]);
    OsRng.try_fill_bytes(seed.as_mut())?;
    let identity = Identity::from_seed(&seed)?;
    let location = endpoint(authority, &identity)?;
    write(&dir.join(KEY), seed.as_ref())?;
    write(&dir.join(ADDRESS), format!("{location}\n").as_bytes())?;
    home.sync_all()?;
    Ok(location)
}

pub struct DirectRelay {
    pub log: Log,
    pub identity: Identity,
    pub endpoint: String,
}

impl DirectRelay {
    pub fn open(dir: &Path) -> Result<Self> {
        directory(dir)?;
        ensure!(
            !renew::pending(dir)?,
            "A server key change is pending. Start the relay to finish it."
        );
        Self::read(dir)
    }

    fn read(dir: &Path) -> Result<Self> {
        let mut key = private_file(&dir.join(KEY))?;
        ensure!(key.metadata()?.len() == 32, "Invalid relay identity.");
        let mut seed = Zeroizing::new([0u8; 32]);
        key.read_exact(seed.as_mut())?;
        let identity = Identity::from_seed(&seed)?;
        let mut endpoint = String::new();
        private_file(&dir.join(ADDRESS))?
            .take(386)
            .read_to_string(&mut endpoint)?;
        let endpoint = endpoint.strip_suffix('\n').unwrap_or(&endpoint).to_owned();
        let mode = Transport::Direct(identity.fingerprint());
        ensure!(
            endpoint.len() <= 384 && Transport::parse(&endpoint) == Some(mode),
            "The saved relay address does not match the TLS identity."
        );
        let db = dir.join(DATABASE);
        private_file(&db)?;
        let log = Log::open(&db)?;
        ensure!(
            log.is_personal() && log.transport()? == mode,
            "The TLS identity does not match the relay database."
        );
        Ok(Self {
            log,
            identity,
            endpoint,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::{PermissionsExt, symlink};

    fn new(home: &Path, authority: &str) -> Result<String> {
        fs::set_permissions(home, fs::Permissions::from_mode(0o700))?;
        let endpoint = provision_direct(home, authority)?;
        Log::create(&home.join(DATABASE))?.first_device(&endpoint, false)?;
        Ok(endpoint)
    }

    #[test]
    fn addresses_and_keys_are_specific_to_the_installation() -> Result<()> {
        let a = tempfile::tempdir()?;
        let b = tempfile::tempdir()?;
        let first = new(a.path(), "sync.example")?;
        assert!(first.starts_with("wss://sync.example:8443/v1/direct/"));
        let second = new(b.path(), "[::1]:443")?;
        assert!(second.starts_with("wss://[::1]/v1/direct/"));
        assert!(provision_direct(a.path(), "sync.example").is_err());
        let reload = DirectRelay::open(a.path())?;
        assert_eq!(reload.endpoint, first);
        assert!(endpoint("sync.example:0", &reload.identity).is_err());
        assert!(endpoint("https://server", &reload.identity).is_err());
        assert!(endpoint("", &reload.identity).is_err());
        assert!(endpoint("[::1]", &reload.identity)?.starts_with("wss://[::1]:8443/"));
        for f in [KEY, ADDRESS] {
            fs::copy(b.path().join(f), a.path().join(f))?;
            assert!(DirectRelay::open(a.path()).is_err());
        }
        Ok(())
    }

    #[test]
    fn missing_public_or_replaced_files_do_not_open() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let dir = temp.path();
        new(dir, "sync.example:3000")?;
        fs::set_permissions(dir, fs::Permissions::from_mode(0o755))?;
        assert!(DirectRelay::open(dir).is_err());
        fs::set_permissions(dir, fs::Permissions::from_mode(0o700))?;
        for entry in [KEY, ADDRESS, DATABASE] {
            let path = dir.join(entry);
            let away = dir.join("elsewhere");
            fs::set_permissions(&path, fs::Permissions::from_mode(0o644))?;
            assert!(DirectRelay::open(dir).is_err());
            fs::set_permissions(&path, fs::Permissions::from_mode(0o600))?;
            fs::rename(&path, &away)?;
            assert!(DirectRelay::open(dir).is_err());
            symlink(&away, &path)?;
            assert!(DirectRelay::open(dir).is_err());
            fs::remove_file(&path)?;
            fs::rename(&away, &path)?;
        }
        DirectRelay::open(dir)?;
        Ok(())
    }
}
