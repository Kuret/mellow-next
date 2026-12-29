//! Optional recovery material for one password-protected Space. Only
//! mellow-rescue reads or creates these files. They are never server data.
use super::{Source, SpaceLabel, copy::child};
use crate::Key;
use anyhow::{Context, Result, ensure};
use mellow_model::{Command, ProtectedSpace};
use mellow_relay::{Archive, installation};
use mellow_wire::link::LinkCode;
use std::{
    collections::BTreeMap,
    fs::File,
    io::{Read, Write},
    path::Path,
};
use zeroize::Zeroizing;

const PREFIX: &str = "mellow-space-backup-v1:";
const LIMIT: u64 = 512;

#[derive(Default)]
pub struct SpaceKeys {
    files: BTreeMap<usize, Zeroizing<String>>,
    pub(super) number: usize,
}

impl SpaceKeys {
    /// An ordinal is a hint for choosing the file, never proof of its owner.
    /// Authenticate the entry and both stream identities before using it.
    pub fn add(&mut self, path: &Path) -> Result<()> {
        let file = installation::private_file(path)?;
        let mut contents = Zeroizing::new(String::new());
        file.take(LIMIT + 1).read_to_string(&mut contents)?;
        let (position, sealed) = contents
            .strip_suffix('\n')
            .and_then(|s| s.strip_prefix(PREFIX))
            .and_then(|s| s.split_once(':'))
            .context("Choose a Mellow Next Space key file.")?;
        let number = position
            .parse::<usize>()
            .ok()
            .filter(|n| *n > 0)
            .context("Invalid protected Space number.")?;
        ensure!(
            contents.len() <= LIMIT as usize
                && number.to_string() == position
                && !sealed.is_empty()
                && sealed
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-')),
            "Invalid Space key file."
        );
        ensure!(
            !self.files.contains_key(&number),
            "Choose only one key file for each Space."
        );
        self.files.insert(number, Zeroizing::new(sealed.to_owned()));
        Ok(())
    }

    pub(super) fn finish(self) -> Result<()> {
        ensure!(
            self.files.is_empty(),
            "A Space key file has no matching Space in this backup."
        );
        Ok(())
    }

    pub(super) fn open(
        &mut self,
        source: &Source<'_>,
        entry: &ProtectedSpace,
        password: &mut impl FnMut(SpaceLabel) -> Result<Zeroizing<String>>,
    ) -> Result<(Key, Option<Zeroizing<String>>)> {
        if entry.format == ProtectedSpace::VAULT {
            return Ok((source.vault.open_isolated(source.account, entry)?, None));
        }
        self.number += 1;
        if let Some(file) = self.files.remove(&self.number) {
            let key = source
                .vault
                .recover_backup_key(source.account, entry, &file)
                .map_err(|_| {
                    anyhow::anyhow!(
                        "Check the key file for Protected Space {} and the backup.",
                        self.number
                    )
                })?;
            return Ok((key, None));
        }
        let secret = password(SpaceLabel {
            id: entry.id,
            number: self.number,
        })?;
        let key = Key::open_space(source.account, entry, &secret)
            .map_err(|_| anyhow::anyhow!("Check the Space password and the backup."))?;
        Ok((key, Some(secret)))
    }
}

impl Source<'_> {
    pub(super) fn verify_space(&self, entry: &ProtectedSpace, key: &Key) -> Result<u64> {
        let stream = child(self.account, entry);
        Ok(self
            .replay(stream, key, |_, edit| {
                ensure!(
                    !matches!(edit, Command::Protect(_)),
                    "Nested isolated Spaces cannot be restored."
                );
                Ok(())
            })?
            .entries)
    }
}

/// Issue a separate key only after checking the original password and
/// reading back every edit in the selected stream with the new file.
pub fn save_space_key(
    backup: &Path,
    recovery_code: &str,
    number: usize,
    output: &Path,
    password: impl FnOnce(SpaceLabel) -> Result<Zeroizing<String>>,
) -> Result<()> {
    ensure!(number > 0, "Protected Space numbers start at 1.");
    ensure!(
        !output.try_exists()?,
        "Choose a new file for the Space key."
    );
    let parent = output
        .parent()
        .context("Choose a new file for the Space key.")?;
    let parent = if parent.as_os_str().is_empty() {
        Path::new(".")
    } else {
        parent
    };
    let code =
        LinkCode::parse_recovery(recovery_code).context("Enter a Mellow Next recovery code.")?;
    Archive::read(backup, code.ticket(), |archive| {
        let source = Source::open(archive, &code)?;
        let state = source.replay(source.account, &source.vault, |_, _| Ok(()))?;
        let entry = state
            .model
            .protected
            .iter()
            .filter(|e| e.format == ProtectedSpace::PASSWORD)
            .nth(number - 1)
            .context("This backup has no protected Space with that number.")?;
        let sealed = source
            .vault
            .make_backup_key(
                source.account,
                entry,
                &password(SpaceLabel {
                    id: entry.id,
                    number,
                })?,
            )
            .map_err(|_| anyhow::anyhow!("Check the Space password and the backup."))?;
        let key = source
            .vault
            .recover_backup_key(source.account, entry, &sealed)?;
        source.verify_space(entry, &key)?;
        let mut staged = tempfile::NamedTempFile::new_in(parent)?;
        writeln!(
            staged,
            "{PREFIX}{number}:{sealed}",
            sealed = sealed.as_str()
        )?;
        staged.as_file().sync_all()?;
        let mut keys = SpaceKeys::default();
        keys.add(staged.path())?;
        ensure!(
            keys.files.get(&number) == Some(&sealed),
            "Couldn’t verify the saved key file."
        );
        staged.persist_noclobber(output)?;
        File::open(parent)?.sync_all()?;
        Ok(())
    })
}
