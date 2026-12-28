use super::{MAX_ADDRESS, Sender, TIMEOUT};
use anyhow::{Result, ensure};
#[cfg(unix)]
use std::os::unix::net::{UnixListener, UnixStream};
use std::{
    fs,
    io::{self, Read, Write},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::Duration,
};
#[cfg(windows)]
use uds_windows::{UnixListener, UnixStream};

pub(super) fn listen(path: PathBuf, tx: Sender) -> Result<Server> {
    if let Ok(meta) = path.symlink_metadata() {
        #[cfg(unix)]
        {
            use std::os::unix::fs::FileTypeExt;
            ensure!(meta.file_type().is_socket());
        }
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt;
            const REPARSE_POINT: u32 = 0x400;
            ensure!(!meta.is_symlink() && meta.file_attributes() & REPARSE_POINT != 0);
        }
        fs::remove_file(&path)?;
    }
    let listener = short_path(&path, |p| UnixListener::bind(p))?;
    let done = Arc::new(AtomicBool::new(false));
    let stopping = done.clone();
    let worker = thread::Builder::new()
        .name("mellow-links".into())
        .spawn(move || {
            while !stopping.load(Ordering::Acquire) {
                let (stream, _) = match listener.accept() {
                    Ok(pair) => pair,
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                    Err(_) => break,
                };
                if !stopping.load(Ordering::Acquire) {
                    let _ = receive(stream, &tx);
                }
            }
        })?;
    Ok(Server {
        path,
        done,
        worker: Some(worker),
    })
}

pub(super) struct Server {
    path: PathBuf,
    done: Arc<AtomicBool>,
    worker: Option<thread::JoinHandle<()>>,
}

impl Drop for Server {
    fn drop(&mut self) {
        self.done.store(true, Ordering::Release);
        // Wake a blocking accept without polling while the browser is idle.
        if short_path(&self.path, |p| UnixStream::connect(p)).is_ok()
            && let Some(worker) = self.worker.take()
        {
            let _ = worker.join();
        }
        let _ = fs::remove_file(&self.path);
    }
}

// A socket pathname is limited to 104 or 108 bytes. Resolve a long profile
// through a short, private directory symlink only during bind or connect.
fn short_path<T>(path: &Path, action: impl FnOnce(&Path) -> io::Result<T>) -> io::Result<T> {
    #[cfg(unix)]
    if path.as_os_str().len() >= 103 {
        let temp = tempfile::tempdir_in("/tmp")?;
        let link = temp.path().join("d");
        std::os::unix::fs::symlink(path.parent().unwrap().canonicalize()?, &link)?;
        return action(&link.join(path.file_name().unwrap()));
    }
    action(path)
}

fn receive(mut socket: UnixStream, sender: &Sender) -> io::Result<()> {
    socket.set_read_timeout(Some(TIMEOUT))?;
    socket.set_write_timeout(Some(TIMEOUT))?;
    let mut header = [0; 2];
    socket.read_exact(&mut header)?;
    let len = u16::from_be_bytes(header) as usize;
    if !(1..=MAX_ADDRESS).contains(&len) {
        return socket.write_all(&[0]);
    }
    let mut bytes = vec![0; len];
    socket.read_exact(&mut bytes)?;
    let ok = std::str::from_utf8(&bytes).is_ok_and(|s| sender.offer(s));
    socket.write_all(&[u8::from(ok)])
}

pub(super) fn send(path: &Path, url: &[u8]) -> Result<u8> {
    let mut attempts = 0;
    let mut stream = loop {
        match short_path(path, |p| UnixStream::connect(p)) {
            Ok(s) => break s,
            Err(_) if attempts < 10 => {
                attempts += 1;
                thread::sleep(Duration::from_millis(40));
            }
            Err(_) => anyhow::bail!("Couldn’t pass this link to the open browser window."),
        }
    };
    stream.set_write_timeout(Some(TIMEOUT))?;
    stream.set_read_timeout(Some(TIMEOUT))?;
    stream.write_all(&(url.len() as u16).to_be_bytes())?;
    stream.write_all(url)?;
    let mut ack = [0];
    stream.read_exact(&mut ack)?;
    Ok(ack[0])
}
