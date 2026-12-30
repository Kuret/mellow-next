//! A second launcher can activate the running window or offer one web
//! URL. No HTTP listener, command interpreter or disk queue.
use anyhow::{Context, Result, ensure};
use mellow_address::{Destination, MAX_ADDRESS, page};
use std::{
    fs,
    hash::{DefaultHasher, Hash, Hasher},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, SyncSender},
    },
    time::Duration,
};
#[cfg_attr(unix, path = "incoming/socket.rs")]
#[cfg_attr(windows, path = "incoming/pipe.rs")]
mod transport;
use transport::Server;

const TIMEOUT: Duration = Duration::from_secs(2);
const CAPACITY: usize = 8;

// The control frame is not an address. Only the local IPC transports
// recognize it. A URL from the OS always goes through page().
const ACTIVATE: &[u8] = b"\0activate";

#[derive(Clone)]
pub struct Sender {
    pages: SyncSender<Destination>,
    activate: Arc<AtomicBool>,
}

impl Sender {
    pub fn offer(&self, raw: &str) -> bool {
        page(raw).is_some_and(|dest| self.pages.try_send(dest).is_ok())
    }

    fn accept_frame(&self, bytes: &[u8]) -> bool {
        if bytes == ACTIVATE {
            self.activate.store(true, Ordering::Relaxed);
            return true;
        }
        std::str::from_utf8(bytes).is_ok_and(|s| self.offer(s))
    }
}

pub struct Inbox {
    sender: Sender,
    receiver: Receiver<Destination>,
    server: Option<Server>,
    #[cfg(any(windows, target_os = "linux"))]
    default_profile: bool,
}

impl Default for Inbox {
    fn default() -> Self {
        let (sender, receiver) = mpsc::sync_channel(CAPACITY);
        Self {
            sender: Sender {
                pages: sender,
                activate: Arc::default(),
            },
            receiver,
            server: None,
            #[cfg(any(windows, target_os = "linux"))]
            default_profile: false,
        }
    }
}

impl Inbox {
    #[cfg(any(windows, target_os = "linux"))]
    pub fn handles_default_profile(&self) -> bool {
        self.default_profile && self.server.is_some()
    }

    pub fn sender(&self) -> Sender {
        self.sender.clone()
    }
    pub fn take_activation(&self) -> bool {
        self.sender.activate.swap(false, Ordering::Relaxed)
    }

    pub fn receive(&self) -> Option<Destination> {
        self.receiver.try_recv().ok()
    }
    /// A lock forgets links nobody has seen. Nothing else may: the launcher
    /// was told they arrived and never sends them again.
    pub fn forget(&self) {
        while self.receive().is_some() {}
    }
    /// Called only after taking the session's exclusive writer lock.
    pub fn listen(&mut self, data: &Path, profile: Option<&Path>) -> Result<()> {
        ensure!(self.server.is_none());
        let path = endpoint(data, profile)?;
        self.server = Some(transport::listen(path, self.sender())?);
        #[cfg(any(windows, target_os = "linux"))]
        {
            self.default_profile = profile.is_none()
                && option_env!("MELLOW_TRIAL").is_none()
                && std::env::home_dir().is_some_and(|home| data == home.join(".mellow-next"));
        }
        Ok(())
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
    let slot = if let Some(p) = profile {
        let mut h = DefaultHasher::new();
        fs::canonicalize(p)?.hash(&mut h);
        format!("{:016x}", h.finish())
    } else {
        String::from("web")
    };
    // Avoid reusing a stale socket from the former AF_UNIX listener.
    #[cfg(windows)]
    let slot = format!("{slot}.pipe");
    Ok(dir.join(slot))
}

/// Never retry after writing. A lost acknowledgment could otherwise open
/// the same incoming page twice.
pub fn activate(data: &Path) -> Result<()> {
    let path = endpoint(data, None)?;
    ensure!(
        transport::send(&path, ACTIVATE)? == 1,
        "Couldn’t activate the open browser window."
    );
    Ok(())
}

pub fn forward(data: &Path, profile: Option<&Path>, raw: &str) -> Result<()> {
    let dest = page(raw).context("Preview needs an HTTP or HTTPS address.")?;
    let path = endpoint(data, profile)?;
    let ack = transport::send(&path, dest.url.as_bytes())?;
    ensure!(ack == 1, "Close Preview before opening more links.");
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
    fn activation_is_coalesced_without_taking_a_preview_slot() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let mut inbox = Inbox::default();
        inbox.listen(root, None).unwrap();
        let control = std::str::from_utf8(ACTIVATE).unwrap();
        assert!(!inbox.sender().offer(control));
        assert!(forward(root, None, control).is_err());
        assert!(!inbox.take_activation());
        for _ in 0..CAPACITY {
            forward(root, None, URL).unwrap();
        }
        activate(root).unwrap();
        activate(root).unwrap();
        assert!(inbox.take_activation());
        assert!(!inbox.take_activation());
        for _ in 0..CAPACITY {
            assert_eq!(inbox.receive().unwrap().url, URL);
        }
        assert!(inbox.receive().is_none());
    }

    #[test]
    fn an_accepted_link_waits_for_a_busy_window() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let mut inbox = Inbox::default();
        inbox.listen(root, None).unwrap();
        // A profile change reads nothing while it runs and may not empty
        // the queue when it ends. The launcher has already been told yes.
        forward(root, None, URL).unwrap();
        forward(root, None, URL).unwrap();
        assert_eq!(inbox.receive().unwrap().url, URL);
        // Only a lock drops what is left. The endpoint keeps listening.
        inbox.forget();
        assert!(inbox.receive().is_none());
        forward(root, None, URL).unwrap();
        assert_eq!(inbox.receive().unwrap().url, URL);
        assert!(inbox.receive().is_none());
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
            assert_eq!(transport::send(&path, data).unwrap(), 0);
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
