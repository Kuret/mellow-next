#[cfg(feature = "restore")]
mod archive;
#[cfg(feature = "restore")]
pub use archive::Archive;
#[cfg(feature = "restore")]
mod rebuild;
#[cfg(feature = "restore")]
pub use rebuild::Rebuild;
mod change;
mod checkpoint;
mod continuity;
#[cfg(target_os = "linux")]
mod daily;
#[cfg(target_os = "linux")]
pub use daily::DailyBackup;
mod devices;
mod invitation;
mod recovery;
mod setup;
mod snapshot;
pub use snapshot::Snapshot;

use anyhow::{Result, ensure};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
pub use mellow_wire::link::credential_digest;
use mellow_wire::{Entry, Envelope, Id, Seq, Stop, Stream, VERSION, devices::Revision};
use rand::{RngCore, rngs::OsRng};
use rusqlite::{Connection, OpenFlags, OptionalExtension, TransactionBehavior, params};
use std::path::Path;

const SCHEMA: u32 = 9;

pub struct Log {
    db: Connection,
    pub server: Id,
}

/// The local operator can identify credentials without exporting any of them.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Admission {
    pub device: Id,
    pub issuer: Option<Id>,
    pub revoked: bool,
    pub recovery: bool,
}

pub enum Commit {
    Fresh(Entry),
    Duplicate(Seq),
}

fn configure(db: &Connection) -> Result<()> {
    db.execute_batch("PRAGMA journal_mode=WAL; PRAGMA synchronous=FULL; PRAGMA foreign_keys=ON;")?;
    Ok(())
}

impl Log {
    /// Initialization is explicit. Never turn a missing or empty data file into a fresh relay.
    pub fn create(path: &Path) -> Result<Self> {
        let mut options = std::fs::File::options();
        options.create_new(true).write(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        options.open(path)?;
        let mut db = Connection::open(path)?;
        configure(&db)?;
        let tx = db.transaction()?;
        tx.execute_batch(include_str!("schema.sql"))?;
        tx.execute_batch(include_str!("scopes.sql"))?;
        tx.execute_batch(include_str!("pairing.sql"))?;
        tx.execute_batch(include_str!("spent.sql"))?;
        tx.execute_batch(include_str!("keys.sql"))?;
        tx.execute_batch(include_str!("recovery.sql"))?;
        tx.execute_batch(include_str!("direct.sql"))?;
        tx.execute_batch(include_str!("checkpoint.sql"))?;
        tx.execute_batch(include_str!("direct_history.sql"))?;
        let server = Id::new_v4();
        tx.execute(
            "INSERT INTO server(singleton,id) VALUES(1, ?)",
            [server.to_string()],
        )?;
        tx.commit()?;
        Ok(Self { db, server })
    }

    pub fn open(path: &Path) -> Result<Self> {
        let mut db = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
        configure(&db)?;
        let version = db.pragma_query_value(None, "user_version", |row| row.get::<_, u32>(0))?;
        ensure!(matches!(version, 1..=SCHEMA), "Unsupported relay database.");
        let server = db
            .query_row("SELECT id FROM server", [], |row| row.get::<_, String>(0))?
            .parse()?;
        if version < SCHEMA {
            let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let version =
                tx.pragma_query_value(None, "user_version", |row| row.get::<_, u32>(0))?;
            ensure!(matches!(version, 1..=SCHEMA), "Unsupported relay database.");
            if version == 1 {
                tx.execute_batch(include_str!("scopes.sql"))?;
            }
            if version < 3 {
                tx.execute_batch(include_str!("pairing.sql"))?;
            }
            if version < 4 {
                tx.execute_batch(include_str!("spent.sql"))?;
            }
            if version < 5 {
                tx.execute_batch(include_str!("keys.sql"))?;
            }
            if version < 6 {
                tx.execute_batch(include_str!("recovery.sql"))?;
            }
            if version < 7 {
                tx.execute_batch(include_str!("direct.sql"))?;
            }
            if version < 8 {
                tx.execute_batch(include_str!("checkpoint.sql"))?;
            }
            if version < 9 {
                tx.execute_batch(include_str!("direct_history.sql"))?;
            }
            tx.commit()?;
        }
        Ok(Self { db, server })
    }

    pub fn add_stream(&self) -> Result<Stream> {
        let stream = Stream {
            server: self.server,
            scope: Id::new_v4(),
            epoch: Id::new_v4(),
        };
        self.db.execute(
            "INSERT INTO streams(scope,epoch) VALUES(?,?)",
            params![stream.scope.to_string(), stream.epoch.to_string()],
        )?;
        Ok(stream)
    }

    pub fn enroll(&mut self, stream: Stream) -> Result<(Id, String)> {
        ensure!(self.head(stream)?.is_ok(), "Unknown stream.");
        ensure!(
            !Self::is_child(&self.db, stream.scope)?,
            "Enroll through the parent stream."
        );
        ensure!(
            !self.db.query_row(
                "SELECT EXISTS(SELECT 1 FROM personal_sync WHERE scope=?)",
                [stream.scope.to_string()],
                |r| r.get::<_, bool>(0)
            )?,
            "Link this device from the browser."
        );
        let mut secret = [0; 32];
        OsRng.fill_bytes(&mut secret);
        let token = URL_SAFE_NO_PAD.encode(secret);
        let device = Id::new_v4();
        let tx = self.db.transaction()?;
        tx.execute(
            "INSERT INTO devices(device,credential) VALUES(?,?)",
            params![device.to_string(), credential_digest(&token)],
        )?;
        tx.execute(
            "INSERT INTO members VALUES(?,?)",
            params![device.to_string(), stream.scope.to_string()],
        )?;
        tx.commit()?;
        Ok((device, token))
    }

    pub fn devices(&self) -> Result<Vec<Admission>> {
        ensure!(self.is_personal(), "Choose a personal sync database.");
        let mut query = self.db.prepare(
            "SELECT a.device, a.issuer, d.revoked, EXISTS(SELECT 1 FROM recovery WHERE slot=a.device)
             FROM admissions a JOIN devices d USING(device) ORDER BY a.rowid",
        )?;
        let mut rows = query.query([])?;
        let mut devices = vec![];
        while let Some(row) = rows.next()? {
            devices.push(Admission {
                device: row.get::<_, String>(0)?.parse()?,
                issuer: row
                    .get::<_, Option<String>>(1)?
                    .map(|s| s.parse())
                    .transpose()?,
                revoked: row.get(2)?,
                recovery: row.get(3)?,
            });
        }
        Ok(devices)
    }

    pub fn revoke(&self, device: Id) -> Result<()> {
        ensure!(
            self.db.execute(
                "UPDATE devices SET revoked=1 WHERE device=?",
                [device.to_string()]
            )? == 1,
            "Unknown device."
        );
        Ok(())
    }

    pub fn authenticate(&self, digest: &[u8; 32]) -> Result<Option<Id>> {
        let device: Option<String> = self
            .db
            .query_row(
                "SELECT device FROM devices WHERE credential=? AND revoked=0
                    AND EXISTS(SELECT 1 FROM members WHERE members.device=devices.device)",
                [digest],
                |row| row.get(0),
            )
            .optional()?;
        Ok(device.map(|s| s.parse()).transpose()?)
    }

    fn is_child(db: &Connection, scope: Id) -> Result<bool> {
        Ok(db.query_row(
            "SELECT EXISTS(SELECT 1 FROM scopes WHERE child=?)",
            [scope.to_string()],
            |r| r.get(0),
        )?)
    }

    fn member(db: &Connection, device: Id, scope: Id) -> Result<bool> {
        Ok(db.query_row(
            "SELECT EXISTS(
              SELECT 1 FROM members m JOIN devices d USING(device)
              JOIN streams s ON s.scope=m.scope
              LEFT JOIN scopes child ON child.child=?2
              WHERE m.device=?1 AND d.revoked=0
                AND m.scope=COALESCE(child.parent,?2)
                AND (child.child IS NULL OR child.parent_epoch=s.epoch)
            )",
            params![device.to_string(), scope.to_string()],
            |r| r.get(0),
        )?)
    }

    /// Register the child idempotently when a device comes online. Membership
    /// is checked again on every read and append. No child roster is copied.
    pub fn follow_space(
        &mut self,
        device: Id,
        parent: Stream,
        stream: Stream,
        cursor: Seq,
        create: bool,
    ) -> Result<Result<Seq, Stop>> {
        if stream.server != self.server
            || parent.server != self.server
            || stream.scope == parent.scope
            || stream.scope.is_nil()
            || stream.epoch.is_nil()
        {
            return Ok(Err(Stop::WrongStream));
        }
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        if Self::is_child(&tx, parent.scope)? || !Self::member(&tx, device, parent.scope)? {
            return Ok(Err(Stop::Access));
        }
        let scope = stream.scope.to_string();
        let root = parent.scope.to_string();
        let epoch = parent.epoch.to_string();
        let valid: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM streams WHERE scope=? AND epoch=?)",
            params![root, epoch],
            |r| r.get(0),
        )?;
        if !valid {
            return Ok(Err(Stop::WrongStream));
        }
        let existing: Option<(Seq, bool)> = tx
            .query_row(
                "SELECT s.head, EXISTS(
                   SELECT 1 FROM scopes c WHERE c.child=s.scope
                   AND c.parent=?2 AND c.parent_epoch=?3 AND s.epoch=?4)
             FROM streams s WHERE s.scope=?1",
                params![scope, root, epoch, stream.epoch.to_string()],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        match existing {
            Some((_, false)) => return Ok(Err(Stop::WrongStream)),
            Some((head, true)) if cursor > head => return Ok(Err(Stop::Rollback)),
            Some((head, true)) => return Ok(Ok(head)),
            None if !create || cursor > 0 => return Ok(Err(Stop::Rollback)),
            None => (),
        }
        let count: u32 =
            tx.query_row("SELECT COUNT(*) FROM scopes WHERE parent=?", [&root], |r| {
                r.get(0)
            })?;
        // Up to 64 isolated Spaces plus the ordinary profile's visit log.
        if count >= 65 {
            return Ok(Err(Stop::Invalid));
        }
        tx.execute(
            "INSERT INTO streams(scope,epoch) VALUES(?,?)",
            params![scope, stream.epoch.to_string()],
        )?;
        tx.execute(
            "INSERT INTO scopes(child,parent,parent_epoch) VALUES(?,?,?)",
            params![scope, root, epoch],
        )?;
        tx.commit()?;
        Ok(Ok(0))
    }

    fn head(&self, stream: Stream) -> Result<Result<Seq, Stop>> {
        if stream.server != self.server {
            return Ok(Err(Stop::WrongStream));
        }
        let seq = self
            .db
            .query_row(
                "SELECT head FROM streams WHERE scope=? AND epoch=?",
                params![stream.scope.to_string(), stream.epoch.to_string()],
                |r| r.get(0),
            )
            .optional()?;
        Ok(seq.ok_or(Stop::WrongStream))
    }

    pub fn follow(&self, device: Id, stream: Stream, cursor: Seq) -> Result<Result<Seq, Stop>> {
        if stream.server != self.server {
            return Ok(Err(Stop::WrongStream));
        }
        if !Self::member(&self.db, device, stream.scope)? {
            return Ok(Err(Stop::Access));
        }
        match self.head(stream)? {
            Ok(head) if head < cursor => Ok(Err(Stop::Rollback)),
            result => Ok(result),
        }
    }

    pub fn append(
        &mut self,
        device: Id,
        stream: Stream,
        envelope: Envelope,
    ) -> Result<Result<Commit, Stop>> {
        Ok(self
            .append_batch(device, stream, vec![envelope])?
            .map(|mut replies| replies.pop().unwrap()))
    }

    pub(crate) fn append_batch(
        &mut self,
        device: Id,
        stream: Stream,
        envelopes: Vec<Envelope>,
    ) -> Result<Result<Vec<Commit>, Stop>> {
        ensure!(!envelopes.is_empty(), "Missing edits.");
        let mut batch_revision = None;
        for envelope in &envelopes {
            let Some((revision, body)) = Revision::split(&envelope.sealed) else {
                return Ok(Err(Stop::Invalid));
            };
            if batch_revision
                .replace(revision)
                .is_some_and(|prior| prior != revision)
            {
                return Ok(Err(Stop::Rekey));
            }
            let h = envelope.header;
            if h.version != VERSION {
                return Ok(Err(Stop::Unsupported));
            }
            if h.stream != stream || stream.server != self.server {
                return Ok(Err(Stop::WrongStream));
            }
            if device != h.author
                || h.op.is_nil()
                || h.counter == 0
                || h.counter > i64::MAX as u64
                || body.len() < 56
                || URL_SAFE_NO_PAD.decode(body).is_err()
            {
                return Ok(Err(Stop::Invalid));
            }
        }
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        if !Self::member(&tx, device, stream.scope)? {
            return Ok(Err(Stop::Access));
        }
        // The same personal key revision covers the ordinary and child logs.
        // Old sockets must refresh their keys before a single write commits.
        if batch_revision != Some(devices::latest(&tx)?) {
            return Ok(Err(Stop::Rekey));
        }
        let scope = stream.scope.to_string();
        let head: Option<Seq> = tx
            .query_row(
                "SELECT head FROM streams WHERE scope=? AND epoch=?",
                params![scope, stream.epoch.to_string()],
                |r| r.get(0),
            )
            .optional()?;
        let Some(head) = head else {
            return Ok(Err(Stop::WrongStream));
        };
        let device = device.to_string();
        let mut previous: u64 = tx.query_row(
            "SELECT COALESCE(MAX(counter),0) FROM log WHERE scope=? AND author=?",
            params![scope, device],
            |row| row.get(0),
        )?;
        let mut position = head;
        let mut results = Vec::with_capacity(envelopes.len());
        for envelope in envelopes {
            let h = envelope.header;
            let raw = serde_json::to_vec(&envelope)?;
            let op = h.op.to_string();
            let existing: Option<(Seq, Vec<u8>)> = tx
                .prepare_cached("SELECT seq,envelope FROM log WHERE scope=? AND op=?")?
                .query_row(params![scope, op], |r| Ok((r.get(0)?, r.get(1)?)))
                .optional()?;
            if let Some((seq, other)) = existing {
                if raw != other {
                    return Ok(Err(Stop::Invalid));
                }
                results.push(Commit::Duplicate(seq));
                continue;
            }
            if previous + 1 != h.counter {
                return Ok(Err(Stop::Invalid));
            }
            previous = h.counter;
            position += 1;
            tx.prepare_cached("INSERT INTO log VALUES(?,?,?,?,?,?)")?
                .execute(params![scope, position, op, device, h.counter, raw])?;
            results.push(Commit::Fresh(Entry {
                seq: position,
                envelope,
            }));
        }
        if position != head {
            tx.execute(
                "UPDATE streams SET head=? WHERE scope=?",
                params![position, scope],
            )?;
        }
        tx.commit()?;
        Ok(Ok(results))
    }

    pub fn read(
        &self,
        device: Id,
        stream: Stream,
        cursor: Seq,
        through: Seq,
    ) -> Result<Result<Vec<Entry>, Stop>> {
        if let Err(stop) = self.follow(device, stream, through)? {
            return Ok(Err(stop));
        }
        let mut stmt = self.db.prepare_cached(
            "SELECT seq,envelope FROM log WHERE scope=? AND seq>? AND seq<=? ORDER BY seq LIMIT 64",
        )?;
        let mut rows = stmt.query(params![stream.scope.to_string(), cursor, through])?;
        let mut entries = vec![];
        while let Some(row) = rows.next()? {
            let seq: Seq = row.get(0)?;
            if seq != cursor + 1 + entries.len() as Seq {
                return Ok(Err(Stop::Expired));
            }
            let envelope = serde_json::from_slice(&row.get::<_, Vec<u8>>(1)?)?;
            entries.push(Entry { seq, envelope });
        }
        if entries.is_empty() && cursor < through {
            return Ok(Err(Stop::Expired));
        }
        Ok(Ok(entries))
    }
}
