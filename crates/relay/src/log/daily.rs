//! Opt-in daily copies for the personal relay. Never use a wall clock or a
//! filename glob as permission to discard a backup. Only receipts recorded
//! after publication can enter the rolling set.
use super::{Connection, Id, Log, OpenFlags, OptionalExtension, SCHEMA};
use crate::installation::{directory, private_file};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File},
    io::{ErrorKind, Read},
    os::unix::fs::DirBuilderExt,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

const KEEP: usize = 7;
const BOOK: &str = "backups.json";

#[derive(Debug, PartialEq, Eq)]
pub enum DailyBackup {
    NeedsRecoveryCode,
    Current,
    Saved,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Receipt {
    day: u32,
    file: Id,
    recovery: Id,
}

impl Receipt {
    fn path(&self, root: &Path) -> PathBuf {
        let day = self.day;
        root.join(format!(
            "{:04}-{:02}-{:02}-{}.sqlite",
            day / 10000,
            day / 100 % 100,
            day % 100,
            self.file
        ))
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Catalog {
    version: u8,
    server: Id,
    copies: Vec<Receipt>,
}

struct Folder {
    path: PathBuf,
    lock: File,
    catalog: Catalog,
}

impl Folder {
    fn open(root: &Path, server: Id) -> Result<Self> {
        ensure!(
            root.is_absolute(),
            "Use an absolute path for daily backups."
        );
        let parent = directory(root)?;
        let path = root.join(format!("mellow-daily-{server}"));
        match fs::DirBuilder::new().mode(0o700).create(&path) {
            Ok(()) => parent.sync_all()?,
            Err(err) if err.kind() == ErrorKind::AlreadyExists => (),
            Err(err) => return Err(err.into()),
        }
        Self::read(path, server, true)
    }

    fn read(path: PathBuf, server: Id, initialize: bool) -> Result<Self> {
        let lock = directory(&path)?;
        lock.try_lock().context("Another backup is running.")?;
        let mut folder = Self {
            path,
            lock,
            catalog: Catalog {
                version: 1,
                server,
                copies: vec![],
            },
        };
        let book = folder.path.join(BOOK);
        if !fs::exists(&book)? {
            ensure!(
                initialize && fs::read_dir(&folder.path)?.next().is_none(),
                "The daily backup index is missing. Keep the existing copies and choose a new directory."
            );
            folder.store()?;
            return Ok(folder);
        }
        let mut bytes = vec![];
        private_file(&book)?.take(4097).read_to_end(&mut bytes)?;
        ensure!(bytes.len() <= 4096, "The daily backup index is too large.");
        let catalog: Catalog = serde_json::from_slice(&bytes)?;
        let copies = &catalog.copies;
        ensure!(
            catalog.version == 1
                && catalog.server == server
                && copies.len() <= KEEP + 1
                && copies.is_sorted_by_key(|r| r.day)
                && copies.iter().enumerate().all(|(i, r)| {
                    (19700101..=99991231).contains(&r.day)
                        && !r.file.is_nil()
                        && !r.recovery.is_nil()
                        && !copies[..i].iter().any(|other| other.file == r.file)
                }),
            "The daily backup index does not match this relay."
        );
        folder.catalog = catalog;
        Ok(folder)
    }

    fn store(&self) -> Result<()> {
        let mut file = tempfile::NamedTempFile::new_in(&self.path)?;
        serde_json::to_writer(&mut file, &self.catalog)?;
        file.as_file().sync_all()?;
        file.persist(self.path.join(BOOK))?;
        self.lock.sync_all()?;
        Ok(())
    }

    /// The eighth receipt and its file reached disk before retiring the first.
    /// On a restart, repeat both checks or finish recording an earlier removal.
    fn trim(&mut self) -> Result<()> {
        if self.catalog.copies.len() <= KEEP {
            return Ok(());
        }
        let first = &self.catalog.copies[0];
        let last = &self.catalog.copies[KEEP];
        let latest = last.path(&self.path);
        private_file(&latest)?;
        Log::inspect_backup(&latest, |db, info| {
            ensure!(
                info.server == self.catalog.server && recovery(db)? == Some(last.recovery),
                "The latest daily backup could not be verified."
            );
            let old = first.path(&self.path);
            match old.symlink_metadata() {
                Err(err) if err.kind() == ErrorKind::NotFound => Ok(()),
                result => {
                    result?;
                    private_file(&old)?;
                    continuation(&old, self.catalog.server, db)?;
                    fs::remove_file(old)?;
                    self.lock.sync_all()?;
                    Ok(())
                }
            }
        })?;
        self.catalog.copies.remove(0);
        self.store()
    }
}

fn recovery(db: &Connection) -> Result<Option<Id>> {
    db.query_row(
        "SELECT slot FROM recovery r JOIN devices d ON d.device=r.slot
         WHERE r.sealed IS NOT NULL AND d.revoked=0",
        [],
        |row| row.get::<_, String>(0),
    )
    .optional()?
    .map(|slot| slot.parse().map_err(Into::into))
    .transpose()
}

// The relay cannot decrypt entries. Compare each previously saved stream's
// identity and last envelope, including when a device has since been revoked.
fn continuation(previous: &Path, server: Id, current: &Connection) -> Result<()> {
    private_file(previous)?;
    Log::inspect_backup(previous, |db, info| {
        ensure!(
            info.server == server,
            "The previous backup belongs to a different relay."
        );
        let mut check = current.prepare(
            "SELECT 1 FROM streams s LEFT JOIN log l ON l.scope=s.scope AND l.seq=?3
             WHERE s.scope=?1 AND s.epoch=?2 AND s.head>=?3 AND (?3=0 OR l.envelope=?4)",
        )?;
        let mut list = db.prepare(
            "SELECT s.scope,s.epoch,s.head,l.envelope FROM streams s
             LEFT JOIN log l ON l.scope=s.scope AND l.seq=s.head",
        )?;
        let mut rows = list.query([])?;
        while let Some(row) = rows.next()? {
            ensure!(
                check.exists([
                    row.get_ref(0)?,
                    row.get_ref(1)?,
                    row.get_ref(2)?,
                    row.get_ref(3)?
                ])?,
                "The relay history differs from the previous daily backup. Keep both versions for recovery."
            );
        }
        Ok(())
    })
}

impl Log {
    /// Locate the published files without needing the original database.
    /// This reads only the indexes and file metadata. Use verify_backup to
    /// check the contents of any file chosen for recovery.
    pub fn list_daily_backups(root: &Path) -> Result<Vec<PathBuf>> {
        ensure!(
            root.is_absolute(),
            "Use an absolute path for daily backups."
        );
        directory(root)?;
        let mut files = vec![];
        for item in fs::read_dir(root)? {
            let item = item?;
            let name = item.file_name();
            let Some(name) = name.to_str() else { continue };
            let Some(server) = name
                .strip_prefix("mellow-daily-")
                .and_then(|text| text.parse::<Id>().ok())
                .filter(|server| name == format!("mellow-daily-{server}"))
            else {
                continue;
            };
            let folder = Folder::read(item.path(), server, false)?;
            for receipt in folder.catalog.copies.iter().rev() {
                let path = receipt.path(&folder.path);
                private_file(&path)?;
                files.push((receipt.day, path));
            }
        }
        files.sort_by_key(|(day, _)| std::cmp::Reverse(*day));
        Ok(files.into_iter().map(|(_, path)| path).collect())
    }

    /// A separate read-only connection keeps backup IO off the delivery path.
    /// A fresh recovery code also needs a fresh snapshot, even on the same day.
    pub fn daily_backup(
        path: &Path,
        server: Id,
        root: &Path,
        now: SystemTime,
    ) -> Result<DailyBackup> {
        let db = Connection::open_with_flags(
            path,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NOFOLLOW,
        )?;
        db.execute_batch("PRAGMA trusted_schema=OFF; PRAGMA query_only=ON;")?;
        let version: u32 = db.pragma_query_value(None, "user_version", |r| r.get(0))?;
        ensure!(
            version == SCHEMA
                && db
                    .prepare("SELECT 1 FROM server WHERE singleton=1 AND id=?")?
                    .exists([server.to_string()])?,
            "The live database does not match this relay. Check it before making a daily backup."
        );
        let mut folder = Folder::open(root, server)?;
        let Some(slot) = recovery(&db)? else {
            return Ok(DailyBackup::NeedsRecoveryCode);
        };
        let day: u32 = db.query_row(
            "SELECT CAST(strftime('%Y%m%d', ?1, 'unixepoch') AS INTEGER)",
            [now.duration_since(UNIX_EPOCH)?.as_secs()],
            |r| r.get(0),
        )?;
        folder.trim()?;
        let last = folder.catalog.copies.last();
        if let Some(last) = last {
            ensure!(
                last.day <= day,
                "Check the system clock. A daily backup has a later date."
            );
            private_file(&last.path(&folder.path))?;
            if last.day == day && last.recovery == slot {
                return Ok(DailyBackup::Current);
            }
        }

        let pages: u64 = db.pragma_query_value(None, "page_count", |r| r.get(0))?;
        let size: u64 = db.pragma_query_value(None, "page_size", |r| r.get(0))?;
        let fs = rustix::fs::fstatvfs(&folder.lock)?;
        ensure!(
            fs.f_bavail.saturating_mul(fs.f_frsize)
                >= pages
                    .saturating_mul(size)
                    .saturating_mul(2)
                    .saturating_add(64 * 1024 * 1024),
            "Free space in the daily backup directory is low."
        );

        let receipt = Receipt {
            day,
            file: Id::new_v4(),
            recovery: slot,
        };
        let log = Log { db, server };
        log.backup_checked(&receipt.path(&folder.path), |copy| {
            ensure!(
                recovery(copy)? == Some(slot),
                "The recovery code changed during the backup."
            );
            if let Some(last) = last {
                continuation(&last.path(&folder.path), server, copy)?;
            }
            Ok(())
        })?;
        folder.catalog.copies.push(receipt);
        folder.store()?;
        folder.trim()?;
        Ok(DailyBackup::Saved)
    }
}
