#![cfg(target_os = "linux")]
//! One private Wayland display per disposable engine process.
mod display;
mod process;
use anyhow::{Result, bail, ensure};
use display::{Connection, Scene};
pub use mellow_model::Engine;
use mellow_surface::validate;
pub use mellow_surface::{Frame, Input, Size};
use smithay::{
    backend::renderer::pixman::PixmanRenderer,
    reexports::wayland_server::{Display, ListeningSocket},
};
use std::{
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, SyncSender, TrySendError},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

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

impl Host {
    pub fn launch(engine: Engine, binary: PathBuf, url: String, size: Size) -> Result<Self> {
        validate(&url)?;
        ensure!(
            matches!(engine, Engine::Gecko | Engine::Chromium),
            "This engine is unavailable on Linux."
        );
        let binary = binary.canonicalize()?;
        ensure!(binary.is_file(), "Choose an engine executable.");
        Self::start(size, format!("pane-{engine:?}"), move |state, receiver| {
            let dir = tempfile::Builder::new()
                .prefix("mellow-pane-")
                .permissions(std::fs::Permissions::from_mode(0o700))
                .tempdir()?;
            let socket = ListeningSocket::bind_absolute(dir.path().join("wayland-0"))?;
            let child = process::Browser::spawn(engine, &binary, &url, dir.path())?;
            run(socket, size, state, receiver, Some((engine, child)))
        })
    }

    /// Bind before starting the renderer. The caller owns the temporary
    /// directory, process, control connection and all browser-level policy.
    pub fn attach(directory: &Path, size: Size) -> Result<Self> {
        let socket = ListeningSocket::bind_absolute(directory.join("wayland-0"))?;
        Self::start(size, "pane-wayland".into(), move |state, receiver| {
            run(socket, size, state, receiver, None)
        })
    }

    fn start(
        size: Size,
        label: String,
        worker: impl FnOnce(&Mailbox, Receiver<Input>) -> Result<()> + Send + 'static,
    ) -> Result<Self> {
        let (sender, receiver) = mpsc::sync_channel(256);
        let state = Arc::new(Mailbox::default());
        let target = Arc::clone(&state);
        let worker = thread::Builder::new().name(label).spawn(move || {
            if let Err(e) = worker(&target, receiver) {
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
    socket: ListeningSocket,
    size: Size,
    target: &Mailbox,
    events: Receiver<Input>,
    mut process: Option<(Engine, process::Browser)>,
) -> Result<()> {
    let mut display = Display::<Scene>::new()?;
    let mut handle = display.handle();
    let mut scene = Scene::new(&handle, size)?;
    let mut renderer = PixmanRenderer::new()?;
    let start = Instant::now();
    let mut next = start;
    let mut frozen = false;
    while !target.stop.load(Ordering::Acquire) {
        if let Some((engine, child)) = &mut process
            && let Some(status) = child.status()?
        {
            bail!("{engine:?} stopped ({status}).")
        }
        let requested = target.frozen.load(Ordering::Acquire);
        if requested != frozen {
            if let Some((_, child)) = &process {
                child.freeze(requested)?;
            }
            if !requested {
                scene.dirty = true;
            }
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
