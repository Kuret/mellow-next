//! Run the built helper on a private display with its own rules folder.
//! Every name ends in .localhost, so nothing here leaves the machine.
use anyhow::{Context, Result, bail, ensure};
use mellow_blocking::{Flavor, Source, Target, Trust, compile};
use mellow_surface::{
    Control, LIBRARY, Overlay, Packet, ProfileCommand, ProfileReply, RULES_DIR, RulesUpdate, Size,
    ViewId, WebAction, WebEvent,
};
use mellow_wayland::{Profile, Viewport};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs,
    io::{BufRead, BufReader, BufWriter, Write},
    net::TcpListener,
    num::NonZeroU32,
    path::{Path, PathBuf},
    process::{Child, ChildStdin, Command, ExitStatus, Stdio},
    sync::{
        Arc, Mutex,
        mpsc::{self, Receiver},
    },
    thread,
    time::{Duration, Instant},
};

const NAMES: &str = "mellowtestmellowtestmellowtestmellowtestmellowte";
const WAIT: Duration = Duration::from_secs(15);
/// WebKit may need this long to compile a large list on a busy machine.
const COMPILE: Duration = Duration::from_secs(60);
const TARGET: Target = Target {
    flavor: Flavor::WebKit,
    mobile: false,
};

pub fn hex(bytes: impl AsRef<[u8]>) -> String {
    format!("{:x}", Sha256::digest(bytes.as_ref()))
}

pub fn library() -> PathBuf {
    fs::canonicalize("../../resources/ublock/library.json").unwrap()
}

/// What the list manager publishes, in the layout that helpers expect.
pub struct Published {
    root: tempfile::TempDir,
}

impl Published {
    pub fn new() -> Result<Self> {
        let root = tempfile::tempdir()?;
        fs::create_dir(root.path().join("rules"))?;
        Ok(Self { root })
    }

    pub fn rules(&self) -> PathBuf {
        self.root.path().join("rules")
    }

    pub fn add(&self, generation: u64, sources: &[Source<'_>]) -> Result<RulesUpdate> {
        let base = compile(TARGET, sources)?;
        let digest = hex(&base.bytes);
        fs::write(self.rules().join(format!("{digest}.rules")), base.bytes)?;
        let mut lists = Vec::new();
        for list in mellow_blocking::webkit_lists(TARGET, sources, "")? {
            let digest = hex(&list.json);
            fs::write(self.rules().join(format!("{digest}.json")), list.json)?;
            lists.push(digest);
        }
        ensure!(!lists.is_empty(), "No WebKit lists.");
        Ok(RulesUpdate {
            generation,
            base: digest,
            lists,
            overlay: Overlay::default(),
        })
    }
}

pub fn source<'a>(id: &'a str, text: &'a str) -> Source<'a> {
    Source {
        id,
        text,
        trust: Trust::Standard,
        stop: false,
    }
}

/// Every address on every name answers. Requests are kept as "host/path".
pub struct Site {
    pub port: u16,
    seen: Arc<Mutex<Vec<String>>>,
}

impl Site {
    pub fn new(pages: &'static [(&'static str, &'static str)]) -> Result<Self> {
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let port = listener.local_addr()?.port();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let log = seen.clone();
        thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let log = log.clone();
                thread::spawn(move || answer(stream, port, pages, &log));
            }
        });
        Ok(Self { port, seen })
    }

    pub fn url(&self, name: &str) -> String {
        let (host, path) = name.split_once('/').unwrap();
        format!("http://{host}.localhost:{}/{path}", self.port)
    }

    pub fn count(&self, name: &str) -> usize {
        self.seen
            .lock()
            .unwrap()
            .iter()
            .filter(|s| *s == name)
            .count()
    }

    pub fn total(&self) -> usize {
        self.seen.lock().unwrap().len()
    }
}

fn answer(
    mut stream: std::net::TcpStream,
    port: u16,
    pages: &[(&str, &str)],
    log: &Mutex<Vec<String>>,
) -> Option<()> {
    stream.set_read_timeout(Some(Duration::from_secs(5))).ok()?;
    let mut reader = BufReader::new(stream.try_clone().ok()?);
    let mut line = String::new();
    reader.read_line(&mut line).ok()?;
    let path = line.split(' ').nth(1)?.to_owned();
    let mut host = String::new();
    loop {
        line.clear();
        if reader.read_line(&mut line).ok()? <= 2 {
            break;
        }
        if let Some(value) = line.to_ascii_lowercase().strip_prefix("host:") {
            host = value.trim().split('.').next()?.to_owned();
        }
    }
    let name = format!("{host}{path}");
    log.lock().unwrap().push(name.clone());
    if let Some(target) = path.strip_prefix("/go?") {
        let _ = write!(
            stream,
            "HTTP/1.1 302 Found\r\nLocation: {}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
            target.replace("PORT", &port.to_string())
        );
        return Some(());
    }
    let body = pages
        .iter()
        .find(|(key, _)| *key == name)
        .map(|(_, body)| body.replace("PORT", &port.to_string()))
        .unwrap_or_default();
    let mime = if path.contains(".js") {
        "text/javascript"
    } else if path.contains(".css") {
        "text/css"
    } else {
        "text/html; charset=utf-8"
    };
    let _ = write!(
        stream,
        "HTTP/1.1 200 OK\r\nContent-Type: {mime}\r\nCache-Control: no-store\r\n\
         Access-Control-Allow-Origin: *\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    Some(())
}

pub struct Helper {
    child: Child,
    input: Option<BufWriter<ChildStdin>>,
    replies: Receiver<(ViewId, Option<Packet>)>,
    pub home: tempfile::TempDir,
    display: Profile,
    layout: BTreeMap<ViewId, Viewport>,
    pub seen: Vec<(u32, WebEvent)>,
}

pub fn view(id: u32) -> ViewId {
    ViewId::new(id).unwrap()
}

impl Helper {
    pub fn start(published: &Published) -> Result<Self> {
        Self::with(published, &library())
    }

    pub fn with(published: &Published, library: &Path) -> Result<Self> {
        Self::at(tempfile::tempdir()?, published, library)
    }

    /// Kill it without a chance to clean up, and keep its home.
    pub fn crash(mut self) -> Result<tempfile::TempDir> {
        self.child.kill()?;
        self.child.wait()?;
        Ok(std::mem::replace(&mut self.home, tempfile::tempdir()?))
    }

    pub fn at(home: tempfile::TempDir, published: &Published, library: &Path) -> Result<Self> {
        let display = Profile::attach(home.path(), NAMES.into())?;
        let mut child = Command::new(env!("CARGO_BIN_EXE_mellow-webkit"))
            .current_dir(home.path())
            .env_clear()
            .env("HOME", home.path())
            .env("TMPDIR", home.path())
            .env("XDG_RUNTIME_DIR", home.path())
            .env("LANG", "C.UTF-8")
            .env("PATH", "/usr/bin:/bin")
            .env("MELLOW_MODE", mellow_surface::webkit_protocol())
            .env("MELLOW_WINDOWS", NAMES)
            .env("GDK_BACKEND", "wayland")
            .env("WAYLAND_DISPLAY", "wayland-0")
            .env("WEBKIT_DMABUF_RENDERER_FORCE_SHM", "1")
            .env("GIO_USE_PROXY_RESOLVER", "dummy")
            .env("GSETTINGS_BACKEND", "memory")
            .env("GTK_A11Y", "none")
            .env(RULES_DIR, published.rules())
            .env(LIBRARY, library)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()?;
        let input = Some(BufWriter::new(child.stdin.take().unwrap()));
        let mut output = BufReader::new(child.stdout.take().unwrap());
        let (send, replies) = mpsc::channel();
        thread::spawn(move || {
            while let Ok(reply) = ProfileReply::read(&mut output) {
                if let Some(reply) = reply
                    && send.send((reply.id, reply.packet)).is_err()
                {
                    break;
                }
            }
        });
        Ok(Self {
            child,
            input,
            replies,
            home,
            display,
            layout: BTreeMap::new(),
            seen: Vec::new(),
        })
    }

    pub fn send(&mut self, command: ProfileCommand) -> Result<()> {
        let input = self.input.as_mut().context("Closed.")?;
        command.write(input)?;
        input.flush()?;
        Ok(())
    }

    pub fn rules_in(&mut self, space: u32, update: &RulesUpdate) -> Result<()> {
        self.send(ProfileCommand::RulesFor {
            space: NonZeroU32::new(space).unwrap(),
            update: update.clone(),
        })
    }

    pub fn rules(&mut self, update: &RulesUpdate) -> Result<()> {
        self.send(ProfileCommand::Rules(update.clone()))
    }

    pub fn open(&mut self, id: u32, url: String, filtering: Option<bool>) -> Result<()> {
        self.show(id, url, filtering, None)
    }

    pub fn open_in(&mut self, space: u32, id: u32, url: String) -> Result<()> {
        self.show(id, url, None, NonZeroU32::new(space))
    }

    fn show(
        &mut self,
        id: u32,
        url: String,
        filtering: Option<bool>,
        space: Option<NonZeroU32>,
    ) -> Result<()> {
        let size = Size::new(480, 320);
        self.layout.insert(
            view(id),
            Viewport {
                size,
                frozen: false,
                focused: true,
                resizes: 0,
            },
        );
        self.send(ProfileCommand::Prepare(view(id)))?;
        self.send(ProfileCommand::Open {
            id: view(id),
            size,
            url,
            shield: filtering != Some(false),
            filtering,
            space,
            linked: false,
        })
    }

    pub fn web(&mut self, id: u32, action: WebAction) -> Result<()> {
        self.send(ProfileCommand::Send {
            id: view(id),
            command: Control::Web(action),
        })
    }

    /// Collect whatever arrives within this time.
    pub fn pump(&mut self, time: Duration) -> Result<()> {
        let end = Instant::now() + time;
        loop {
            self.display.update(self.layout.clone())?;
            let left = end.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Ok(());
            }
            match self
                .replies
                .recv_timeout(left.min(Duration::from_millis(10)))
            {
                Ok((id, Some(Packet::Event(event)))) => self.seen.push((id.get(), event)),
                Ok(_) | Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(_) => {
                    thread::sleep(Duration::from_millis(20));
                    bail!("The helper stopped: {:?}", self.child.try_wait()?);
                }
            }
        }
    }

    pub fn until(&mut self, what: &str, check: impl Fn(u32, &WebEvent) -> bool) -> Result<()> {
        self.within(WAIT, what, check)
    }

    fn within(
        &mut self,
        limit: Duration,
        what: &str,
        check: impl Fn(u32, &WebEvent) -> bool,
    ) -> Result<()> {
        let start = Instant::now();
        loop {
            if let Some(at) = self.seen.iter().position(|(id, e)| check(*id, e)) {
                self.seen.drain(..=at);
                return Ok(());
            }
            ensure!(
                start.elapsed() < limit,
                "Waited for {what}. Seen: {:?}",
                self.seen
            );
            self.pump(Duration::from_millis(10))?;
        }
    }

    pub fn title(&mut self, id: u32, expected: &str) -> Result<()> {
        self.until(expected, |view, event| {
            view == id && matches!(event, WebEvent::Title { title, .. } if title == expected)
        })
    }

    pub fn applied(&mut self, id: u32, generation: u64) -> Result<()> {
        self.within(COMPILE, "RulesApplied", |view, event| {
            view == id && *event == WebEvent::RulesApplied(generation)
        })
    }

    pub fn load(&mut self, id: u32, url: String, expected: &str) -> Result<()> {
        self.web(id, WebAction::Load(url))?;
        self.title(id, expected)
    }

    pub fn exit(&mut self) -> Result<ExitStatus> {
        let start = Instant::now();
        loop {
            self.display.update(self.layout.clone())?;
            if let Some(status) = self.child.try_wait()? {
                return Ok(status);
            }
            ensure!(start.elapsed() < WAIT, "The helper did not exit.");
            thread::sleep(Duration::from_millis(10));
        }
    }

    /// The proportional and private memory of the helper and its children.
    pub fn memory(&self) -> String {
        let (mut waiting, mut shared, mut private, mut own) = (vec![self.child.id()], 0, 0, 0);
        while let Some(pid) = waiting.pop() {
            let path = format!("/proc/{pid}/task/{pid}/children");
            let children = fs::read_to_string(path).unwrap_or_default();
            waiting.extend(
                children
                    .split_whitespace()
                    .filter_map(|p| p.parse::<u32>().ok()),
            );
            let usage = fs::read_to_string(format!("/proc/{pid}/smaps_rollup")).unwrap_or_default();
            for line in usage.lines() {
                let mut words = line.split_whitespace();
                let (name, size) = (words.next().unwrap_or_default(), words.next());
                let size: u64 = size.and_then(|n| n.parse().ok()).unwrap_or_default();
                match name {
                    "Pss:" => shared += size,
                    "Private_Clean:" | "Private_Dirty:" => private += size,
                    _ => continue,
                }
                if name == "Private_Dirty:" && pid == self.child.id() {
                    own = size;
                }
            }
        }
        let status = fs::read_to_string(format!("/proc/{}/status", self.child.id()));
        let peak = status
            .unwrap_or_default()
            .lines()
            .find_map(|line| {
                line.strip_prefix("VmHWM:")?
                    .split_whitespace()
                    .next()?
                    .parse()
                    .ok()
            })
            .unwrap_or(0u64);
        format!(
            "{} MB proportional, {} MB private, {} MB dirty in the helper itself, {} MB at its peak",
            shared / 1024,
            private / 1024,
            own / 1024,
            peak / 1024
        )
    }

    pub fn shutdown(&mut self) -> Result<ExitStatus> {
        self.send(ProfileCommand::Shutdown)?;
        self.input.take();
        self.exit()
    }
}

impl Drop for Helper {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Fill WebKit's store without a page or a display.
pub fn ahead(published: &Published, lists: &[String]) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_mellow-webkit"));
    command
        .env_clear()
        .env("LANG", "C.UTF-8")
        .env(RULES_DIR, published.rules())
        .arg("--compile-ahead")
        .args(lists);
    command
}

/// Is this text in any file below the folder?
pub fn stored(folder: &Path, text: &str) -> Result<Vec<PathBuf>> {
    let mut found = Vec::new();
    let mut folders = vec![folder.to_owned()];
    while let Some(folder) = folders.pop() {
        let Ok(entries) = fs::read_dir(&folder) else {
            continue;
        };
        for entry in entries.flatten() {
            let kind = entry.file_type()?;
            if kind.is_dir() {
                folders.push(entry.path());
            } else if kind.is_file()
                && fs::read(entry.path()).is_ok_and(|bytes| {
                    bytes
                        .windows(text.len())
                        .any(|part| part == text.as_bytes())
                })
            {
                found.push(entry.path());
            }
        }
    }
    Ok(found)
}
