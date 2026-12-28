//! Windows AF_UNIX paths can run out of room in the user's home directory.
//! Use an OS-local pipe instead. Its name routes messages; it is not proof
//! of identity. Check the account and executable at each end before writing.
use super::{MAX_ADDRESS, Sender, TIMEOUT};
use anyhow::{Context, Result};
use std::{
    fs::{File, OpenOptions},
    hash::{DefaultHasher, Hash, Hasher},
    os::windows::{fs::OpenOptionsExt, io::AsRawHandle},
    path::{Path, PathBuf},
    thread,
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::windows::named_pipe::{ClientOptions, NamedPipeServer, ServerOptions},
    runtime::{Builder, Runtime},
    sync::{Semaphore, oneshot},
    time::{sleep, timeout},
};
use windows_sys::Win32::UI::WindowsAndMessaging::AllowSetForegroundWindow;

#[path = "pipe/peer.rs"]
mod peer;

fn name(path: &Path) -> Result<String> {
    let dir = path
        .parent()
        .context("Missing profile directory.")?
        .canonicalize()?;
    let mut hash = DefaultHasher::new();
    dir.hash(&mut hash);
    path.file_name().hash(&mut hash);
    Ok(format!(
        r"\\.\pipe\Mellow.Next.Preview.v1.{:016x}",
        hash.finish()
    ))
}

fn runtime() -> std::io::Result<Runtime> {
    Builder::new_current_thread()
        .enable_io()
        .enable_time()
        .build()
}

pub(super) struct Server {
    stop: Option<oneshot::Sender<()>>,
    worker: Option<thread::JoinHandle<()>>,
    _lease: File,
}

impl Drop for Server {
    fn drop(&mut self) {
        self.stop.take();
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

pub(super) fn listen(path: PathBuf, sender: Sender) -> Result<Server> {
    // Even if FILE_FLAG_FIRST_PIPE_INSTANCE is unsupported, never create
    // two listeners for this profile. A crash releases this empty marker.
    let lease = OpenOptions::new()
        .create_new(true)
        .write(true)
        .share_mode(0)
        .custom_flags(windows_sys::Win32::Storage::FileSystem::FILE_FLAG_DELETE_ON_CLOSE)
        .open(&path)?;
    let name = name(&path)?;
    let rt = runtime()?;
    let mut options = ServerOptions::new();
    options
        .reject_remote_clients(true)
        .first_pipe_instance(true);
    let mut listener = {
        let _guard = rt.enter();
        options.create(&name)?
    };
    options.first_pipe_instance(false);
    let (stop, closed) = oneshot::channel();
    let worker = thread::Builder::new()
        .name("mellow-links".into())
        .spawn(move || {
            rt.block_on(async move {
                let serve = async move {
                    let permits = std::sync::Arc::new(Semaphore::new(super::CAPACITY));
                    loop {
                        let connected = listener.connect().await.is_ok();
                        // Create the next instance before dropping the old one.
                        // Each request gets fresh buffers and a bounded lifetime.
                        let Ok(next) = options.create(&name) else {
                            break;
                        };
                        let stream = std::mem::replace(&mut listener, next);
                        if connected {
                            if let Ok(permit) = permits.clone().try_acquire_owned() {
                                let sender = sender.clone();
                                tokio::spawn(async move {
                                    let _permit = permit;
                                    let _ = timeout(TIMEOUT, receive(stream, &sender)).await;
                                });
                            }
                        } else {
                            // A launcher can exit before the server sees it.
                            sleep(Duration::from_millis(40)).await;
                        }
                    }
                };
                tokio::select! {
                    _ = closed => (),
                    _ = serve => (),
                }
            });
        })?;
    Ok(Server {
        stop: Some(stop),
        worker: Some(worker),
        _lease: lease,
    })
}

async fn receive(mut stream: NamedPipeServer, sender: &Sender) -> Result<()> {
    peer::client(stream.as_raw_handle())?;
    let len = stream.read_u16().await? as usize;
    let ok = if (1..=MAX_ADDRESS).contains(&len) {
        let mut bytes = vec![0; len];
        stream.read_exact(&mut bytes).await?;
        std::str::from_utf8(&bytes).is_ok_and(|s| sender.offer(s))
    } else {
        false
    };
    stream.write_u8(u8::from(ok)).await?;
    // Give the launcher time to read its receipt before the OS tears the
    // pipe down. A disconnected launcher can't cause a second delivery.
    let _ = stream.read_u8().await;
    Ok(())
}

pub(super) fn send(path: &Path, url: &[u8]) -> Result<u8> {
    let name = name(path)?;
    runtime()?.block_on(async {
        timeout(TIMEOUT, async {
            let mut stream = loop {
                // ClientOptions uses SECURITY_IDENTIFICATION and never grants
                // the pipe owner the right to impersonate the new process.
                if let Ok(stream) = ClientOptions::new().open(&name) {
                    break stream;
                }
                sleep(Duration::from_millis(40)).await;
            };
            let pid = peer::server(stream.as_raw_handle())?;
            // SAFETY: Use the PID of the verified receiving instance only.
            // If Windows doesn't grant focus, the offer still reaches it.
            unsafe { AllowSetForegroundWindow(pid) };
            stream.write_u16(url.len().try_into()?).await?;
            stream.write_all(url).await?;
            let reply = stream.read_u8().await?;
            let _ = stream.write_u8(0).await;
            Ok::<_, anyhow::Error>(reply)
        })
        .await
        .context("Couldn’t pass this link to the open browser window.")?
    })
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::incoming::{Inbox, endpoint, forward};
    use std::{env, fs, process::Command};

    const URL: &str = "https://example.test/preview#local";
    const CHILD: &str = "MELLOW_PIPE_CHILD_TEST";

    #[test]
    fn only_a_launcher_from_this_installation_can_send_a_link() {
        let own = env::current_exe().unwrap();
        if let Some(dir) = env::var_os(CHILD) {
            let path = PathBuf::from(dir);
            let accepted = forward(&path, None, URL).is_ok();
            assert_eq!(accepted, own.file_name().unwrap() != "another.exe");
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let other = dir.path().join("another.exe");
        fs::copy(&own, &other).unwrap();
        let mut inbox = Inbox::default();
        inbox.listen(dir.path(), None).unwrap();
        assert!(Inbox::default().listen(dir.path(), None).is_err());
        for exe in [&other, &own] {
            let child = Command::new(exe)
                .env(CHILD, dir.path())
                .args(["--exact","incoming::transport::tests::only_a_launcher_from_this_installation_can_send_a_link"])
                .output()
                .unwrap();
            assert!(
                child.status.success(),
                "{}",
                String::from_utf8_lossy(&child.stdout)
            );
            if exe == &other {
                assert!(inbox.receive().is_none());
            }
        }
        assert_eq!(inbox.receive().unwrap().url, URL);
        assert!(inbox.receive().is_none());
    }

    #[test]
    fn a_disconnected_launcher_does_not_disable_future_offers() {
        let dir = tempfile::tempdir().unwrap();
        let mut inbox = Inbox::default();
        inbox.listen(dir.path(), None).unwrap();
        let path = endpoint(dir.path(), None).unwrap();
        for _ in 0..5 {
            let client = runtime().unwrap();
            let guard = client.enter();
            drop(ClientOptions::new().open(name(&path).unwrap()).unwrap());
            drop(guard);
            drop(client);
            forward(dir.path(), None, URL).unwrap();
            assert_eq!(inbox.receive().unwrap().url, URL);
        }
    }
}
