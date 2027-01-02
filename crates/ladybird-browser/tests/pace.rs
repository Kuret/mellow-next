//! What a tab costs while the helper shows it, with a real Ladybird runtime
//! and made-up loopback pages. Ladybird's own window paints a page when it
//! changes. The helper asks for a picture of it, and each one makes the page
//! lay itself out and paint again.
//!
//! `MELLOW_LADYBIRD_WINDOWS_FRAMES=1` gives a debug helper on Linux the
//! frames of Windows: painted on the CPU, and in strips.
#![cfg(target_os = "linux")]
use anyhow::{Context, Result, ensure};
use mellow_surface::{
    Control, Input, Overlay, Packet, ProfileCommand as P, ProfileReply, RULES_DIR, RulesUpdate,
    Size, ViewId, WebAction as W, WebEvent as E,
};
use sha2::{Digest, Sha256};
use std::{
    env, fs,
    io::{BufRead, BufReader, Write},
    net::{TcpListener, TcpStream},
    process::{Child, ChildStdin, Command, Stdio},
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

const NEEDS: &str = "Set MELLOW_LADYBIRD_RUNTIME to a Ladybird 2026.53.0 browser.";
const SIZE: (u32, u32) = (1280, 800);

/// A long article that never changes.
fn still() -> String {
    let mut page = String::from("<!doctype html><title>Still</title><h1>Ridge walk</h1>");
    for n in 0..120 {
        page += &format!(
            "<p style='background:hsl({},60%,90%)'>Stop {n}. The path climbs past the old \
             quarry and follows the wall to the next stile, where the view opens.</p>",
            n * 3
        );
    }
    page
}

/// An article that arrives in 150 pieces, as fast as the page can add them.
const BUILD: &str = "<!doctype html><title>Building</title><main></main><script>
let n = 0
const start = performance.now()
const add = () => {
  for (let i = 0; i < 20; i++) {
    const p = document.createElement('p')
    p.textContent = `Stop ${n}.${i}. The path climbs past the old quarry and follows the wall.`
    p.style.background = `hsl(${n * 3},60%,90%)`
    document.querySelector('main').append(p)
  }
  if (++n < 150) setTimeout(add, 0)
  else document.title = `built ${Math.round(performance.now() - start)}`
}
add()
</script>";

/// A counter that changes ten times a second, untouched.
const TICK: &str = "<!doctype html><title>Tick</title><h1 id=n>0</h1><script>
setInterval(() => n.textContent = +n.textContent + 1, 100)</script>";

/// The reduced page of the screenshot crash: 40 embedded documents, one
/// every 25 ms.
const OBJECTS: &str = "<!doctype html><title>Objects</title><body><script>
let count = 0
const timer = setInterval(() => {
  const item = document.createElement('object')
  item.data = '/svg'
  document.body.append(item)
  if (++count === 40) { clearInterval(timer); setTimeout(() => document.title = 'all there', 300) }
}, 25)
</script>";
const SVG: &str = "<svg xmlns='http://www.w3.org/2000/svg' width='90' height='60'>\
    <rect width='90' height='60' fill='green'/></svg>";

/// A page that answers nothing for a while, and then goes on. Its title
/// shows the keys it got.
fn busy(ms: &str) -> String {
    format!(
        "<!doctype html><title>Busy</title><p>Working</p><script>
        addEventListener('keydown', event => document.title += ' ' + event.key)
        setTimeout(() => {{
        const end = Date.now() + {ms}; while (Date.now() < end) {{}}
        document.title = 'rested' }}, 400)</script>"
    )
}

fn answer(mut stream: TcpStream) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
    let mut lines = BufReader::new(&stream).lines().map_while(Result::ok);
    let Some(path) = lines
        .next()
        .and_then(|l| l.split(' ').nth(1).map(str::to_owned))
    else {
        return;
    };
    for _ in lines.take_while(|l| !l.is_empty()) {}
    let (kind, body) = match path.as_str() {
        "/svg" => ("image/svg+xml", SVG.to_owned()),
        "/build" => ("text/html", BUILD.to_owned()),
        "/keys" => (
            "text/html",
            "<!doctype html><title>Keys</title><input autofocus style='font-size:36px'>".into(),
        ),
        "/tick" => ("text/html", TICK.to_owned()),
        "/objects" => ("text/html", OBJECTS.to_owned()),
        path if path.starts_with("/busy/") => ("text/html", busy(&path[6..])),
        _ => ("text/html", still()),
    };
    let _ = write!(
        stream,
        "HTTP/1.1 200 OK\r\nContent-Type: {kind}\r\nContent-Length: {}\r\n\
         Cache-Control: no-store\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
}

fn site() -> Result<impl Fn(&str, &str) -> String> {
    let server = TcpListener::bind("127.0.0.1:0")?;
    let port = server.local_addr()?.port();
    thread::spawn(move || {
        for stream in server.incoming().flatten() {
            thread::spawn(move || answer(stream));
        }
    });
    Ok(move |host: &str, path: &str| format!("http://{host}.localhost:{port}{path}"))
}

fn view(id: u32) -> ViewId {
    id.try_into().unwrap()
}

struct Helper {
    _root: tempfile::TempDir,
    child: Child,
    input: Option<ChildStdin>,
    /// A view without a packet is gone.
    events: mpsc::Receiver<(ViewId, Option<Packet>)>,
    /// Pictures that came for each view while something else was awaited.
    frames: std::collections::BTreeMap<ViewId, usize>,
}

impl Drop for Helper {
    fn drop(&mut self) {
        drop(self.input.take());
        let end = Instant::now() + Duration::from_secs(20);
        while !matches!(self.child.try_wait(), Ok(Some(_))) {
            if Instant::now() >= end {
                let _ = self.child.kill();
                let _ = self.child.wait();
                break;
            }
            thread::sleep(Duration::from_millis(10));
        }
    }
}

impl Helper {
    fn start() -> Result<Self> {
        let runtime = env::var_os("MELLOW_LADYBIRD_RUNTIME").context(NEEDS)?;
        let root = tempfile::tempdir()?;
        let path = std::path::absolute(root.path())?;
        let [home, shared] = ["home", "blocking"].map(|name| path.join(name));
        for dir in [&home, &shared] {
            fs::create_dir(dir)?;
        }
        let list = "||ads.localhost^\n";
        let base = Sha256::digest(list)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>();
        fs::write(shared.join(format!("{base}.txt")), list)?;
        let mut command = Command::new(env!("CARGO_BIN_EXE_mellow-ladybird-browser"));
        command
            .current_dir(&home)
            .env("MELLOW_MODE", mellow_surface::ladybird_protocol(true))
            .env("MELLOW_LADYBIRD_RUNTIME", runtime)
            .env(RULES_DIR, &shared)
            .env_remove("MELLOW_SITES")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped());
        for name in ["HOME", "TMPDIR"] {
            command.env(name, &home);
        }
        let mut child = command.spawn()?;
        let mut output = BufReader::new(child.stdout.take().context("output")?);
        let (sender, events) = mpsc::channel();
        thread::spawn(move || {
            while let Ok(reply) = ProfileReply::read(&mut output) {
                if let Some(ProfileReply { id, packet }) = reply
                    && sender.send((id, packet)).is_err()
                {
                    break;
                }
            }
        });
        let mut helper = Self {
            _root: root,
            input: child.stdin.take(),
            child,
            events,
            frames: Default::default(),
        };
        helper.send(P::Rules(RulesUpdate {
            generation: 1,
            base,
            lists: Vec::new(),
            overlay: Overlay::default(),
        }))?;
        Ok(helper)
    }

    fn send(&mut self, command: P) -> Result<()> {
        command.write(self.input.as_mut().context("input")?)
    }

    fn open(&mut self, id: u32, url: String) -> Result<()> {
        self.send(P::Prepare(view(id)))?;
        self.send(P::Open {
            space: None,
            id: view(id),
            size: Size::new(SIZE.0, SIZE.1),
            url,
            shield: false,
            filtering: None,
            linked: false,
        })
    }

    fn control(&mut self, id: u32, command: Control) -> Result<()> {
        self.send(P::Send {
            id: view(id),
            command,
        })
    }

    /// The next thing a view says, within the time. Pictures are counted.
    fn next(&mut self, limit: Duration) -> Result<Option<(ViewId, Option<E>)>> {
        let end = Instant::now() + limit;
        loop {
            let left = end.saturating_duration_since(Instant::now());
            match self.events.recv_timeout(left) {
                Ok((id, Some(Packet::Pixels(_)))) => *self.frames.entry(id).or_default() += 1,
                Ok((id, Some(Packet::Event(event)))) => return Ok(Some((id, Some(event)))),
                Ok((id, None)) => return Ok(Some((id, None))),
                Ok(_) => {}
                Err(mpsc::RecvTimeoutError::Timeout) => return Ok(None),
                Err(error) => anyhow::bail!("{error}, exit {:?}", self.child.try_wait()),
            }
        }
    }

    /// Whether the title came. False means that the page stopped instead.
    fn title(&mut self, id: u32, wanted: &str, limit: Duration) -> Result<Option<String>> {
        let end = Instant::now() + limit;
        loop {
            let left = end.saturating_duration_since(Instant::now());
            match self.next(left)?.context("no title in time")? {
                (from, Some(E::Title { title, .. })) if from == view(id) => {
                    if title.starts_with(wanted) {
                        return Ok(Some(title));
                    }
                }
                (from, None | Some(E::Failure { .. })) if from == view(id) => return Ok(None),
                _ => {}
            }
        }
    }

    /// How many pictures of a view came within the time.
    fn watch(&mut self, id: u32, time: Duration) -> Result<usize> {
        self.frames.clear();
        let end = Instant::now() + time;
        while self
            .next(end.saturating_duration_since(Instant::now()))?
            .is_some()
        {}
        Ok(self.frames.get(&view(id)).copied().unwrap_or_default())
    }

    /// Processor time of the helper and everything it started, in ms.
    fn worked(&self) -> u64 {
        fn ticks(pid: u32) -> u64 {
            let stat = fs::read_to_string(format!("/proc/{pid}/stat")).unwrap_or_default();
            let own = stat
                .rsplit_once(')')
                .map(|(_, rest)| rest.split_whitespace().collect::<Vec<_>>())
                .and_then(|f| {
                    Some(f.get(11)?.parse::<u64>().ok()? + f.get(12)?.parse::<u64>().ok()?)
                })
                .unwrap_or_default();
            let children = fs::read_to_string(format!("/proc/{pid}/task/{pid}/children"));
            own + children
                .unwrap_or_default()
                .split_whitespace()
                .filter_map(|pid| pid.parse().ok())
                .map(ticks)
                .sum::<u64>()
        }
        // USER_HZ is 100 on every Linux.
        ticks(self.child.id()) * 10
    }

    fn quit(mut self) -> Result<()> {
        self.send(P::Shutdown)?;
        let end = Instant::now() + Duration::from_secs(20);
        loop {
            if let Some(status) = self.child.try_wait()? {
                ensure!(status.success());
                return Ok(());
            }
            ensure!(Instant::now() < end, "the helper keeps running");
            thread::sleep(Duration::from_millis(10));
        }
    }
}

const LONG: Duration = Duration::from_secs(60);

/// Prints figures and judges none. Use a quiet machine.
#[test]
#[ignore = "requires a Ladybird runtime"]
fn measure() -> Result<()> {
    let url = site()?;
    let rounds: u32 = env::var("ROUNDS")
        .ok()
        .and_then(|n| n.parse().ok())
        .unwrap_or(3);

    let mut helper = Helper::start()?;
    helper.open(1, url("still", "/"))?;
    helper.title(1, "Still", LONG)?.context("still")?;
    helper.watch(1, Duration::from_secs(3))?;
    let before = helper.worked();
    let frames = helper.watch(1, Duration::from_secs(6))?;
    println!(
        "a still page: {} ms of work in 6 s, {frames} pictures",
        helper.worked() - before
    );
    helper.quit()?;

    let mut helper = Helper::start()?;
    helper.open(1, url("tick", "/tick"))?;
    helper.title(1, "Tick", LONG)?.context("tick")?;
    helper.watch(1, Duration::from_secs(3))?;
    let before = helper.worked();
    let frames = helper.watch(1, Duration::from_secs(6))?;
    println!(
        "a counter at 10 a second: {} ms of work in 6 s, {frames} pictures",
        helper.worked() - before
    );
    helper.quit()?;

    let mut times = Vec::new();
    for _ in 0..rounds {
        let mut helper = Helper::start()?;
        let start = Instant::now();
        helper.open(1, url("build", "/build"))?;
        let title = helper
            .title(1, "built", LONG)?
            .context("the page stopped")?;
        times.push((start.elapsed().as_millis(), title, helper.worked()));
        helper.quit()?;
    }
    println!("a page in 150 pieces (ms until shown, its own clock, ms of work): {times:?}");
    Ok(())
}

/// The assertion in Ladybird's screenshot of a page that embeds documents
/// while it is painted. Prints how many of the loads ended the page.
#[test]
#[ignore = "requires a Ladybird runtime"]
fn measure_embedded_documents() -> Result<()> {
    let url = site()?;
    let rounds: u32 = env::var("ROUNDS")
        .ok()
        .and_then(|n| n.parse().ok())
        .unwrap_or(20);
    let mut helper = Helper::start()?;
    let mut stopped = 0;
    for round in 1..=rounds {
        // Its own site each time, and so its own renderer.
        helper.open(round, url(&format!("objects{round}"), "/objects"))?;
        if helper.title(round, "all there", LONG)?.is_none() {
            stopped += 1;
        }
        helper.control(round, Control::Close)?;
    }
    println!("embedded documents: {stopped} of {rounds} pages stopped");
    helper.quit()
}

/// A page that is busy for a while is still a page, as in Ladybird's own
/// window. The pointer over it holds up no other tab, and what the owner
/// does there meanwhile arrives when the page goes on.
#[test]
#[ignore = "requires a Ladybird runtime"]
fn a_busy_page_goes_on_and_holds_up_no_other_tab() -> Result<()> {
    let url = site()?;
    let mut helper = Helper::start()?;
    helper.open(1, url("other", "/"))?;
    helper.title(1, "Still", LONG)?.context("still")?;
    helper.open(2, url("busy", "/busy/15000"))?;
    helper.title(2, "Busy", LONG)?.context("busy")?;
    thread::sleep(Duration::from_millis(600));
    for x in [200., 210., 220.] {
        helper.control(2, Control::Input(Input::Motion(x, 100.)))?;
    }
    let start = Instant::now();
    helper.control(1, Control::Web(W::Reload { fresh: false }))?;
    // A second later the page is known to be behind, and a key waits.
    let (mut other, mut rested, mut typed) = (None, false, false);
    let end = Instant::now() + LONG;
    while !rested || other.is_none() {
        if !typed && start.elapsed() > Duration::from_secs(1) {
            typed = true;
            let (code, text, modifiers) = (75, "k".to_owned(), 0);
            for down in [true, false] {
                let text = text.clone();
                helper.control(
                    2,
                    Control::Web(W::Key {
                        code,
                        down,
                        text,
                        modifiers,
                    }),
                )?;
            }
        }
        let left = end.saturating_duration_since(Instant::now());
        match helper.next(left.min(Duration::from_millis(100)))? {
            Some((from, Some(E::Title { title, .. }))) if from == view(1) && title == "Still" => {
                other.get_or_insert(start.elapsed());
            }
            Some((from, Some(E::Title { title, .. }))) if from == view(2) => {
                // The key that waited came after the page went on.
                ensure!(title == "rested" || title == "rested k", "{title}");
                rested = title == "rested k";
            }
            Some((from, None | Some(E::Failure { .. }))) if from == view(2) => {
                anyhow::bail!("the busy page was given up after {:?}", start.elapsed())
            }
            _ => ensure!(Instant::now() < end, "no end in time"),
        }
    }
    let other = other.context("other")?;
    println!(
        "the other tab reloaded {} ms into 15 s of work",
        other.as_millis()
    );
    ensure!(other < Duration::from_secs(3), "{other:?}");
    helper.quit()
}

fn renderers(pid: u32) -> Vec<u32> {
    let children = fs::read_to_string(format!("/proc/{pid}/task/{pid}/children"));
    let mut all = Vec::new();
    for pid in children.unwrap_or_default().split_whitespace() {
        let pid = pid.parse().unwrap();
        let name = fs::read_to_string(format!("/proc/{pid}/comm")).unwrap_or_default();
        if name.trim() == "ladybird-render" {
            all.push(pid);
        }
        all.extend(renderers(pid));
    }
    all
}

/// New tabs come from a blank window, which can share its renderer with a
/// page. When that one crashes, the next tab still opens, and the helper
/// with every other tab of the profile goes on.
#[test]
#[ignore = "requires a Ladybird runtime"]
fn a_crash_next_to_the_blank_window_ends_no_other_tab() -> Result<()> {
    let url = site()?;
    let mut helper = Helper::start()?;
    for round in [1, 3] {
        helper.open(round, url(&format!("site{round}"), "/"))?;
        helper.title(round, "Still", LONG)?.context("still")?;
        for pid in renderers(helper.child.id()) {
            Command::new("kill")
                .args(["-ILL", &pid.to_string()])
                .status()?;
        }
        ensure!(helper.title(round, "never", LONG)?.is_none());
        helper.open(round + 1, url(&format!("site{}", round + 1), "/"))?;
        helper
            .title(round + 1, "Still", LONG)?
            .context("the next tab stopped too")?;
        helper.control(round + 1, Control::Close)?;
    }
    helper.quit()
}

/// Count actual frames while the host sends a steady stream of wheel events.
#[test]
#[ignore = "requires a Ladybird runtime"]
fn measure_scroll() -> Result<()> {
    let url = site()?;
    let mut helper = Helper::start()?;
    helper.open(1, url("still", "/"))?;
    helper.title(1, "Still", LONG)?.context("still")?;
    helper.watch(1, Duration::from_secs(2))?;
    helper.control(1, Control::Input(Input::Motion(300., 200.)))?;
    helper.frames.clear();
    let before = helper.worked();
    let start = Instant::now();
    for tick in 1..=240 {
        let dy = if (tick / 60) % 2 == 0 { 14. } else { -14. };
        helper.control(1, Control::Input(Input::Scroll(0., dy)))?;
        let until = start + Duration::from_millis(tick * 16);
        while helper
            .next(until.saturating_duration_since(Instant::now()))?
            .is_some()
        {}
    }
    let frames = helper.frames.get(&view(1)).copied().unwrap_or_default();
    println!(
        "scrolling for {:?}: {} ms CPU, {frames} frames",
        start.elapsed(),
        helper.worked() - before
    );
    helper.quit()
}

#[test]
#[ignore = "requires a Ladybird runtime"]
fn measure_input() -> Result<()> {
    let url = site()?;
    let mut helper = Helper::start()?;
    let first = Instant::now();
    helper.open(1, url("still", "/"))?;
    let wait = |helper: &mut Helper, id: u32, start: Instant| -> Result<u128> {
        loop {
            let time = LONG.saturating_sub(start.elapsed());
            let (from, reply) = helper.events.recv_timeout(time)?;
            if from == view(id) && matches!(reply, Some(Packet::Pixels(_))) {
                return Ok(start.elapsed().as_millis());
            }
        }
    };
    println!("first paint {} ms", wait(&mut helper, 1, first)?);
    helper.control(1, Control::Freeze(true))?;
    helper.open(2, url("keys", "/keys"))?;
    helper.title(2, "Keys", LONG)?.context("keys")?;
    helper.control(2, Control::Web(W::Focus(true)))?;
    helper.watch(2, Duration::from_secs(1))?;
    let mut typing = Vec::new();
    for _ in 0..10 {
        let start = Instant::now();
        helper.control(2, Control::Web(W::Text("x".into())))?;
        typing.push(wait(&mut helper, 2, start)?);
        helper.watch(2, Duration::from_millis(100))?;
    }
    let mut switching = Vec::new();
    for id in [1, 2, 1, 2, 1, 2] {
        let start = Instant::now();
        helper.control(3 - id, Control::Freeze(true))?;
        helper.control(id, Control::Freeze(false))?;
        helper.control(id, Control::Web(W::Focus(true)))?;
        switching.push(wait(&mut helper, id, start)?);
        helper.watch(id, Duration::from_millis(100))?;
    }
    println!("text to paint (ms) {typing:?}; switching (ms) {switching:?}");
    helper.quit()
}
