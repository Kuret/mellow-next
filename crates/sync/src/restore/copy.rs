use super::{
    PasswordRequest, SpaceKeys,
    replay::{Source, State},
};
use crate::{Binding, Key, devices::offline};
use anyhow::{Context, Result, ensure};
use mellow_model::{Command, ProtectedSpace};
use mellow_relay::{Archive, Rebuild};
use mellow_wire::{Entry, Envelope, Header, MAX_PAYLOAD, Stream, link::LinkCode};
use std::path::Path;
use zeroize::Zeroizing;

struct Space {
    from: Stream,
    to: Stream,
    old_key: Key,
    new_key: Key,
}

pub(super) fn child(parent: Stream, entry: &ProtectedSpace) -> Stream {
    Stream {
        server: parent.server,
        scope: entry.id,
        epoch: entry.epoch,
    }
}

struct Queue<'a> {
    destination: &'a mut Rebuild,
    batch: Vec<Envelope>,
}

impl Queue<'_> {
    fn push(&mut self, stream: Stream, key: &Key, item: Entry, edit: Command) -> Result<()> {
        let header = Header {
            author: self.destination.author(),
            stream,
            counter: item.seq,
            ..item.envelope.header
        };
        let sealed = key.seal(("command", header), &edit)?;
        ensure!(sealed.len() <= MAX_PAYLOAD, "A restored edit is too large.");
        self.push_sealed(Envelope { header, sealed })
    }

    fn push_sealed(&mut self, envelope: Envelope) -> Result<()> {
        self.batch.push(envelope);
        if self.batch.len() == 64 {
            self.flush()?;
        }
        Ok(())
    }

    fn flush(&mut self) -> Result<()> {
        if !self.batch.is_empty() {
            self.destination.append(std::mem::take(&mut self.batch))?;
        }
        Ok(())
    }
}

struct Check {
    stream: Stream,
    key: Option<Key>,
    entries: u64,
    rejected: u64,
    state: [u8; 32],
}

impl Check {
    fn new(stream: Stream, key: Option<Key>, state: State) -> Result<Self> {
        Ok(Self {
            stream,
            key,
            entries: state.entries,
            rejected: state.rejected,
            state: state.fingerprint()?,
        })
    }

    fn verify(&self, source: &Source<'_>) -> Result<()> {
        let key = self.key.as_ref().unwrap_or(&source.vault);
        let got = source.replay(self.stream, key, |_, _| Ok(()))?;
        ensure!(
            got.entries == self.entries
                && got.rejected == self.rejected
                && got.fingerprint()? == self.state,
            "The restored Space differs from the original."
        );
        Ok(())
    }
}

fn renew(
    source: &Source<'_>,
    account: Stream,
    vault: &Key,
    entry: &mut ProtectedSpace,
    keys: &mut SpaceKeys,
    password: &mut impl FnMut(PasswordRequest) -> Result<Zeroizing<String>>,
) -> Result<Space> {
    let from = child(source.account, entry);
    let (old_key, mut secret) = keys.open(source, entry, &mut |id| {
        password(PasswordRequest::Existing(id))
    })?;
    if entry.format == ProtectedSpace::PASSWORD && secret.is_none() {
        let new = password(PasswordRequest::New(keys.number))?;
        ensure!(
            Key::valid_space_password(&new),
            "Choose a password of 15 to 256 characters."
        );
        secret = Some(new);
    }
    let (fresh, new_key) =
        vault.renew_space(account, entry, secret.as_ref().map(|value| value.as_str()))?;
    *entry = fresh;
    Ok(Space {
        from,
        to: child(account, entry),
        old_key,
        new_key,
    })
}

/// Only the sealed Space directory changes. Everything else, including
/// original revisions, tombstones and conflicts, must replay identically.
pub(super) fn restore(
    source: Source<'_>,
    mut dest: Rebuild,
    endpoint: &str,
    output: &Path,
    mut keys: SpaceKeys,
    mut password: impl FnMut(PasswordRequest) -> Result<Zeroizing<String>>,
) -> Result<Zeroizing<String>> {
    let owner = Binding {
        device: dest.author(),
        stream: dest.account(),
    };
    let account = owner.stream;
    let vault = Key::generate();
    let mut spaces = Vec::new();
    let mut directory = Vec::new();
    let mut queue = Queue {
        destination: &mut dest,
        batch: Vec::new(),
    };
    let mut ordinary = source.replay(source.account, &source.vault, |item, mut edit| {
        if let Command::Protect(entry) = &mut edit {
            spaces.push(renew(
                &source,
                account,
                &vault,
                entry,
                &mut keys,
                &mut password,
            )?);
            directory.push(entry.clone());
        }
        queue.push(account, &vault, item, edit)
    })?;
    keys.finish()?;
    queue.flush()?;
    let info = source.archive.snapshot();
    ensure!(
        directory.len() == ordinary.model.protected.len(),
        "The list of Spaces in the backup is incomplete."
    );
    let has_visits = source.has_visits(directory.len())?;
    ordinary.model.protected = directory;
    let mut checks = vec![Check::new(account, None, ordinary)?];
    for space in spaces {
        queue.destination.add_space(space.to)?;
        let state = source.replay(space.from, &space.old_key, |item, edit| {
            ensure!(
                !matches!(edit, Command::Protect(_)),
                "Nested isolated Spaces cannot be restored."
            );
            queue.push(space.to, &space.new_key, item, edit)
        })?;
        queue.flush()?;
        checks.push(Check::new(space.to, Some(space.new_key), state)?);
    }
    let visits = if has_visits {
        let (stream, key) = vault.visit_stream(account)?;
        queue.destination.add_space(stream)?;
        let result = source.visits(|item, edit| {
            let header = Header {
                author: owner.device,
                stream,
                counter: item.seq,
                ..item.envelope.header
            };
            queue.push_sealed(edit.seal(&key, header)?)
        })?;
        queue.flush()?;
        Some(result)
    } else {
        None
    };
    ensure!(
        checks.iter().map(|c| c.entries).sum::<u64>() + visits.map_or(0, |v| v.0) == info.entries,
        "Some edits could not be restored."
    );
    let (new_code, request) = offline::create(owner, endpoint, &vault)?;
    dest.finish(request, output)?;
    let claim = LinkCode::parse_recovery(&new_code).context("The new recovery code is invalid.")?;
    Archive::read(output, claim.ticket(), |archive| {
        ensure!(
            archive.snapshot().streams == info.streams
                && archive.snapshot().entries == info.entries,
            "The new relay is incomplete."
        );
        let restored = Source::open(archive, &claim)?;
        if let Some(expected) = visits {
            ensure!(
                restored.visits(|_, _| Ok(()))? == expected,
                "The new relay is incomplete."
            );
        }
        for check in checks {
            check.verify(&restored)?;
        }
        Ok(())
    })?;
    Ok(new_code)
}
