//! The direct transport binds a TCP port only when explicitly requested.
//! Keep staging, the private key and the initial enrollment file off stdout.
use anyhow::{Context, Result, ensure};
use mellow_relay::{
    installation::{
        DirectRelay, DirectService, PORT, directory, private_file, provision_direct, renew,
    },
    serve_direct_until,
};
use mellow_wire::link::{LinkCode, ServerChange, Transport};
use rustix::fs::{CWD, RenameFlags, renameat_with};
use std::{
    fs::{self, File, Permissions},
    io::{Read, Write},
    net::{Ipv4Addr, SocketAddr},
    os::unix::fs::{DirBuilderExt, PermissionsExt},
    path::Path,
};
use tokio::{
    net::TcpListener,
    signal::unix::{SignalKind, signal},
};
use zeroize::Zeroizing;

const SETUP: &str = "setup-code.txt";

fn identify(endpoint: &str) {
    if let Some(label) = Transport::direct_label(endpoint) {
        println!("{label}");
    }
}

fn ready(dir: &Path, endpoint: &str) {
    identify(endpoint);
    println!(
        "Read {} privately. Use the code within one hour and delete the file after linking.",
        dir.join(SETUP).display()
    );
}

pub(super) fn init(dir: &Path, host: &str) -> Result<()> {
    ensure!(
        dir.file_name().is_some() && !dir.try_exists()?,
        "Choose a new directory for the direct relay."
    );
    let parent = dir
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    fs::DirBuilder::new()
        .mode(0o700)
        .recursive(true)
        .create(parent)?;
    let stage = tempfile::Builder::new()
        .prefix(".mellow-init-")
        .permissions(Permissions::from_mode(0o700))
        .tempdir_in(parent)?;
    let endpoint = provision_direct(stage.path(), host)?;
    let db = stage.path().join("relay.sqlite");
    super::setup::write_code(&db, &endpoint, &stage.path().join(SETUP), false)?;
    // Read back the pin from all three sources before publishing anything.
    DirectRelay::open(stage.path())?;
    directory(stage.path())?.sync_all()?;
    renameat_with(CWD, stage.path(), CWD, dir, RenameFlags::NOREPLACE)?;
    let _ = stage.keep();
    File::open(parent)?.sync_all()?;
    ready(dir, &endpoint);
    Ok(())
}

pub(super) fn reissue(dir: &Path) -> Result<()> {
    let home = directory(dir)?;
    // Serialize competing renewals without taking the running service's lock.
    let guard = private_file(&dir.join("endpoint"))?;
    guard
        .try_lock()
        .context("Another setup or server key change is in progress.")?;
    let mut relay = DirectRelay::open(dir)?;
    let path = dir.join(SETUP);
    if path.try_exists()? || path.is_symlink() {
        let mut old = Zeroizing::new(String::new());
        private_file(&path)?.take(1024).read_to_string(&mut old)?;
        ensure!(
            LinkCode::parse(&old).is_some_and(|code| code.endpoint == relay.endpoint
                && code.transfer_key().is_none()
                && code.stream.server == relay.log.server),
            "Move the existing file out of the way before replacing the setup code."
        );
    }
    let mut output = tempfile::NamedTempFile::new_in(dir)?;
    let code = relay.log.first_device(&relay.endpoint, true)?.encode();
    writeln!(output, "{}", code.as_str())?;
    output.as_file().sync_all()?;
    output.persist(&path)?;
    home.sync_all()?;
    ready(dir, &relay.endpoint);
    Ok(())
}

// A scratch image has no shell or rm. Let the operator remove just the
// bootstrap file after a successful enrollment, even on a read-only image.
pub(super) fn finish(dir: &Path) -> Result<()> {
    let home = directory(dir)?;
    let guard = private_file(&dir.join("endpoint"))?;
    guard
        .try_lock()
        .context("Another setup or server key change is in progress.")?;
    let relay = DirectRelay::open(dir)?;
    let path = dir.join(SETUP);
    let mut raw = Zeroizing::new(String::new());
    private_file(&path)?.take(1024).read_to_string(&mut raw)?;
    let code = LinkCode::parse(&raw).context("The setup file is invalid.")?;
    ensure!(
        code.transfer_key().is_none() && relay.log.first_device_joined(code.ticket())?,
        "Link the first device before removing its setup file."
    );
    fs::remove_file(path)?;
    home.sync_all()?;
    Ok(())
}

pub(super) async fn replace(dir: &Path, host: Option<&str>) -> Result<()> {
    let relay = renew(dir, host).await?;
    identify(&relay.endpoint);
    println!(
        "The server key has changed. Use server-qr or server-code to update each linked device."
    );
    Ok(())
}

pub(super) fn labels(relay: &DirectRelay, change: &ServerChange) -> Result<String> {
    let current = Transport::direct_label(&relay.endpoint).context("Invalid direct address.")?;
    Ok(format!(
        "Previous server ID {}\n{current}",
        change.previous_id()
    ))
}

pub(super) fn code(dir: &Path, previous: Option<&str>) -> Result<()> {
    let relay = DirectRelay::open(dir)?;
    let change = relay.log.server_change(&relay.endpoint, previous)?;
    eprintln!("{}", labels(&relay, &change)?);
    println!("{}", change.encode());
    Ok(())
}

pub(super) async fn serve(dir: &Path, listen: Option<&str>, daily: Option<&Path>) -> Result<()> {
    let address = match listen {
        Some(s) => s
            .parse::<SocketAddr>()
            .context("Use an IP address and port for the listener.")?,
        None => (Ipv4Addr::UNSPECIFIED, PORT).into(),
    };
    let service = DirectService::lock(dir)?;
    let mut relay = service.load()?;
    // A scratch container runs the relay as PID 1. Linux ignores its
    // default termination signal, so explicitly handle docker stop here.
    let mut stop = signal(SignalKind::terminate())?;
    let mut interrupt = signal(SignalKind::interrupt())?;
    let listener = TcpListener::bind(address).await?;
    crate::daily::watch(&relay.log, &dir.join("relay.sqlite"), daily);
    identify(&relay.endpoint);
    println!(
        "Mellow relay listening with mutual TLS on {}",
        listener.local_addr()?
    );
    loop {
        tokio::select! {
            result = serve_direct_until(&listener, relay.log, relay.identity,service.wait_for_change()) => result?,
            _ = stop.recv() => return Ok(()),
            _ = interrupt.recv() => return Ok(()),
        }
        relay = service.load()?;
        identify(&relay.endpoint);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::{MetadataExt, symlink};

    #[test]
    fn private_atomic_setup_can_renew_without_starting_another_server() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path().join("private");
        let dir = root.join("data");
        assert!(init(&dir, "https://relay.example/password").is_err());
        assert!(!dir.exists() && fs::read_dir(&root)?.next().is_none());
        init(&dir, "relay.example")?;
        assert!(init(&dir, "other.test").is_err());
        for path in [&root, &dir] {
            assert_eq!(fs::metadata(path)?.mode() & 0o777, 0o700);
        }
        let path = dir.join(SETUP);
        let read = || LinkCode::parse(&fs::read_to_string(&path).unwrap()).unwrap();
        assert!(finish(&dir).is_err());
        let initial = read();
        assert!(
            initial
                .endpoint
                .starts_with("wss://relay.example:8443/v1/direct/")
        );
        let guard = directory(&dir)?;
        guard.try_lock()?;
        reissue(&dir)?;
        assert_eq!(initial.stream, read().stream);
        assert!(initial.ticket() != read().ticket());
        let target = root.join("other");
        fs::rename(&path, &target)?;
        symlink(&target, &path)?;
        assert!(reissue(&dir).is_err());
        fs::remove_file(&path)?;
        reissue(&dir)?;
        let locked = private_file(&dir.join("endpoint"))?;
        locked.try_lock()?;
        assert!(reissue(&dir).is_err());
        drop(locked);
        fs::write(&path, b"stay")?;
        assert!(reissue(&dir).is_err());
        assert_eq!(fs::read(path)?, b"stay");
        Ok(())
    }

    #[tokio::test]
    async fn one_listener_per_directory() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let dir = tmp.path().join("data");
        init(&dir, "relay.example:9944")?;
        let guard = directory(&dir)?;
        guard.try_lock()?;
        let result = tokio::time::timeout(
            std::time::Duration::from_secs(2),
            serve(&dir, Some("127.0.0.1:0"), None),
        )
        .await?;
        assert!(result.is_err());
        Ok(())
    }
}
