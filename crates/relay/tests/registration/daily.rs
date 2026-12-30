use super::{Id, Log, OWNER, Result, Ticket, owner};
use mellow_relay::DailyBackup::{self, *};
use mellow_wire::{Envelope, Header, VERSION, devices as d, recovery::Create};
use std::{
    fs,
    os::unix::fs::{PermissionsExt, symlink},
    path::{Path, PathBuf},
    time::{Duration, UNIX_EPOCH},
};
use tempfile::{TempDir, tempdir};

struct Trial {
    source: TempDir,
    root: TempDir,
    log: Log,
    issuer: Id,
    ticket: Ticket,
}

impl Trial {
    fn new() -> Result<Self> {
        let (source, log, issuer, ticket) = owner()?;
        let root = tempdir()?;
        fs::set_permissions(root.path(), fs::Permissions::from_mode(0o700))?;
        Ok(Self {
            source,
            root,
            log,
            issuer,
            ticket,
        })
    }

    fn reserve(&mut self, seed: u8) -> Result<Id> {
        let slot = Id::new_v4();
        let request = d::Request {
            version: d::VERSION,
            account: self.ticket.stream,
            action: d::Action::Reserve(Create {
                revision: Default::default(),
                slot,
                permit: [seed; 32],
                proof: [seed + 1; 32],
                card: format!("{seed:02x}").repeat(40),
                body: "b".repeat(256),
            }),
        };
        assert!(matches!(
            self.log.manage(OWNER, request)?,
            d::Reply::Reserved
        ));
        Ok(slot)
    }

    fn append(&mut self, counter: u64) -> Result<()> {
        self.log
            .append(
                self.issuer,
                self.ticket.stream,
                Envelope {
                    header: Header {
                        author: self.issuer,
                        stream: self.ticket.stream,
                        counter,
                        version: VERSION,
                        op: Id::new_v4(),
                    },
                    sealed: "x".repeat(60),
                },
            )?
            .unwrap();
        Ok(())
    }

    fn db(&self) -> PathBuf {
        self.source.path().join("relay.sqlite")
    }
    fn managed(&self) -> PathBuf {
        self.root
            .path()
            .join(format!("mellow-daily-{}", self.log.server))
    }
    fn save_at(&self, db: &Path, root: &Path, day: u64) -> Result<DailyBackup> {
        Log::daily_backup(
            db,
            self.log.server,
            root,
            UNIX_EPOCH + Duration::from_secs((20000 + day) * 86400),
        )
    }
    fn save(&self, day: u64) -> Result<DailyBackup> {
        self.save_at(&self.db(), self.root.path(), day)
    }
    fn copies(&self) -> Result<Vec<PathBuf>> {
        let mut paths = vec![];
        for entry in fs::read_dir(self.managed())? {
            let path = entry?.path();
            if path.extension().is_some_and(|s| s == "sqlite") {
                paths.push(path);
            }
        }
        paths.sort();
        Ok(paths)
    }
}

#[test]
fn needs_a_recovery_code_and_follows_replacement_on_the_same_day() -> Result<()> {
    let mut t = Trial::new()?;
    assert_eq!(t.save(1)?, NeedsRecoveryCode);
    let slot = t.reserve(8)?;
    t.append(1)?;
    assert_eq!(t.save(1)?, Saved);
    assert_eq!(t.save(1)?, Current);
    assert!(t.save(0).is_err());
    t.log.revoke(slot)?;
    assert_eq!(t.save(2)?, NeedsRecoveryCode);
    t.reserve(12)?;
    t.append(2)?;
    assert_eq!(t.save(1)?, Saved);
    let mut counts = vec![];
    for file in t.copies()? {
        assert_eq!(fs::metadata(&file)?.permissions().mode() & 0o777, 0o600);
        counts.push(Log::verify_backup(&file)?.entries);
    }
    counts.sort();
    assert_eq!(counts, [1, 2]);
    assert_eq!(t.save(2)?, Saved);
    Ok(())
}

#[test]
fn retains_seven_verified_copies_without_touching_a_manual_backup() -> Result<()> {
    let mut t = Trial::new()?;
    t.reserve(8)?;
    assert_eq!(t.save(0)?, Saved);
    let original = t.copies()?.pop().unwrap();
    let manual = t
        .managed()
        .join(format!("1980-03-01-{}.sqlite", Id::new_v4()));
    t.log.backup(&manual)?;
    let bytes = fs::read(&manual)?;
    for day in 1..=10 {
        t.append(day)?;
        assert_eq!(t.save(day)?, Saved);
        assert_eq!(t.save(day)?, Current);
    }
    assert!(!original.try_exists()?);
    assert_eq!(fs::read(&manual)?, bytes);
    let mut counts = vec![];
    for path in t.copies()? {
        if path != manual {
            counts.push(Log::verify_backup(&path)?.entries);
        }
    }
    assert_eq!(counts, [4, 5, 6, 7, 8, 9, 10]);
    drop(t.log);
    drop(t.source);
    let list = Log::list_daily_backups(t.root.path())?;
    assert_eq!(list.len(), 7);
    assert_eq!(Log::verify_backup(&list[0])?.entries, 10);
    assert!(!list.contains(&manual));
    Ok(())
}

#[test]
fn rejects_a_different_relay_a_rollback_or_a_divergent_stream() -> Result<()> {
    let mut t = Trial::new()?;
    let other = Trial::new()?;
    t.reserve(8)?;
    let branch = t.source.path().join("branch.sqlite");
    t.log.backup(&branch)?;
    t.append(1)?;
    assert_eq!(t.save(1)?, Saved);
    for source in [other.db(), branch.clone()] {
        assert!(t.save_at(&source, t.root.path(), 2).is_err());
    }
    let fork = Log::open(&branch)?;
    let mut main = std::mem::replace(&mut t.log, fork);
    t.append(1)?;
    std::mem::swap(&mut t.log, &mut main);
    assert!(t.save_at(&branch, t.root.path(), 2).is_err());
    assert_eq!(t.copies()?.len(), 1);
    assert_eq!(t.save(2)?, Saved);
    Ok(())
}

#[test]
fn damaged_or_replaced_files_do_not_displace_a_verified_copy() -> Result<()> {
    let mut t = Trial::new()?;
    t.reserve(8)?;
    for day in 1..=7 {
        assert_eq!(t.save(day)?, Saved);
    }
    let paths = t.copies()?;
    let first = fs::read(&paths[0])?;
    let newest = &paths[6];
    let healthy = fs::read(newest)?;
    fs::write(newest, b"damaged")?;
    assert!(t.save(8).is_err());
    assert_eq!(fs::read(&paths[0])?, first);
    fs::write(newest, &healthy)?;
    let original = t.source.path().join("keep.sqlite");
    fs::rename(&paths[0], &original)?;
    symlink(&original, &paths[0])?;
    assert!(t.save(8).is_err());
    assert!(paths[0].is_symlink());
    assert_eq!(fs::read(&original)?, first);
    assert_eq!(t.copies()?.len(), 8);
    fs::remove_file(&paths[0])?;
    fs::rename(original, &paths[0])?;
    assert_eq!(t.save(8)?, Current);
    assert_eq!(t.copies()?.len(), 7);
    Ok(())
}

#[test]
fn no_replacement_for_a_missing_or_malformed_index() -> Result<()> {
    let mut t = Trial::new()?;
    t.reserve(8)?;
    let redirected = t.source.path().join("symlink");
    symlink(t.root.path(), &redirected)?;
    assert!(t.save_at(&t.db(), &redirected, 0).is_err());
    fs::set_permissions(t.root.path(), fs::Permissions::from_mode(0o755))?;
    assert!(t.save(0).is_err());
    fs::set_permissions(t.root.path(), fs::Permissions::from_mode(0o700))?;
    assert_eq!(t.save(0)?, Saved);
    let folder = t.managed();
    let lock = fs::File::open(&folder)?;
    lock.try_lock()?;
    assert!(t.save(1).is_err());
    drop(lock);
    let book = folder.join("backups.json");
    let bytes = fs::read(&book)?;
    fs::write(&book, b"{")?;
    assert!(t.save(1).is_err());
    fs::remove_file(&book)?;
    assert!(Log::list_daily_backups(t.root.path()).is_err());
    assert!(!book.exists());
    assert!(t.save(1).is_err());
    assert_eq!(t.copies()?.len(), 1);
    fs::write(&book, bytes)?;
    fs::set_permissions(&book, fs::Permissions::from_mode(0o600))?;
    assert_eq!(t.save(1)?, Saved);
    Ok(())
}
