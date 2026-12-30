//! Publish a single, self-contained file only after checking the copy.
//! The relay can verify the public log structure. Only a client can check
//! the contents of encrypted edits or detect a rollback from its cursor.
use super::{
    Connection, Envelope, Id, Log, OpenFlags, SCHEMA, Seq, Stream, VERSION, devices, setup,
};
use anyhow::{Context, Result, ensure};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use mellow_wire::devices::Revision;
use std::{
    collections::HashMap,
    fs::{self, File},
    io::Read,
    path::Path,
};

#[derive(Debug, PartialEq, Eq)]
pub struct Snapshot {
    pub server: Id,
    pub streams: u64,
    pub entries: u64,
}

fn no_sidecars(path: &Path) -> Result<()> {
    for suffix in ["-wal", "-shm", "-journal"] {
        let mut sibling = path.as_os_str().to_owned();
        sibling.push(suffix);
        match fs::symlink_metadata(sibling) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
            Err(e) => return Err(e.into()),
            Ok(_) => anyhow::bail!(
                "A SQLite sidecar file exists. Choose a backup path without sidecar files."
            ),
        }
    }
    Ok(())
}

impl Log {
    pub fn backup(&self, destination: &Path) -> Result<()> {
        self.backup_checked(destination, |_| Ok(()))
    }

    pub(super) fn backup_checked(
        &self,
        destination: &Path,
        check: impl FnOnce(&Connection) -> Result<()>,
    ) -> Result<()> {
        let name = destination
            .file_name()
            .context("Choose a backup file.")?
            .to_string_lossy()
            .to_ascii_lowercase();
        ensure!(
            !["-wal", "-shm", "-journal"]
                .iter()
                .any(|suffix| name.ends_with(suffix)),
            "Choose a backup filename that does not end in -wal, -shm or -journal."
        );
        ensure!(!destination.try_exists()?, "Choose a new backup file.");
        no_sidecars(destination)?;
        let dir = destination
            .parent()
            .filter(|dir| !dir.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        let private = tempfile::NamedTempFile::new_in(dir)?.into_temp_path();
        // Keep one WAL snapshot across SQLite's incremental backup steps. A
        // steady stream of edits must not restart the copy indefinitely.
        let source = self.db.unchecked_transaction()?;
        source.backup(
            rusqlite::MAIN_DB,
            &private,
            None::<fn(rusqlite::backup::Progress)>,
        )?;
        source.commit()?;
        {
            // The backup API can copy WAL mode from the live database.
            let db = Connection::open_with_flags(&private, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
            let mode: String = db.query_row("PRAGMA journal_mode=DELETE", [], |row| row.get(0))?;
            ensure!(mode == "delete", "Could not make a standalone backup.");
        }
        Self::inspect_backup(&private, |db, info| {
            ensure!(
                info.server == self.server,
                "The backup belongs to a different relay."
            );
            check(db)
        })?;
        File::options().write(true).open(&private)?.sync_all()?;
        no_sidecars(destination)?;
        private.persist_noclobber(destination)?;
        #[cfg(unix)]
        File::open(dir)?.sync_all()?;
        Ok(())
    }

    /// Check a standalone snapshot without calling open(), running migrations,
    /// switching journal mode or reading adjacent WAL data.
    pub fn verify_backup(path: &Path) -> Result<Snapshot> {
        Self::inspect_backup(path, |_, info| Ok(info))
    }

    /// Keep a read transaction open from the first check through the last
    /// caller read, so verification and replay see the same SQLite snapshot.
    pub(super) fn inspect_backup<T>(
        path: &Path,
        inspect: impl FnOnce(&Connection, Snapshot) -> Result<T>,
    ) -> Result<T> {
        ensure!(
            fs::symlink_metadata(path)?.is_file(),
            "Choose a regular backup file."
        );
        no_sidecars(path)?;
        let mut header = [0; 20];
        File::open(path)?.read_exact(&mut header)?;
        ensure!(
            &header[..16] == b"SQLite format 3\0" && header[18..] == [1, 1],
            "Choose a standalone SQLite backup."
        );
        let mut db = Connection::open_with_flags(
            path,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NOFOLLOW,
        )?;
        db.execute_batch("PRAGMA trusted_schema=OFF; PRAGMA query_only=ON;")?;
        let tx = db.transaction()?;
        let schema = tx.pragma_query_value(None, "user_version", |row| row.get::<_, u32>(0))?;
        ensure!(
            matches!(schema, 6..=SCHEMA),
            "Unsupported relay backup version."
        );
        ensure!(
            tx.query_row("PRAGMA integrity_check(1)", [], |r| r.get::<_, String>(0))? == "ok",
            "SQLite found damage in the backup."
        );
        ensure!(
            !tx.prepare("PRAGMA foreign_key_check")?.exists([])?,
            "The backup has broken foreign-key references."
        );
        let id: String =
            tx.query_row("SELECT id FROM server WHERE singleton=1", [], |r| r.get(0))?;
        let server = id.parse::<Id>()?;
        ensure!(
            !server.is_nil() && id == server.to_string(),
            "Invalid relay ID."
        );
        if schema >= 7 {
            let pin: Option<[u8; 32]> = tx.query_row(
                "SELECT direct_pin FROM server WHERE singleton=1",
                [],
                |row| row.get(0),
            )?;
            if schema >= 9 {
                ensure!(!tx.prepare("SELECT 1 FROM retired_relay_keys
                    WHERE ?1 IS NULL OR pin=?1 OR length(pin)<>32 OR pin=zeroblob(32) OR generation<=0")?
                    .exists([pin])?, "The backup has an invalid server key history.");
            }
            if let Some(pin) = pin {
                ensure!(
                    pin != [0; 32] && setup::personal(&tx, server)?.is_some(),
                    "The backup has an invalid relay identity."
                );
            }
        }
        verify_account(&tx, server)?;
        let mut revisions = Revisions::new(&tx)?;
        let mut info = Snapshot {
            server,
            streams: 0,
            entries: 0,
        };
        let mut streams = tx.prepare("SELECT scope,epoch,head FROM streams")?;
        let mut rows = streams.query([])?;
        while let Some(row) = rows.next()? {
            let scope = row.get::<_, String>(0)?.parse::<Id>()?;
            let epoch = row.get::<_, String>(1)?.parse::<Id>()?;
            let head = row.get::<_, Seq>(2)?;
            ensure!(!scope.is_nil() && !epoch.is_nil(), "Invalid stream ID.");
            check_stream(
                &tx,
                Stream {
                    server,
                    scope,
                    epoch,
                },
                head,
                &mut revisions,
            )?;
            info.streams += 1;
            info.entries += head;
        }
        drop(rows);
        drop(streams);
        inspect(&tx, info)
    }
}

fn verify_account(db: &Connection, server: Id) -> Result<()> {
    let count = db.query_row("SELECT COUNT(*) FROM personal_sync", [], |r| {
        r.get::<_, u32>(0)
    })?;
    ensure!(
        count == 0 || setup::personal(db, server)?.is_some(),
        "Invalid personal sync stream."
    );
    ensure!(!db.prepare(
        "SELECT 1 FROM scopes c JOIN streams s ON c.parent=s.scope
          WHERE c.parent_epoch!=s.epoch OR EXISTS(SELECT 1 FROM scopes WHERE child=c.parent)
         UNION ALL SELECT 1 FROM devices WHERE length(credential)!=32 OR revoked NOT IN (0,1)
         UNION ALL SELECT 1 FROM admissions JOIN personal_sync USING(scope) WHERE admissions.epoch!=personal_sync.epoch
         UNION ALL SELECT 1 FROM invitations JOIN personal_sync USING(scope) WHERE invitations.epoch!=personal_sync.epoch
         UNION ALL SELECT 1 FROM retired_invites WHERE length(permit)!=32
         UNION ALL SELECT 1 FROM recovery JOIN members ON slot=device LIMIT 1"
    )?.exists([])?, "Invalid relay membership or invitation.");
    Ok(())
}

struct Revisions {
    current: u32,
    stamps: HashMap<u32, Id>,
}
impl Revisions {
    fn new(db: &Connection) -> Result<Self> {
        let current = devices::latest(db)?;
        Ok(Self {
            current: current.number,
            stamps: HashMap::from([(current.number, current.id)]),
        })
    }
    fn check(&mut self, sealed: &str, previous: u32) -> Result<u32> {
        let (revision, body) = Revision::split(sealed).context("Invalid key revision.")?;
        ensure!(
            revision.number >= previous
                && revision.number <= self.current
                && *self.stamps.entry(revision.number).or_insert(revision.id) == revision.id,
            "Inconsistent key revision."
        );
        ensure!(
            body.len() >= 56 && URL_SAFE_NO_PAD.decode(body).is_ok(),
            "Invalid encrypted entry."
        );
        Ok(revision.number)
    }
}

fn check_stream(
    db: &Connection,
    stream: Stream,
    head: Seq,
    revisions: &mut Revisions,
) -> Result<()> {
    let mut statement = db.prepare_cached(
        "SELECT seq,op,author,counter,envelope FROM log WHERE scope=? ORDER BY seq",
    )?;
    let mut rows = statement.query([stream.scope.to_string()])?;
    let mut expected = 0;
    let mut counters = HashMap::<Id, u64>::new();
    let mut previous = 0;
    while let Some(row) = rows.next()? {
        expected += 1;
        ensure!(row.get::<_, Seq>(0)? == expected, "Gap in the relay log.");
        let raw = row.get_ref(4)?.as_blob()?;
        ensure!(
            raw.len() <= mellow_wire::MAX_FRAME,
            "Oversized relay entry."
        );
        let entry: Envelope = serde_json::from_slice(raw)?;
        let h = entry.header;
        let counter = counters.entry(h.author).or_default();
        *counter += 1;
        ensure!(
            h.version == VERSION
                && h.stream == stream
                && !h.op.is_nil()
                && !h.author.is_nil()
                && h.op.to_string() == row.get_ref(1)?.as_str()?
                && h.author.to_string() == row.get_ref(2)?.as_str()?
                && h.counter == *counter
                && h.counter == row.get::<_, u64>(3)?,
            "Inconsistent relay entry."
        );
        previous = revisions.check(&entry.sealed, previous)?;
    }
    ensure!(
        head == expected,
        "The stream head does not match the relay log."
    );
    Ok(())
}
