use crate::{Frame, Host, Input, Size};
use anyhow::{Context, Result, bail, ensure};
use mellow_surface::{Control, Packet, WebAction, WebEvent, validate, web_url};
use std::{
    io::{BufReader, BufWriter},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, SyncSender},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

#[derive(Default)]
struct State {
    frame: Mutex<Option<Frame>>,
    events: Mutex<Vec<WebEvent>>,
    error: Mutex<Option<String>>,
    stop: AtomicBool,
    frozen: AtomicBool,
}

pub struct Cef {
    state: Arc<State>,
    control: SyncSender<Control>,
    worker: Option<JoinHandle<()>>,
    size: Size,
    web: bool,
}

impl Cef {
    pub fn launch(
        binary: PathBuf,
        url: String,
        size: Size,
        filtering: bool,
        web: bool,
    ) -> Result<Self> {
        if web {
            ensure!(web_url(&url), "This web address cannot open here.");
        } else {
            validate(&url)?;
        }
        let binary = binary.canonicalize()?;
        ensure!(binary.is_file(), "Choose a CEF host executable.");
        let (control, reader) = mpsc::sync_channel(256);
        control.try_send(Control::Input(Input::Resize(size)))?;
        // The first address travels through the private input pipe. Child processes
        // never inherit a user's URL in their environment or argument list.
        let probe = if web {
            control.try_send(Control::Web(WebAction::Load(url)))?;
            None
        } else {
            Some(url)
        };
        let state = Arc::new(State::default());
        let target = state.clone();
        let worker = thread::Builder::new()
            .name("mellow-cef".into())
            .spawn(move || {
                if let Err(e) = serve(&target, reader, &binary, probe.as_deref(), filtering)
                    && !target.stop.load(Ordering::Acquire)
                {
                    *target.error.lock().unwrap() = Some(e.to_string());
                }
            })?;
        Ok(Self {
            state,
            control,
            worker: Some(worker),
            size,
            web,
        })
    }
    fn post(&self, message: Control) {
        if !self.state.stop.load(Ordering::Acquire) && self.control.try_send(message).is_err() {
            *self.state.error.lock().unwrap() = Some("The engine stopped accepting input.".into());
            self.stop();
        }
    }
}

impl Host for Cef {
    fn web(&self, action: WebAction) {
        if self.web && action.valid() {
            self.post(Control::Web(action));
        }
    }
    fn events(&self) -> Vec<WebEvent> {
        std::mem::take(&mut *self.state.events.lock().unwrap())
    }
    fn send(&mut self, input: Input) {
        if let Input::Resize(size) = input {
            if self.size == size {
                return;
            }
            self.size = size;
        }
        self.post(Control::Input(input));
    }
    fn take_frame(&self) -> Option<Frame> {
        if self.state.stop.load(Ordering::Acquire) || self.frozen() {
            return None;
        }
        self.state
            .frame
            .lock()
            .unwrap()
            .take()
            .filter(|frame| frame.size == self.size)
    }
    fn error(&self) -> Option<String> {
        self.state.error.lock().unwrap().clone().or_else(|| {
            self.worker
                .as_ref()
                .is_some_and(|w| w.is_finished())
                .then(|| "The engine stopped.".into())
        })
    }
    fn freeze(&self, frozen: bool) {
        self.post(Control::Freeze(frozen));
        self.state.frozen.store(frozen, Ordering::Release);
    }
    fn frozen(&self) -> bool {
        self.state.frozen.load(Ordering::Acquire)
    }
    fn stop(&self) {
        if !self.state.stop.swap(true, Ordering::AcqRel) {
            self.state.frame.lock().unwrap().take();
            let _ = self.control.try_send(Control::Close);
        }
    }
}

impl Drop for Cef {
    fn drop(&mut self) {
        self.stop();
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

fn command(binary: &Path, home: &Path, probe: Option<&str>, filtering: bool) -> Command {
    let mut child = Command::new(binary);
    child
        .current_dir(home)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .env_clear()
        .env(
            "MELLOW_MODE",
            if probe.is_none() {
                mellow_surface::WEB_PROTOCOL
            } else {
                "probe"
            },
        )
        .env("MELLOW_HOST_HOME", home)
        .env("MELLOW_FILTER", if filtering { "1" } else { "0" })
        .env("HOME", home)
        .env("TMPDIR", home)
        .env("LANG", "C.UTF-8")
        .args([
            "--disable-background-networking",
            "--disable-gpu",
            "--no-first-run",
        ]);
    if let Some(url) = probe {
        child.env("MELLOW_PROBE", url);
    }
    #[cfg(target_os = "linux")]
    child
        .arg("--ozone-platform=headless")
        .env("PATH", "/usr/bin:/bin")
        .env("XDG_RUNTIME_DIR", home)
        .env("LD_LIBRARY_PATH", binary.parent().unwrap());
    #[cfg(target_os = "macos")]
    child.env("PATH", "/usr/bin:/bin:/usr/sbin:/sbin");
    #[cfg(target_os = "windows")]
    {
        child
            .env("TEMP", home)
            .env("TMP", home)
            .env("USERPROFILE", home)
            .env("LOCALAPPDATA", home)
            .env("APPDATA", home);
        for var in [
            "SystemRoot",
            "WINDIR",
            "SystemDrive",
            "ProgramFiles",
            "ProgramFiles(x86)",
        ] {
            if let Some(value) = std::env::var_os(var) {
                child.env(var, value);
            }
        }
    }
    child
}

struct Process(Child);
impl Drop for Process {
    fn drop(&mut self) {
        if !matches!(self.0.try_wait(), Ok(Some(_))) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
}

fn serve(
    target: &Arc<State>,
    reader: Receiver<Control>,
    binary: &Path,
    probe: Option<&str>,
    filtering: bool,
) -> Result<()> {
    let mut builder = tempfile::Builder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        builder.permissions(std::fs::Permissions::from_mode(0o700));
    }
    let dir = builder.prefix("mellow-cef-").tempdir()?;
    let mut child = Process(command(binary, dir.path(), probe, filtering).spawn()?);
    let output = child.0.stdout.take().context("Missing CEF output pipe.")?;
    let input = child.0.stdin.take().context("Missing CEF input pipe.")?;
    let frame_target = target.clone();
    let web = probe.is_none();
    let frames = thread::Builder::new()
        .name("cef-frames".into())
        .spawn(move || {
            let mut incoming = BufReader::new(output);
            while let Ok(packet) = Packet::read(&mut incoming) {
                if frame_target.stop.load(Ordering::Acquire) {
                    break;
                }
                match packet {
                    Packet::Pixels(frame) if !frame_target.frozen.load(Ordering::Acquire) => {
                        *frame_target.frame.lock().unwrap() = Some(frame);
                    }
                    Packet::Event(event) if web => {
                        let mut events = frame_target.events.lock().unwrap();
                        // Never let an unresponsive UI turn a stream into an unbounded allocation.
                        if events.len() >= 512 {
                            break;
                        }
                        events.push(event);
                    }
                    _ => {}
                }
            }
        })?;
    let events = thread::Builder::new()
        .name("cef-controls".into())
        .spawn(move || {
            let mut out = BufWriter::new(input);
            for command in reader {
                if command.write(&mut out).is_err() || command == Control::Close {
                    break;
                }
            }
        })?;
    while !target.stop.load(Ordering::Acquire) {
        if let Some(status) = child.0.try_wait()? {
            bail!("CEF stopped ({status}).")
        }
        ensure!(
            !events.is_finished() && !frames.is_finished(),
            "The CEF host connection closed."
        );
        thread::sleep(Duration::from_millis(12));
    }
    let deadline = Instant::now() + Duration::from_millis(600);
    while child.0.try_wait()?.is_none() && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(10));
    }
    drop(child);
    Ok(())
}
