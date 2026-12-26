#![cfg(target_os = "linux")]
//! One private Wayland display per disposable engine process.
mod display;
mod process;
use anyhow::{Result, bail, ensure};
use display::{Connection, Scene};
pub use mellow_model::Engine;
use smithay::{
    backend::renderer::pixman::PixmanRenderer,
    reexports::wayland_server::{Display, ListeningSocket},
};
use std::{
    os::unix::fs::PermissionsExt,
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, SyncSender, TrySendError},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};
use url::Url;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Size {
    width: u32,
    height: u32,
}
impl Size {
    pub fn new(width: u32, height: u32) -> Self {
        Self {
            width: width.clamp(160, 2048),
            height: height.clamp(120, 2048),
        }
    }
    fn pair(self) -> (i32, i32) {
        (self.width as i32, self.height as i32)
    }
    pub fn width(self) -> u32 {
        self.width
    }
    pub fn height(self) -> u32 {
        self.height
    }
}

/// Little-endian ARGB8888 buffers. Pixels never leave this host.
pub struct Frame {
    pub size: Size,
    pub pixels: Vec<u8>,
}
#[derive(Clone, Copy, Debug)]
pub enum Input {
    Motion(f64, f64),
    Button(u32, bool),
    Scroll(f64, f64),
    /// Linux evdev code, before the XKB offset.
    Key(u32, bool),
    Resize(Size),
}

#[derive(Default)]
struct Mailbox {
    frame: Mutex<Option<Frame>>,
    error: Mutex<Option<String>>,
    stop: AtomicBool,
    frozen: AtomicBool,
}

/// A fresh channel pair is the generation token. An old host cannot publish into
/// a replacement pane even when its application process is slow to terminate.
pub struct Host {
    state: Arc<Mailbox>,
    sender: SyncSender<Input>,
    worker: Option<JoinHandle<()>>,
    size: Size,
}

fn validate(url: &str) -> Result<()> {
    let parsed = Url::parse(url)?;
    ensure!(
        parsed.scheme() == "http"
            && parsed.host_str() == Some("127.0.0.1")
            && parsed.port().is_some()
            && parsed.username().is_empty()
            && parsed.password().is_none()
            && parsed.path().starts_with("/case/")
            && parsed.query().is_none()
            && parsed.fragment().is_none(),
        "Only local engine checks are available."
    );
    Ok(())
}

impl Host {
    pub fn launch(engine: Engine, binary: PathBuf, url: String, size: Size) -> Result<Self> {
        validate(&url)?;
        ensure!(
            matches!(engine, Engine::Gecko | Engine::Chromium),
            "This engine is unavailable on Linux."
        );
        let binary = binary.canonicalize()?;
        ensure!(binary.is_file(), "Choose an engine executable.");
        let (sender, receiver) = mpsc::sync_channel(256);
        let state = Arc::new(Mailbox::default());
        let target = Arc::clone(&state);
        let worker = thread::Builder::new()
            .name(format!("pane-{engine:?}"))
            .spawn(move || {
                if let Err(e) = run(engine, binary, url, size, &target, receiver) {
                    *target.error.lock().unwrap() = Some(e.to_string());
                }
            })?;
        Ok(Self {
            state,
            sender,
            worker: Some(worker),
            size,
        })
    }
    pub fn send(&mut self, input: Input) {
        if self.state.stop.load(Ordering::Acquire) {
            return;
        }
        if let Input::Resize(size) = input {
            if size == self.size {
                return;
            }
            self.size = size;
        }
        // Never block a GUI thread on a client. Losing a key-up could stick
        // modifiers down, so treat an overflowing queue as a failed host.
        if let Err(TrySendError::Full(_)) = self.sender.try_send(input) {
            *self.state.error.lock().unwrap() = Some("The engine stopped accepting input.".into());
            self.stop();
        }
    }
    pub fn freeze(&self, frozen: bool) {
        self.state.frozen.store(frozen, Ordering::Release)
    }
    pub fn frozen(&self) -> bool {
        self.state.frozen.load(Ordering::Acquire)
    }
    pub fn error(&self) -> Option<String> {
        self.state.error.lock().unwrap().clone().or_else(|| {
            self.worker
                .as_ref()
                .is_some_and(|w| w.is_finished())
                .then(|| "The engine stopped.".into())
        })
    }
    pub fn take_frame(&self) -> Option<Frame> {
        if self.state.stop.load(Ordering::Acquire) || self.error().is_some() {
            return None;
        }
        self.state
            .frame
            .lock()
            .unwrap()
            .take()
            .filter(|frame| frame.size == self.size)
    }
    pub fn stop(&self) {
        self.state.stop.store(true, Ordering::Release);
        self.state.frame.lock().unwrap().take();
    }
}

impl Drop for Host {
    fn drop(&mut self) {
        self.stop();
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

fn run(
    engine: Engine,
    binary: PathBuf,
    url: String,
    size: Size,
    target: &Mailbox,
    events: Receiver<Input>,
) -> Result<()> {
    let dir = tempfile::Builder::new()
        .prefix("mellow-pane-")
        .permissions(std::fs::Permissions::from_mode(0o700))
        .tempdir()?;
    let socket = ListeningSocket::bind_absolute(dir.path().join("wayland-0"))?;
    let mut display = Display::<Scene>::new()?;
    let mut handle = display.handle();
    let mut scene = Scene::new(&handle, size)?;
    let mut renderer = PixmanRenderer::new()?;
    let mut child = process::Browser::spawn(engine, &binary, &url, dir.path())?;
    let start = Instant::now();
    let mut next = start;
    let mut frozen = false;
    while !target.stop.load(Ordering::Acquire) {
        if let Some(status) = child.status()? {
            bail!("{engine:?} stopped ({status}).")
        }
        let requested = target.frozen.load(Ordering::Acquire);
        if requested != frozen {
            child.freeze(requested)?;
            frozen = requested;
        }
        while let Some(stream) = socket.accept()? {
            handle.insert_client(stream, Arc::new(Connection::default()))?;
        }
        display.dispatch_clients(&mut scene)?;
        let time = start.elapsed().as_millis() as u32;
        for input in events.try_iter().take(256) {
            scene.input(input, time)
        }
        if scene.dirty && Instant::now() >= next && !frozen {
            next = Instant::now() + Duration::from_micros(16_667);
            if let Some(frame) = scene.draw(&mut renderer, time)? {
                *target.frame.lock().unwrap() = Some(frame);
            }
        }
        display.flush_clients()?;
        match events.recv_timeout(Duration::from_millis(4)) {
            Ok(input) => scene.input(input, time),
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
            Err(mpsc::RecvTimeoutError::Timeout) => {}
        }
    }
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_a_loopback_case_url_can_reach_an_engine_process() {
        assert!(validate("http://127.0.0.1:7777/case/id/ordinary").is_ok());
        for url in [
            "https://example.com/case/id",
            "file:///etc/hosts",
            "http://127.0.0.1:2222/",
            "http://127.0.0.1:2222/case/../../admin",
            "http://a@127.0.0.1:8888/case/id",
            "http://127.0.0.1:8888/case/id?dest=example.org",
        ] {
            assert!(validate(url).is_err());
        }
    }
}
