//! One writer for the complete check, including the download. The TUF
//! client owns its persistent metadata. This small, independent receipt
//! also remembers which build the selected package referred to.
use super::{Channel, Product, Release};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::fs::{self, File, OpenOptions};
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use tempfile::NamedTempFile;
use tough::Repository;

pub(super) struct Cache {
    _lock: File,
    dir: PathBuf,
    receipt: PathBuf,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Receipt {
    root: u64,
    timestamp: u64,
    snapshot: u64,
    targets: u64,
    build: u64,
    digest: String,
}

impl Receipt {
    fn accepts(&self, next: &Self) -> Result<()> {
        ensure!(
            next.root >= self.root
                && next.timestamp >= self.timestamp
                && next.snapshot >= self.snapshot
                && next.targets >= self.targets
                && next.build >= self.build,
            "The update service returned an older release."
        );
        ensure!(
            (next.build != self.build || next.digest == self.digest)
                && (next.targets != self.targets || next.build == self.build),
            "This build no longer matches the signed release."
        );
        Ok(())
    }
}

impl Cache {
    pub fn acquire(base: &Path, channel: Channel, product: Product) -> Result<Self> {
        let dir = base.join(format!("{channel}-{}", product.id()));
        let mut builder = fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        builder.recursive(true).create(&dir)?;
        let lock = OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(dir.join("update.lock"))?;
        lock.try_lock().context("Another update is in progress.")?;
        let cache = Self {
            _lock: lock,
            receipt: dir.join("verified.json"),
            dir,
        };
        builder.create(cache.metadata())?;
        Ok(cache)
    }
    pub fn metadata(&self) -> PathBuf {
        self.dir.join("metadata")
    }

    pub fn record(&self, repo: &Repository, release: &Release) -> Result<()> {
        let next = Receipt {
            root: repo.root().signed.version.get(),
            timestamp: repo.timestamp().signed.version.get(),
            snapshot: repo.snapshot().signed.version.get(),
            targets: repo.targets().signed.version.get(),
            build: release.build,
            digest: release.sha256.clone(),
        };
        match File::open(&self.receipt) {
            Ok(file) => {
                let latest: Receipt = serde_json::from_reader(file)
                    .context("The saved update record is unreadable.")?;
                latest.accepts(&next)?;
            }
            Err(e) if e.kind() == ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
        }
        let mut temp = NamedTempFile::new_in(&self.dir)?;
        serde_json::to_writer(&mut temp, &next)?;
        temp.flush()?;
        temp.as_file().sync_all()?;
        temp.persist(&self.receipt)?;
        #[cfg(unix)]
        File::open(&self.dir)?.sync_all()?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn lock_spans_the_entire_check() {
        let dir = tempfile::tempdir().unwrap();
        let acquire = || {
            Cache::acquire(
                dir.path(),
                Channel::Preview,
                Product::from_id("linux-x64").unwrap(),
            )
        };
        let client = acquire().unwrap();
        assert!(acquire().is_err());
        drop(client);
        acquire().unwrap();
    }
    #[test]
    fn a_new_signature_cannot_reassign_a_build() {
        let guard = || Receipt {
            root: 2,
            timestamp: 6,
            snapshot: 5,
            targets: 4,
            build: 100,
            digest: "a".into(),
        };
        let base = guard();
        base.accepts(&guard()).unwrap();
        for rejected in [
            Receipt { root: 1, ..guard() },
            Receipt {
                timestamp: 5,
                ..guard()
            },
            Receipt {
                snapshot: 4,
                ..guard()
            },
            Receipt {
                targets: 3,
                ..guard()
            },
            Receipt {
                build: 99,
                ..guard()
            },
            Receipt {
                build: 101,
                ..guard()
            },
            Receipt {
                digest: "b".into(),
                targets: 5,
                ..guard()
            },
        ] {
            assert!(base.accepts(&rejected).is_err());
        }
        base.accepts(&Receipt {
            build: 101,
            targets: 5,
            digest: "b".into(),
            ..guard()
        })
        .unwrap();
    }
}
