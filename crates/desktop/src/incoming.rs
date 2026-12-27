//! Single-purpose OS handoff. A second launcher can offer one web URL to the
//! running profile. No HTTP listener, command interpreter or disk queue.
use anyhow::{Context, Result, ensure};
use mellow_address::{Destination, MAX_ADDRESS, page};
#[cfg(unix)]
use std::os::unix::net::{UnixListener, UnixStream};
use std::{
    fs,
    hash::{DefaultHasher, Hash, Hasher},
    io::{self, Read, Write},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, SyncSender},
    },
    thread,
    time::Duration,
};
#[cfg(windows)]
use uds_windows::{UnixListener, UnixStream};

const TIMEOUT: Duration = Duration::from_secs(2);
const CAPACITY: usize = 8;

#[derive(Clone)]
pub struct Sender(SyncSender<Destination>);

impl Sender {
    pub fn offer(&self, raw: &str) -> bool {
        page(raw).is_some_and(|dest| self.0.try_send(dest).is_ok())
    }
}

pub struct Inbox {
    sender: Sender,
    receiver: Receiver<Destination>,
    server: Option<Server>,
}

impl Default for Inbox {
    fn default() -> Self {
        let (sender, receiver) = mpsc::sync_channel(CAPACITY);
        Self {
            sender: Sender(sender),
            receiver,
            server: None,
        }
    }
}

impl Inbox {
    pub fn sender(&self) -> Sender {
        self.sender.clone()
    }
    pub fn receive(&self) -> Option<Destination> {
        self.receiver.try_recv().ok()
    }
    /// Called only after taking the session's exclusive writer lock.
    pub fn listen(&mut self, data: &Path, profile: Option<&Path>) -> Result<()> {
        ensure!(self.server.is_none());
        let path = endpoint(data, profile)?;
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
        let tx = self.sender();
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
        self.server = Some(Server {
            path,
            done,
            worker: Some(worker),
        });
        Ok(())
    }
}

struct Server {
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

fn endpoint(data: &Path, profile: Option<&Path>) -> Result<PathBuf> {
    let dir = data.join(".links");
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.recursive(true).create(&dir)?;
    let meta = dir.symlink_metadata()?;
    ensure!(meta.is_dir());
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let root = data.metadata()?;
        ensure!(root.mode() & 0o022 == 0 && root.uid() == meta.uid() && meta.mode() & 0o077 == 0);
    }
    Ok(dir.join(if let Some(p) = profile {
        let mut h = DefaultHasher::new();
        fs::canonicalize(p)?.hash(&mut h);
        format!("{:016x}", h.finish())
    } else {
        String::from("web")
    }))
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

/// Never retry after writing. A lost acknowledgment could otherwise open
/// the same incoming page twice.
pub fn forward(data: &Path, profile: Option<&Path>, raw: &str) -> Result<()> {
    let dest = page(raw).context("Preview needs an HTTP or HTTPS address.")?;
    let path = endpoint(data, profile)?;
    let mut attempts = 0;
    let mut stream = loop {
        match short_path(&path, |p| UnixStream::connect(p)) {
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
    stream.write_all(&(dest.url.len() as u16).to_be_bytes())?;
    stream.write_all(dest.url.as_bytes())?;
    let mut ack = [0];
    stream.read_exact(&mut ack)?;
    ensure!(ack == [1], "Close a Preview before opening more links.");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    const URL: &str = "https://example.test/a%20b#page";
    #[test]
    fn launcher_hand_off_is_bounded_private_and_disposable() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let mut inbox = Inbox::default();
        inbox.listen(root, None).unwrap();
        let path = endpoint(root, None).unwrap();
        for _ in 0..CAPACITY {
            forward(root, None, URL).unwrap();
        }
        assert!(forward(root, None, URL).is_err());
        for _ in 0..CAPACITY {
            assert_eq!(inbox.receive().unwrap().url, URL);
        }
        assert!(inbox.receive().is_none());
        drop(inbox);
        assert!(path.symlink_metadata().is_err());
        assert_eq!(fs::read_dir(path.parent().unwrap()).unwrap().count(), 0);
    }
    #[test]
    fn both_ends_validate_without_falling_back_to_search() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let mut inbox = Inbox::default();
        inbox.listen(root, None).unwrap();
        for text in [
            "file:///tmp/test",
            "data:text/html,test",
            "search",
            "https://secret@a.test",
            "https://a.test/\n",
        ] {
            assert!(forward(root, None, text).is_err());
            assert!(!inbox.sender().offer(text));
        }
        let path = endpoint(root, None).unwrap();
        for data in [b"chrome://settings".as_slice(), b"\xff", &[]] {
            let mut socket = UnixStream::connect(&path).unwrap();
            socket
                .write_all(&(data.len() as u16).to_be_bytes())
                .unwrap();
            socket.write_all(data).unwrap();
            let mut reply = [1];
            socket.read_exact(&mut reply).unwrap();
            assert_eq!(reply, [0]);
        }
        assert!(inbox.receive().is_none());
    }
    #[test]
    fn explicit_profiles_have_separate_channels() {
        let dir = tempfile::tempdir().unwrap();
        let a = dir.path().join("one");
        let b = dir.path().join("two");
        fs::write(&a, "").unwrap();
        fs::write(&b, "").unwrap();
        let mut x = Inbox::default();
        let mut y = Inbox::default();
        x.listen(dir.path(), Some(&a)).unwrap();
        y.listen(dir.path(), Some(&b)).unwrap();
        forward(dir.path(), Some(&b), URL).unwrap();
        assert_eq!(y.receive().unwrap().url, URL);
        assert!(x.receive().is_none());
    }
    #[test]
    fn cannot_replace_a_file_in_the_socket_directory() {
        let dir = tempfile::tempdir().unwrap();
        let path = endpoint(dir.path(), None).unwrap();
        fs::write(&path, "keep").unwrap();
        assert!(Inbox::default().listen(dir.path(), None).is_err());
        assert_eq!(fs::read_to_string(path).unwrap(), "keep");
    }
    #[cfg(unix)]
    #[test]
    fn long_profile_paths_work_without_a_public_alias() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("very-long-name".repeat(12));
        fs::create_dir(&path).unwrap();
        let mut inbox = Inbox::default();
        inbox.listen(&path, None).unwrap();
        forward(&path, None, URL).unwrap();
        assert_eq!(inbox.receive().unwrap().url, URL);
    }
}
