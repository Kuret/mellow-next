#![cfg(target_os = "linux")]
//! One private Wayland display per disposable engine process.
mod display;
mod process;
mod profile;
use anyhow::{Result, bail, ensure};
use display::{Connection, Scene};
pub use mellow_model::Engine;
use mellow_surface::validate;
pub use mellow_surface::{Frame, Input, Size};
use nix::{
    errno::Errno,
    poll::{PollFd, PollFlags, PollTimeout, poll},
    sys::eventfd::{EfdFlags, EventFd},
};
pub use profile::{Profile, Viewport};
use smithay::{
    backend::renderer::pixman::PixmanRenderer,
    reexports::wayland_server::{Display, ListeningSocket},
};
use std::{
    os::{fd::AsFd, unix::fs::PermissionsExt},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, SyncSender, TrySendError},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

struct Mailbox {
    input: EventFd,
    host: Option<thread::Thread>,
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
        Self::start(
            size,
            format!("pane-{engine:?}"),
            None,
            move |state, receiver| {
                let dir = tempfile::Builder::new()
                    .prefix("mellow-pane-")
                    .permissions(std::fs::Permissions::from_mode(0o700))
                    .tempdir()?;
                let socket = ListeningSocket::bind_absolute(dir.path().join("wayland-0"))?;
                let child = process::Browser::spawn(engine, &binary, &url, dir.path())?;
                run(socket, size, state, receiver, Some((engine, child)), None)
            },
        )
    }

    /// Bind before starting the renderer. The caller owns the temporary
    /// directory, process, control connection and all browser-level policy.
    pub fn attach(directory: &Path, size: Size) -> Result<Self> {
        let socket = ListeningSocket::bind_absolute(directory.join("wayland-0"))?;
        Self::start(
            size,
            "pane-wayland".into(),
            Some(thread::current()),
            move |state, receiver| run(socket, size, state, receiver, None, None),
        )
    }

    fn start(
        size: Size,
        label: String,
        host: Option<thread::Thread>,
        worker: impl FnOnce(&Mailbox, Receiver<Input>) -> Result<()> + Send + 'static,
    ) -> Result<Self> {
        let (sender, receiver) = mpsc::sync_channel(256);
        let state = Arc::new(Mailbox {
            input: EventFd::from_flags(EfdFlags::EFD_CLOEXEC | EfdFlags::EFD_NONBLOCK)?,
            host,
            frame: Mutex::new(None),
            error: Mutex::new(None),
            stop: AtomicBool::new(false),
            frozen: AtomicBool::new(false),
        });
        let target = Arc::clone(&state);
        let worker = thread::Builder::new().name(label).spawn(move || {
            if let Err(e) = worker(&target, receiver) {
                *target.error.lock().unwrap() = Some(e.to_string());
                if let Some(host) = &target.host {
                    host.unpark();
                }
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
        } else {
            self.notify();
        }
    }
    fn notify(&self) {
        // Eventfd coalesces bursts. EAGAIN means the fd is already readable.
        while self.state.input.write(1) == Err(Errno::EINTR) {}
    }
    pub fn freeze(&self, frozen: bool) {
        self.state.frozen.store(frozen, Ordering::Release);
        self.notify();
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
        self.notify();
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
    profile: Option<(String, Arc<profile::Channels>)>,
) -> Result<()> {
    let mut display = Display::<Scene>::new()?;
    let mut handle = display.handle();
    let mut scene = Scene::new(&handle, size)?;
    if let Some((namespace, channels)) = &profile {
        scene.share(namespace.clone());
        if let Some(path) = &channels.render_node {
            scene.accelerate(&handle, path);
        }
    }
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
        if let Some((_, channels)) = &profile
            && let Some(signal) = scene.arrange(channels, time)
        {
            display.flush_clients()?;
            let _ = signal.try_send(());
        }
        for input in events.try_iter().take(256) {
            scene.input(input, time)
        }
        if scene.dirty && Instant::now() >= next && !frozen {
            next = Instant::now() + Duration::from_micros(16_667);
            if let Some((_, channels)) = &profile {
                if scene.compose_windows(&mut renderer, time, channels)?
                    && let Some(host) = &target.host
                {
                    host.unpark();
                }
            } else if let Some(frame) = scene.draw(&mut renderer, time)? {
                *target.frame.lock().unwrap() = Some(frame);
                if let Some(host) = &target.host {
                    host.unpark();
                }
            }
        }
        display.flush_clients()?;

        // Sleep until a client connects or commits, a frame is due, or the
        // host changes state. Only a child we own here needs a periodic
        // process check. The attached Gecko backend has its own supervisor.
        let timeout = if scene.dirty && !frozen {
            let micros = next.saturating_duration_since(Instant::now()).as_micros();
            PollTimeout::from(micros.div_ceil(1000).min(17) as u16)
        } else if process.is_some() {
            PollTimeout::from(200_u16)
        } else {
            PollTimeout::NONE
        };
        let mut fds = [
            PollFd::new(target.input.as_fd(), PollFlags::POLLIN),
            PollFd::new(socket.as_fd(), PollFlags::POLLIN),
            PollFd::new(display.as_fd(), PollFlags::POLLIN),
        ];
        match poll(&mut fds, timeout) {
            Err(Errno::EINTR) => continue,
            Err(e) => return Err(e.into()),
            Ok(_) if fds[0].any().unwrap_or(false) => {
                while target.input.read() == Err(Errno::EINTR) {}
            }
            Ok(_) => {}
        }
    }
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn idle_private_display_wakes_to_stop_without_a_client() -> Result<()> {
        let home = tempfile::tempdir()?;
        let path = home.path().to_owned();
        let (done, completion) = mpsc::channel();
        let thread = thread::spawn(move || -> Result<()> {
            let mut display = Host::attach(&path, Size::new(700, 500))?;
            display.freeze(true);
            display.send(Input::Resize(Size::new(320, 480)));
            display.freeze(false);
            thread::sleep(Duration::from_millis(40));
            ensure!(display.error().is_none());
            drop(display);
            done.send(())?;
            Ok(())
        });
        completion.recv_timeout(Duration::from_secs(3))?;
        thread.join().unwrap()?;
        ensure!(!home.path().join("wayland-0").exists());
        Ok(())
    }
}
