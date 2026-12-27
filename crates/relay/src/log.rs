use anyhow::{Result, ensure};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use mellow_wire::{Entry, Envelope, Id, MAX_PAYLOAD, Seq, Stop, Stream, VERSION};
use rand::{RngCore, rngs::OsRng};
use rusqlite::{Connection, OpenFlags, OptionalExtension, TransactionBehavior, params};
use sha2::{Digest, Sha256};
use std::path::Path;

pub struct Log {
    db: Connection,
    pub server: Id,
}

pub enum Commit {
    Fresh(Entry),
    Duplicate(Seq),
}

fn configure(db: &Connection) -> Result<()> {
    db.execute_batch("PRAGMA journal_mode=WAL; PRAGMA synchronous=FULL; PRAGMA foreign_keys=ON;")?;
    Ok(())
}

pub fn credential_digest(token: &str) -> [u8; 32] {
    Sha256::digest(token.as_bytes()).into()
}

impl Log {
    /// Initialization is explicit. Never turn a missing or empty data file into a fresh relay.
    pub fn create(path: &Path) -> Result<Self> {
        std::fs::File::create_new(path)?;
        let mut db = Connection::open(path)?;
        configure(&db)?;
        let tx = db.transaction()?;
        tx.execute_batch(include_str!("schema.sql"))?;
        tx.execute_batch(include_str!("scopes.sql"))?;
        let server = Id::new_v4();
        tx.execute("INSERT INTO server VALUES(1, ?)", [server.to_string()])?;
        tx.commit()?;
        Ok(Self { db, server })
    }

    pub fn open(path: &Path) -> Result<Self> {
        let mut db = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
        configure(&db)?;
        let version = db.pragma_query_value(None, "user_version", |row| row.get::<_, u32>(0))?;
        ensure!(matches!(version, 1 | 2), "Unsupported relay database.");
        let server = db
            .query_row("SELECT id FROM server", [], |row| row.get::<_, String>(0))?
            .parse()?;
        if version == 1 {
            let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let version =
                tx.pragma_query_value(None, "user_version", |row| row.get::<_, u32>(0))?;
            if version == 1 {
                tx.execute_batch(include_str!("scopes.sql"))?;
            } else {
                ensure!(version == 2, "Unsupported relay database.");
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
                "SELECT device FROM devices WHERE credential=? AND revoked=0",
                [digest],
                |row| row.get(0),
            )
            .optional()?;
        Ok(device.map(|s| s.parse()).transpose()?)
    }

    fn member(db: &Connection, device: Id, scope: Id) -> Result<bool> {
        Ok(db.query_row(
            "SELECT EXISTS(SELECT 1 FROM members JOIN devices USING(device)
        WHERE device=? AND scope=? AND revoked=0)",
            params![device.to_string(), scope.to_string()],
            |r| r.get(0),
        )?)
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
        for envelope in &envelopes {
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
                || envelope.sealed.len() > MAX_PAYLOAD
                || envelope.sealed.len() < 56
                || URL_SAFE_NO_PAD.decode(&envelope.sealed).is_err()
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

    pub fn backup(&self, destination: &Path) -> Result<()> {
        std::fs::File::create_new(destination)?;
        self.db.backup(
            rusqlite::MAIN_DB,
            destination,
            None::<fn(rusqlite::backup::Progress)>,
        )?;
        Ok(())
    }
}
