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
    poll::{PollFd, PollFlags, ppoll},
    sys::{
        eventfd::{EfdFlags, EventFd},
        time::TimeSpec,
    },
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

const FRAME: Duration = Duration::from_nanos(16_666_667);

struct Mailbox {
    input: EventFd,
    host: Option<thread::Thread>,
    frame: Mutex<Option<Frame>>,
    error: Mutex<Option<String>>,
    stop: AtomicBool,
    frozen: AtomicBool,
    settle: AtomicBool,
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
            settle: AtomicBool::new(false),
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
    /// Show the current image again, even if the size stays the same.
    pub fn settle(&self) {
        self.state.settle.store(true, Ordering::Release);
        self.notify();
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
    // One clock for when clients may draw and a floor between two images of
    // a client that ignores it.
    let mut tick = start;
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
                scene.waiting = true;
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
        let now = Instant::now();
        if scene.waiting && now >= tick && !frozen {
            scene.tick(time);
            // Keep the beat after a late wakeup, but never catch up.
            tick = (tick + FRAME).max(now + FRAME / 2);
        }
        if target.settle.swap(false, Ordering::AcqRel) {
            scene.settle();
        }
        if let Some(hold) = scene.hold
            && scene.dirty
        {
            next = next.max(hold);
            if now >= next {
                scene.hold = None;
            }
        }
        if scene.dirty && now >= next && !frozen {
            next = now + if scene.settling() { FRAME } else { FRAME / 4 };
            if let Some((_, channels)) = &profile {
                if scene.compose_windows(&mut renderer, channels)?
                    && let Some(host) = &target.host
                {
                    host.unpark();
                }
            } else if let Some(frame) = scene.draw(&mut renderer)? {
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
        let due = [(scene.waiting, tick), (scene.dirty, next)]
            .into_iter()
            .filter_map(|(pending, due)| (pending && !frozen).then_some(due))
            .min();
        // A whole number of milliseconds would add up to a slower beat.
        let timeout = match due {
            Some(due) => Some(due.saturating_duration_since(Instant::now())),
            None => process.is_some().then_some(Duration::from_millis(200)),
        };
        let mut fds = [
            PollFd::new(target.input.as_fd(), PollFlags::POLLIN),
            PollFd::new(socket.as_fd(), PollFlags::POLLIN),
            PollFd::new(display.as_fd(), PollFlags::POLLIN),
        ];
        match ppoll(&mut fds, timeout.map(TimeSpec::from), None) {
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

    #[test]
    fn asking_for_the_next_turn_costs_no_image() -> Result<()> {
        let home = tempfile::tempdir()?;
        let size = Size::new(320, 200);
        let display = Host::attach(home.path(), size)?;
        let mut client = client::Window::open(&home.path().join("wayland-0"), size)?;
        let frame = |limit: u64| {
            let until = Instant::now() + Duration::from_millis(limit);
            loop {
                let frame = display.take_frame();
                if frame.is_some() || Instant::now() > until {
                    return frame;
                }
                thread::sleep(Duration::from_millis(1));
            }
        };
        client.draw(0x11)?;
        ensure!(frame(3000).is_some_and(|f| f.pixels[0] == 0x11));
        // Turns keep coming at the pace of the display, without an image.
        let start = Instant::now();
        for _ in 0..12 {
            client.turn()?;
        }
        ensure!(start.elapsed() > Duration::from_millis(120));
        ensure!(frame(50).is_none(), "An idle client caused an image.");
        client.draw(0x77)?;
        ensure!(frame(3000).is_some_and(|f| f.pixels[0] == 0x77));
        // A child's pixels can wait for its parent, which then has nothing
        // of its own to add to its request for the next turn.
        client.cover(0x3c)?;
        let mut last = None;
        while let Some(frame) = frame(200) {
            last = Some(frame.pixels[0]);
        }
        ensure!(last == Some(0x3c), "The child's image was lost.");
        Ok(())
    }

    mod client {
        use super::*;
        use std::{io::Write, os::unix::net::UnixStream};
        use wayland_client::{
            Connection, Dispatch, EventQueue, Proxy, QueueHandle, delegate_noop,
            globals::{GlobalListContents, registry_queue_init},
            protocol::{
                wl_buffer::WlBuffer, wl_callback::WlCallback, wl_compositor::WlCompositor,
                wl_registry::WlRegistry, wl_shm, wl_shm::WlShm, wl_shm_pool::WlShmPool,
                wl_subcompositor::WlSubcompositor, wl_subsurface::WlSubsurface,
                wl_surface::WlSurface,
            },
        };
        use wayland_protocols::xdg::shell::client::{
            xdg_surface::{self, XdgSurface},
            xdg_toplevel::XdgToplevel,
            xdg_wm_base::XdgWmBase,
        };

        #[derive(Default)]
        struct State {
            ready: bool,
            turns: usize,
        }
        impl Dispatch<WlRegistry, GlobalListContents> for State {
            fn event(
                _: &mut Self,
                _: &WlRegistry,
                _: <WlRegistry as Proxy>::Event,
                _: &GlobalListContents,
                _: &Connection,
                _: &QueueHandle<Self>,
            ) {
            }
        }
        impl Dispatch<XdgSurface, ()> for State {
            fn event(
                state: &mut Self,
                surface: &XdgSurface,
                event: xdg_surface::Event,
                _: &(),
                _: &Connection,
                _: &QueueHandle<Self>,
            ) {
                if let xdg_surface::Event::Configure { serial } = event {
                    surface.ack_configure(serial);
                    state.ready = true;
                }
            }
        }
        impl Dispatch<WlCallback, ()> for State {
            fn event(
                state: &mut Self,
                _: &WlCallback,
                _: <WlCallback as Proxy>::Event,
                _: &(),
                _: &Connection,
                _: &QueueHandle<Self>,
            ) {
                state.turns += 1;
            }
        }
        delegate_noop!(State: ignore WlCompositor);
        delegate_noop!(State: ignore WlSubcompositor);
        delegate_noop!(State: ignore WlSubsurface);
        delegate_noop!(State: ignore WlSurface);
        delegate_noop!(State: ignore WlShm);
        delegate_noop!(State: ignore WlShmPool);
        delegate_noop!(State: ignore WlBuffer);
        delegate_noop!(State: ignore XdgToplevel);
        delegate_noop!(State: ignore XdgWmBase);

        pub struct Window {
            queue: EventQueue<State>,
            state: State,
            shm: WlShm,
            compositor: WlCompositor,
            children: WlSubcompositor,
            surface: WlSurface,
            size: Size,
        }

        impl Window {
            pub fn open(socket: &Path, size: Size) -> Result<Self> {
                let connection = Connection::from_socket(UnixStream::connect(socket)?)?;
                let (globals, mut queue) = registry_queue_init::<State>(&connection)?;
                let handle = queue.handle();
                let compositor: WlCompositor = globals.bind(&handle, 1..=4, ())?;
                let shell: XdgWmBase = globals.bind(&handle, 1..=1, ())?;
                let shm = globals.bind(&handle, 1..=1, ())?;
                let children = globals.bind(&handle, 1..=1, ())?;
                let surface = compositor.create_surface(&handle, ());
                shell
                    .get_xdg_surface(&surface, &handle, ())
                    .get_toplevel(&handle, ());
                surface.commit();
                let mut state = State::default();
                while !state.ready {
                    queue.blocking_dispatch(&mut state)?;
                }
                Ok(Self {
                    queue,
                    state,
                    shm,
                    compositor,
                    children,
                    surface,
                    size,
                })
            }

            pub fn draw(&mut self, shade: u8) -> Result<()> {
                self.fill(&self.surface, shade)?;
                self.turn()
            }

            /// Put a synchronized child on top. Its image appears along with
            /// the next commit of the window.
            pub fn cover(&mut self, shade: u8) -> Result<()> {
                let handle = self.queue.handle();
                let child = self.compositor.create_surface(&handle, ());
                self.children
                    .get_subsurface(&child, &self.surface, &handle, ());
                self.fill(&child, shade)?;
                child.commit();
                self.queue.flush()?;
                // The display has long looked at the child by itself.
                thread::sleep(Duration::from_millis(80));
                self.turn()
            }

            fn fill(&self, surface: &WlSurface, shade: u8) -> Result<()> {
                let (width, height) = self.size.pair();
                let bytes = (width * height * 4) as usize;
                let mut file = tempfile::tempfile()?;
                file.write_all(&vec![shade; bytes])?;
                let handle = self.queue.handle();
                let pool = self
                    .shm
                    .create_pool(file.as_fd(), bytes as i32, &handle, ());
                let format = wl_shm::Format::Xrgb8888;
                let buffer = pool.create_buffer(0, width, height, width * 4, format, &handle, ());
                surface.attach(Some(&buffer), 0, 0);
                surface.damage(0, 0, width, height);
                Ok(())
            }

            /// Ask for a frame callback and wait until it arrives.
            pub fn turn(&mut self) -> Result<()> {
                let next = self.state.turns + 1;
                self.surface.frame(&self.queue.handle(), ());
                self.surface.commit();
                while self.state.turns < next {
                    self.queue.blocking_dispatch(&mut self.state)?;
                }
                Ok(())
            }
        }
    }
}
