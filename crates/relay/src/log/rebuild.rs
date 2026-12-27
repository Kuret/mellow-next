//! Write a new relay in private staging. It cannot serve requests. Its only
//! member is a temporary author, retired before a backup can be published.
use super::{Commit, Envelope, Id, Log, Result, Stream, TransactionBehavior};
use anyhow::ensure;
use mellow_wire::{
    devices,
    link::{self, Credential},
    recovery::Create,
};
use rand::{RngCore, rngs::OsRng};
use std::path::Path;
use zeroize::Zeroizing;

pub struct Rebuild {
    log: Log,
    account: Stream,
    author: Id,
    auth: Zeroizing<Credential>,
}

impl Rebuild {
    pub fn create(staging: &Path, endpoint: &str) -> Result<Self> {
        let mut log = Log::create(staging)?;
        let ticket = log.first_device(endpoint, false)?.ticket();
        // Install a random digest. No bearer token exists for this writer.
        let mut auth = Zeroizing::new([0; 32]);
        OsRng.try_fill_bytes(auth.as_mut())?;
        let author = Id::new_v4();
        let request = |action| link::Request {
            version: link::VERSION,
            ticket,
            action,
        };
        let apply = request(link::Action::Apply(link::Candidate {
            device: author,
            credential: *auth,
            proof: String::new(),
        }));
        ensure!(
            log.register(ticket.permit, apply)? == link::Reply::Approved
                && log.register(*auth, request(link::Action::Activate(author)))?
                    == link::Reply::Active(author),
            "Could not initialize the new relay."
        );
        Ok(Self {
            log,
            account: ticket.stream,
            author,
            auth,
        })
    }

    pub fn account(&self) -> Stream {
        self.account
    }

    pub fn author(&self) -> Id {
        self.author
    }

    pub fn add_space(&mut self, stream: Stream) -> Result<()> {
        ensure!(
            self.log
                .follow_space(self.author, self.account, stream, 0, true)?
                == Ok(0),
            "Could not create an empty Space."
        );
        Ok(())
    }

    /// The new author has one counter per stream, in the original sequence
    /// order. No old credentials, receipts or device identities are copied.
    pub fn append(&mut self, entries: Vec<Envelope>) -> Result<()> {
        ensure!((1..=64).contains(&entries.len()), "Invalid restore batch.");
        let stream = entries[0].header.stream;
        let first = entries[0].header.counter;
        let count = entries.len();
        let Ok(results) = self.log.append_batch(self.author, stream, entries)? else {
            anyhow::bail!("The new relay refused the restored edits.");
        };
        ensure!(results.len()==count && results.iter().enumerate().all(|(i, receipt)| {
            matches!(receipt, Commit::Fresh(e) if e.seq == first + i as u64 && e.seq == e.envelope.header.counter)
        }), "Unexpected edit order in the new relay.");
        Ok(())
    }

    pub fn finish(mut self, claim: Create, destination: &Path) -> Result<()> {
        let reply = self.log.manage(
            *self.auth,
            devices::Request {
                version: devices::VERSION,
                account: self.account,
                action: devices::Action::Reserve(claim),
            },
        )?;
        ensure!(
            matches!(reply, devices::Reply::Reserved),
            "Could not save the new recovery code."
        );
        let id = self.author.to_string();
        {
            let tx = self
                .log
                .db
                .transaction_with_behavior(TransactionBehavior::Immediate)?;
            ensure!(
                tx.execute("UPDATE devices SET revoked=1 WHERE device=?", [&id])? == 1
                    && tx.execute("DELETE FROM members WHERE device=?", [&id])? == 1
                    && tx.execute("UPDATE admissions SET retired=1 WHERE device=?", [&id])? == 1,
                "Could not retire the temporary writer."
            );
            ensure!(
                tx.query_row(
                    "SELECT NOT EXISTS(SELECT 1 FROM members)
                AND NOT EXISTS(SELECT 1 FROM invitations)
                AND (SELECT COUNT(*) FROM recovery WHERE sealed IS NOT NULL)=1
                AND (SELECT COUNT(*) FROM devices WHERE revoked=0)=1",
                    [],
                    |row| row.get::<_, bool>(0)
                )?,
                "Unexpected device in the restored relay."
            );
            tx.commit()?;
        }
        self.log.backup(destination)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::Archive;
    use mellow_wire::{Header, Stop, VERSION};

    #[test]
    fn only_a_dormant_recovery_slot_is_left_on_the_new_relay() -> Result<()> {
        let root = tempfile::tempdir()?;
        let source = root.path().join("private");
        let target = root.path().join("snapshot");
        let mut writer = Rebuild::create(&source, "wss://relay.example/v1/live")?;
        assert!(Rebuild::create(&source, "wss://relay.example/v1/live").is_err());
        let author = writer.author();
        let credential = *writer.auth;
        let stream = writer.account();
        let item = |n| Envelope {
            header: Header {
                stream,
                version: VERSION,
                author,
                op: Id::new_v4(),
                counter: n,
            },
            sealed: "a".repeat(80),
        };
        assert!(writer.append(vec![]).is_err());
        assert!(writer.append(vec![item(1), item(3)]).is_err());
        let first = item(1);
        writer.append(vec![first.clone(), item(2)])?;
        writer.append(vec![item(3)])?;
        let permit = [8; 32];
        let slot = Id::new_v4();
        writer.finish(
            Create {
                revision: Default::default(),
                slot,
                permit,
                proof: [5; 32],
                card: "b".repeat(80),
                body: "c".repeat(256),
            },
            &target,
        )?;
        Archive::read(&target, link::Ticket { stream, permit }, |db| {
            assert_eq!(db.snapshot().entries, 3);
            db.visit(stream, |entry| {
                if entry.seq == 1 {
                    assert_eq!(entry.envelope, first);
                }
                Ok(())
            })?;
            Ok(())
        })?;
        let mut db = Log::open(&target)?;
        assert!(db.authenticate(&credential)?.is_none());
        for reader in [author, slot] {
            assert_eq!(db.follow(reader, stream, 0)?, Err(Stop::Access));
        }
        assert!(
            db.first_device("wss://relay.example/v1/live", true)
                .is_err()
        );
        assert_eq!(
            db.devices()?
                .iter()
                .filter(|d| !d.revoked && d.recovery)
                .count(),
            1
        );
        Ok(())
    }
}
