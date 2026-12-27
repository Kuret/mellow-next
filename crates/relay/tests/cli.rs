#![cfg(unix)]
use anyhow::{Result, ensure};
use mellow_relay::Log;
use std::{
    fs,
    io::{Read, Write},
    os::unix::{
        fs::{MetadataExt, PermissionsExt},
        net::UnixStream,
    },
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};

struct Server(Child);
impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[test]
fn only_private_unix_sockets_can_be_served() -> Result<()> {
    let dir = tempfile::tempdir_in("/tmp")?;
    let db = dir.path().join("relay.sqlite");
    let path = dir.path().join("relay.sock");
    Log::create(&db)?;
    let relay = |socket: &str| {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_mellow-relay"));
        cmd.arg("serve")
            .arg(&db)
            .arg(socket)
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        cmd
    };
    let address = format!("unix:{}", path.display());
    fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o755))?;
    assert!(!relay(&address).status()?.success());
    assert!(!path.exists());
    fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700))?;
    assert!(!relay("unix:relative.sock").status()?.success());
    assert!(!relay("0.0.0.0:0").status()?.success());
    fs::write(&path, "keep")?;
    assert!(!relay(&address).status()?.success());
    assert_eq!(fs::read_to_string(&path)?, "keep");
    fs::remove_file(&path)?;
    let mut server = Server(relay(&address).spawn()?);
    let start = Instant::now();
    let mut stream = loop {
        if let Ok(stream) = UnixStream::connect(&path) {
            break stream;
        }
        ensure!(start.elapsed() < Duration::from_secs(5) && server.0.try_wait()?.is_none());
        std::thread::sleep(Duration::from_millis(10));
    };
    stream.set_read_timeout(Some(Duration::from_secs(3)))?;
    stream.write_all(b"GET / HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")?;
    let mut response = String::new();
    stream.read_to_string(&mut response)?;
    assert!(response.starts_with("HTTP/1.1 404"));
    assert_eq!(fs::metadata(&path)?.mode() & 0o777, 0o600);
    assert!(!relay(&address).status()?.success());
    assert!(server.0.try_wait()?.is_none());
    Ok(())
}
