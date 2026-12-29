//! Restore a standalone snapshot on a trusted Linux machine. All client
//! keys stay in the restoring process. Neither endpoint is contacted.
mod copy;
mod replay;
mod space;

pub use space::{SpaceKeys, save_space_key};

use crate::restore::replay::Source;
use anyhow::{Context, Result, ensure};
use mellow_relay::{Archive, Rebuild};
use mellow_wire::{
    Id,
    link::{LinkCode, Transport},
};
use rustix::fs::{CWD, RenameFlags, renameat_with};
use std::{
    fs::{self, File, Permissions},
    io::Write,
    os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt},
    path::Path,
};
use zeroize::Zeroizing;

#[derive(Debug)]
pub struct Report {
    pub streams: u64,
    pub entries: u64,
    pub server: Id,
}

fn write_private(path: &Path, text: &str) -> Result<()> {
    let mut file = File::options()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(path)?;
    writeln!(file, "{text}")?;
    file.sync_all()?;
    Ok(())
}

impl SpaceKeys {
    /// Decrypt and replay the entire snapshot on this machine. Reading a
    /// recovery ticket from the offline archive never redeems it on the relay.
    pub fn verify(
        mut self,
        backup: &Path,
        recovery_code: &str,
        mut password: impl FnMut(SpaceLabel) -> Result<Zeroizing<String>>,
    ) -> Result<Report> {
        let code = LinkCode::parse_recovery(recovery_code)
            .context("Enter a Mellow Next recovery code.")?;
        Archive::read(backup, code.ticket(), |archive| {
            let source = Source::open(archive, &code)?;
            let state = source.replay(source.account, &source.vault, |_, _| Ok(()))?;
            let info = archive.snapshot();
            ensure!(
                info.streams == 1 + state.model.protected.len() as u64,
                "The list of Spaces in the backup is incomplete."
            );
            let mut entries = state.entries;
            for entry in &state.model.protected {
                let (key, _) = self.open(&source, entry, &mut password)?;
                entries += source.verify_space(entry, &key)?;
            }
            self.finish()?;
            ensure!(entries == info.entries, "Some edits could not be verified.");
            Ok(Report {
                server: source.account.server,
                streams: info.streams,
                entries,
            })
        })
    }
}

/// Number only password-protected entries, matching the browser's directory.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SpaceLabel {
    pub id: Id,
    pub number: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PasswordRequest {
    Existing(SpaceLabel),
    /// A valid Space key recovered the original. Ask the owner to choose
    /// a password for the same numbered Space on the replacement relay.
    New(usize),
}

impl SpaceKeys {
    /// Restore to a new direct TLS identity regardless of the old transport.
    /// Never put the old server seed in the backup or reuse its pin.
    pub fn restore_direct(
        self,
        backup: &Path,
        output: &Path,
        authority: &str,
        recovery_code: &str,
        password: impl FnMut(PasswordRequest) -> Result<Zeroizing<String>>,
    ) -> Result<Report> {
        self.rebuild(backup, output, recovery_code, password, |relay| {
            mellow_relay::installation::provision_direct(relay, authority)
        })
    }

    /// Publish once, only after a full readback. The code at the top level
    /// stays on the client. Only the relay/ directory goes to the server.
    pub fn restore(
        self,
        backup: &Path,
        output: &Path,
        endpoint: &str,
        recovery_code: &str,
        password: impl FnMut(PasswordRequest) -> Result<Zeroizing<String>>,
    ) -> Result<Report> {
        ensure!(
            LinkCode::supports(endpoint) && Transport::parse(endpoint) == Some(Transport::Proxy),
            "Use a secure relay address ending in /v1/live."
        );
        self.rebuild(backup, output, recovery_code, password, |relay| {
            write_private(&relay.join("endpoint"), endpoint)?;
            Ok(endpoint.to_owned())
        })
    }

    fn rebuild(
        self,
        backup: &Path,
        output: &Path,
        recovery_code: &str,
        password: impl FnMut(PasswordRequest) -> Result<Zeroizing<String>>,
        provision: impl FnOnce(&Path) -> Result<String>,
    ) -> Result<Report> {
        let code = LinkCode::parse_recovery(recovery_code)
            .context("Enter a Mellow Next recovery code.")?;
        let parent = output.parent().context("Choose a new directory.")?;
        let parent = if parent.as_os_str().is_empty() {
            Path::new(".")
        } else {
            parent
        };
        ensure!(
            output.file_name().is_some() && !output.try_exists()?,
            "Choose a directory that does not exist."
        );
        let mut builder = tempfile::Builder::new();
        builder
            .prefix(".mellow-restore-")
            .permissions(Permissions::from_mode(0o700));
        let stage = builder.tempdir_in(parent)?;
        let relay = stage.path().join("relay");
        fs::DirBuilder::new().mode(0o700).create(&relay)?;
        let endpoint = provision(&relay)?;
        let report = Archive::read(backup, code.ticket(), |archive| {
            let source = Source::open(archive, &code)?;
            let scratch = builder.tempdir_in(stage.path())?;
            let dest = Rebuild::create(&scratch.path().join("staging.sqlite"), &endpoint)?;
            let server = dest.account().server;
            let new_code = copy::restore(
                source,
                dest,
                &endpoint,
                &relay.join("relay.sqlite"),
                self,
                password,
            )?;
            scratch.close()?;
            write_private(&stage.path().join("recovery-code.txt"), &new_code)?;
            Ok(Report {
                server,
                streams: archive.snapshot().streams,
                entries: archive.snapshot().entries,
            })
        })?;
        File::open(&relay)?.sync_all()?;
        File::open(stage.path())?.sync_all()?;
        renameat_with(CWD, stage.path(), CWD, output, RenameFlags::NOREPLACE)?;
        let _ = stage.keep();
        File::open(parent)?.sync_all()?;
        Ok(report)
    }
}
