use crate::{
    Key,
    devices::{KeyHistory, offline},
};
use anyhow::{Result, ensure};
use mellow_model::{Command, Model};
use mellow_relay::Archive;
use mellow_wire::{Entry, Stream, devices::Revision, link::LinkCode};
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

pub(super) struct Source<'a> {
    pub archive: &'a Archive<'a>,
    pub account: Stream,
    pub vault: Key,
    history: KeyHistory,
}

pub(super) struct State {
    pub model: Model,
    pub entries: u64,
    pub rejected: u64,
}

impl State {
    // Compare canonical materialized state after a full readback. The model
    // uses ordered maps and sets. No checksum or plaintext goes to disk.
    pub fn fingerprint(&self) -> Result<[u8; 32]> {
        let bytes = Zeroizing::new(serde_json::to_vec(&self.model)?);
        Ok(Sha256::digest(bytes.as_slice()).into())
    }
}

impl<'a> Source<'a> {
    pub fn open(archive: &'a Archive<'a>, code: &LinkCode) -> Result<Self> {
        let (vault, history) = offline::read(archive, code)?;
        Ok(Self {
            archive,
            vault,
            history,
            account: code.stream,
        })
    }

    pub fn replay(
        &self,
        stream: Stream,
        key: &Key,
        mut emit: impl FnMut(Entry, Command) -> Result<()>,
    ) -> Result<State> {
        let mut model = Model::default();
        let mut minimum = Revision::default();
        let mut rejected = 0;
        let entries = self.archive.visit(stream, |mut entry| {
            minimum = self
                .history
                .unwrap_delivery(self.account, &mut entry.envelope, minimum)
                .map_err(|_| anyhow::anyhow!("Invalid delivery key or revision in the backup."))?;
            let h = entry.envelope.header;
            let command: Command = key
                .open(("command", h), &entry.envelope.sealed)
                .map_err(|_| anyhow::anyhow!("Could not authenticate edit {}.", entry.seq))?;
            // Concurrent edits may already have lost a conflict. Preserve
            // their position and check that the new replay agrees.
            if model.apply(h.op, &command).is_err() {
                ensure!(
                    !matches!(command, Command::Protect(_)),
                    "The backup contains a conflicting Space entry."
                );
                rejected += 1;
            }
            emit(entry, command)
        })?;
        model.validate()?;
        Ok(State {
            model,
            entries,
            rejected,
        })
    }
}
