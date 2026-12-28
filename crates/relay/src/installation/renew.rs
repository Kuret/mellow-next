//! Local handoff from the administrator to the process holding the
//! directory lock. A published request is durable and fully replayable.
//! No request to change a key is ever accepted on a network socket.
use super::*;
use mellow_wire::link::{MAX_CODE, ServerChange};
use std::{fs::TryLockError, path::PathBuf, time::Duration};
use tempfile::NamedTempFile;

const NEXT: &str = "next-key";

pub(super) fn pending(dir: &Path) -> Result<bool> {
    match fs::symlink_metadata(dir.join(NEXT)) {
        Ok(meta) => {
            private(meta, false)?;
            Ok(true)
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(err) => Err(err.into()),
    }
}

fn stage(dir: &Path, authority: Option<&str>) -> Result<ServerChange> {
    let home = directory(dir)?;
    let guard = private_file(&dir.join(ADDRESS))?;
    guard
        .try_lock()
        .context("Another setup or server key change is in progress.")?;
    let relay = DirectRelay::open(dir)?;
    relay.log.can_renew()?;
    let mut seed = Zeroizing::new([0u8; 32]);
    OsRng.try_fill_bytes(seed.as_mut())?;
    let identity = Identity::from_seed(&seed)?;
    let addr = match authority {
        Some(host) => endpoint(host, &identity)?,
        None => {
            // An omitted port in a canonical wss URL denotes 443. Preserve
            // it even though a new relay listens on 8443 by default.
            let (origin, _) = relay
                .endpoint
                .strip_prefix("wss://")
                .and_then(|s| s.split_once('/'))
                .context("Invalid direct address.")?;
            Transport::direct_endpoint(origin, identity.fingerprint())
                .context("Invalid direct address.")?
        }
    };
    let change = ServerChange::new(relay.log.account()?, relay.identity.fingerprint(), &addr)
        .context("Invalid server key change.")?;
    let mut file = NamedTempFile::new_in(dir)?;
    file.write_all(seed.as_ref())?;
    writeln!(file, "{}", relay.endpoint)?;
    writeln!(file, "{}", change.encode())?;
    file.as_file().sync_all()?;
    file.persist_noclobber(dir.join(NEXT))?;
    home.sync_all()?;
    Ok(change)
}

pub struct DirectService {
    home: File,
    dir: PathBuf,
}

impl DirectService {
    fn acquire(dir: &Path) -> Result<Option<Self>> {
        let home = directory(dir)?;
        match home.try_lock() {
            Ok(()) => Ok(Some(Self {
                home,
                dir: dir.to_owned(),
            })),
            Err(TryLockError::WouldBlock) => Ok(None),
            Err(error) => Err(error.into()),
        }
    }

    pub fn lock(dir: &Path) -> Result<Self> {
        Self::acquire(dir)?.context("This relay is already running.")
    }

    pub async fn wait_for_change(&self) -> Result<()> {
        loop {
            tokio::time::sleep(Duration::from_millis(500)).await;
            if pending(&self.dir)? {
                return Ok(());
            }
        }
    }

    pub fn load(&self) -> Result<DirectRelay> {
        self.resume(|_| Ok(()))
    }

    // The test callback simulates loss of the process at each durable
    // boundary. A restart can only finish the exact published change.
    fn resume(&self, after: impl Fn(Step) -> Result<()>) -> Result<DirectRelay> {
        let dir = &self.dir;
        let home = directory(dir)?.metadata()?;
        let locked = self.home.metadata()?;
        ensure!(
            home.dev() == locked.dev() && home.ino() == locked.ino(),
            "The relay directory changed."
        );
        if !pending(dir)? {
            return DirectRelay::read(dir);
        }
        let mut file = private_file(&dir.join(NEXT))?;
        let mut seed = Zeroizing::new([0u8; 32]);
        file.read_exact(seed.as_mut())?;
        let identity = Identity::from_seed(&seed)?;
        let mut fields = Zeroizing::new(String::new());
        let invalid = "The pending server key does not match this relay.";
        let limit = 384 + MAX_CODE + 2;
        file.take((limit + 1) as u64).read_to_string(&mut fields)?;
        ensure!(fields.len() <= limit, invalid);
        let (from, encoded) = fields
            .strip_suffix('\n')
            .and_then(|s| s.split_once('\n'))
            .context(invalid)?;
        let change = ServerChange::parse(encoded).context(invalid)?;
        ensure!(change.encode() == encoded && from.len() <= 384, invalid);
        let Some(Transport::Direct(previous)) = Transport::parse(from) else {
            anyhow::bail!(invalid)
        };
        let db = dir.join(DATABASE);
        private_file(&db)?;
        let mut log = Log::open(&db)?;
        let account = log.account()?;
        let next = change.destination(account, from).context(invalid)?;
        let target = identity.fingerprint();
        ensure!(
            Transport::parse(next) == Some(Transport::Direct(target)),
            invalid
        );
        // Never overwrite unrelated, missing or linked files. If the
        // database committed already, either file may still be the old one.
        let mut installed = Zeroizing::new([0u8; 32]);
        let mut current = private_file(&dir.join(KEY))?;
        ensure!(current.metadata()?.len() == 32, invalid);
        current.read_exact(installed.as_mut())?;
        let active = Identity::from_seed(&installed)?.fingerprint();
        let mut location = String::new();
        private_file(&dir.join(ADDRESS))?
            .take(386)
            .read_to_string(&mut location)?;
        let saved = location.strip_suffix('\n').unwrap_or(&location);
        let committed = log.transport()? == Transport::Direct(target);
        ensure!(
            (active == previous || committed && active == target)
                && (saved == from || committed && saved == next),
            invalid
        );
        self.home.sync_all()?;
        log.replace_pin(account, previous, target)?;
        after(Step::Database)?;
        let replace = |name: &str, bytes: &[u8]| -> Result<()> {
            let mut out = NamedTempFile::new_in(dir)?;
            out.write_all(bytes)?;
            out.as_file().sync_all()?;
            out.persist(dir.join(name))?;
            self.home.sync_all()?;
            Ok(())
        };
        if active != target {
            replace(KEY, seed.as_ref())?;
        }
        after(Step::Key)?;
        if saved != next {
            replace(ADDRESS, format!("{next}\n").as_bytes())?;
        }
        after(Step::Endpoint)?;
        let ready = DirectRelay::read(dir)?;
        ensure!(
            ready.endpoint == next && ready.log.server_change(next, None)? == change,
            invalid
        );
        fs::remove_file(dir.join(NEXT))?;
        self.home.sync_all()?;
        Ok(ready)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Step {
    Database,
    Key,
    Endpoint,
}

/// Called only by the local operator. The listener holding the directory
/// lock drains the old TLS generation. If stopped, the CLI takes over.
pub async fn renew(dir: &Path, authority: Option<&str>) -> Result<DirectRelay> {
    let change = stage(dir, authority)?;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(12);
    while pending(dir)? {
        if let Some(service) = DirectService::acquire(dir)? {
            service.load()?;
            break;
        }
        ensure!(
            tokio::time::Instant::now() < deadline,
            "A server key change is pending. Restart the relay to finish it."
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let relay = DirectRelay::open(dir)?;
    ensure!(
        relay.log.server_change(&relay.endpoint, None)? == change,
        "The server key changed again. Check the current server ID."
    );
    Ok(relay)
}
#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::{PermissionsExt, symlink};
    use tempfile::TempDir;

    fn original() -> Result<(TempDir, String)> {
        let temp = tempfile::tempdir()?;
        let dir = temp.path();
        fs::set_permissions(dir, fs::Permissions::from_mode(0o700))?;
        let url = provision_direct(dir, "sync.test:443")?;
        let mut db = Log::create(&dir.join(DATABASE))?;
        let first = db.first_device(&url, false)?.ticket();
        assert!(stage(dir, None).is_err());
        assert!(!pending(dir)?);
        db.add_test_device(first)?;
        Ok((temp, url))
    }

    #[tokio::test]
    async fn offline_rotation_preserves_the_public_origin_and_membership() -> Result<()> {
        let (temp, url) = original()?;
        let dir = temp.path();
        assert!(renew(dir, Some("https://server.example")).await.is_err());
        assert!(!pending(dir)?);
        let old_key = fs::read(dir.join(KEY))?;
        let old_addr = fs::read(dir.join(ADDRESS))?;
        let new = renew(dir, None).await?;
        assert_ne!(new.endpoint, url);
        assert!(new.endpoint.starts_with("wss://sync.test/v1/direct/"));
        assert!(new.log.authenticate(&[22; 32])?.is_some());
        assert!(private_file(&dir.join(KEY)).is_ok());
        assert!(private_file(&dir.join(ADDRESS)).is_ok());
        let next_key = fs::read(dir.join(KEY))?;
        assert_ne!(next_key, old_key);
        let backup = dir.join("backup");
        new.log.backup(&backup)?;
        let bytes = fs::read(backup)?;
        assert!(!bytes.windows(32).any(|s| s == old_key || s == next_key));
        fs::write(dir.join(KEY), old_key)?;
        fs::write(dir.join(ADDRESS), old_addr)?;
        assert!(DirectService::lock(dir)?.load().is_err());
        Ok(())
    }

    #[test]
    fn restart_finishes_each_durable_step_without_reverting_the_key() -> Result<()> {
        for cut in [Step::Database, Step::Key, Step::Endpoint] {
            let (temp, url) = original()?;
            let dir = temp.path();
            let service = DirectService::lock(dir)?;
            let previous = service.load()?;
            let account = previous.log.account()?;
            assert!(DirectService::lock(dir).is_err());
            let expected = stage(dir, Some("next.test:8444"))?;
            let next = expected.destination(account, &url).unwrap();
            assert!(next.starts_with("wss://next.test:8444/"));
            assert!(pending(dir)?);
            assert!(stage(dir, None).is_err());
            assert!(DirectRelay::open(dir).is_err());
            let result = service.resume(|step| {
                ensure!(cut != step, "interrupted");
                Ok(())
            });
            assert_eq!(result.err().unwrap().to_string(), "interrupted");
            drop(service);
            assert!(DirectRelay::open(dir).is_err());
            assert!(stage(dir, None).is_err());
            let service = DirectService::lock(dir)?;
            let ready = service.load()?;
            assert_eq!(ready.endpoint, next);
            assert_eq!(service.load()?.endpoint, next);
            assert!(ready.log.server_change(next, None)? == expected);
            assert_eq!(
                previous.log.transport()?,
                Transport::Direct(ready.identity.fingerprint())
            );
            assert!(ready.log.authenticate(&[22; 32])?.is_some());
            assert!(!pending(dir)?);
        }
        Ok(())
    }

    #[test]
    fn reject_malformed_foreign_or_linked_requests_before_commit() -> Result<()> {
        let (temp, _) = original()?;
        let dir = temp.path();
        let db = DirectRelay::open(dir)?;
        let pin = Transport::Direct(db.identity.fingerprint());
        let path = dir.join(NEXT);
        let service = DirectService::lock(dir)?;
        let other = original()?.0;
        stage(other.path(), None)?;
        stage(dir, None)?;
        let good = fs::read(&path)?;
        let mut wrong = good.clone();
        wrong[0] ^= 1;
        for data in [
            fs::read(other.path().join(NEXT))?,
            wrong,
            good[..31].to_vec(),
            good[0..good.len() - 1].to_vec(),
            [&good[..], b"\n"].concat(),
            [&good[..], &[b' '; 1200]].concat(),
        ] {
            fs::write(&path, data)?;
            assert!(service.load().is_err());
            assert_eq!(db.log.transport()?, pin);
        }
        fs::write(&path, &good)?;
        let link = dir.join("other");
        fs::hard_link(&path, &link)?;
        assert!(service.load().is_err());
        fs::remove_file(&path)?;
        symlink(&link, &path)?;
        assert!(service.load().is_err());
        fs::remove_file(&path)?;
        fs::rename(&link, &path)?;
        let key = dir.join(KEY);
        fs::rename(&key, &link)?;
        symlink(&link, &key)?;
        assert!(service.load().is_err());
        assert_eq!(db.log.transport()?, pin);
        fs::remove_file(key)?;
        fs::rename(link, dir.join(KEY))?;
        service.load()?;
        assert_ne!(db.log.transport()?, pin);
        Ok(())
    }

    #[tokio::test]
    async fn concurrent_admins_publish_only_one_request() -> Result<()> {
        let (temp, _) = original()?;
        let dir = temp.path();
        let service = DirectService::lock(dir)?;
        let requested = async {
            let (a, b) = tokio::join!(renew(dir, None), renew(dir, Some("other.test")));
            assert_ne!(a.is_ok(), b.is_ok());
            Ok::<_, anyhow::Error>(a.or(b)?.endpoint)
        };
        let listener = async {
            service.wait_for_change().await?;
            Ok::<_, anyhow::Error>(service.load()?.endpoint)
        };
        let (answer, live) = tokio::try_join!(requested, listener)?;
        assert_eq!(answer, live);
        Ok(())
    }
}
