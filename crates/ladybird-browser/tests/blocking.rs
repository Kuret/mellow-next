//! Drive the helper over its own pipe with a real Ladybird runtime. The test
//! server counts what reached it: a blocked request must never arrive.
use anyhow::{Context, Result, ensure};
use mellow_surface::{
    Control, Overlay, Packet, ProfileCommand as P, ProfileReply, RULES_DIR, RULES_UNUSABLE,
    RulesUpdate, SiteRule, Size, ViewId, WebAction as W, WebEvent as E,
};
use sha2::{Digest, Sha256};
use std::{
    env, fs,
    io::{BufRead, BufReader, Write},
    net::TcpListener,
    path::{Path, PathBuf},
    process::{Child, ChildStdin, Command, ExitStatus, Stdio},
    sync::{Arc, Mutex, mpsc},
    thread,
    time::{Duration, Instant},
};

const NEEDS: &str = "Set MELLOW_LADYBIRD_RUNTIME to a Ladybird 2026.53.0 browser.";
const LIST: &str = "||ads.localhost^\n###banner\n";

#[derive(Clone)]
struct Site {
    port: u16,
    hits: Arc<Mutex<Vec<String>>>,
}

impl Site {
    /// Every `*.localhost` name reaches this server. `/` loads a script from
    /// the advertising host and then one of its own.
    fn start() -> Result<Self> {
        let server = TcpListener::bind("127.0.0.1:0")?;
        let port = server.local_addr()?.port();
        let hits = Arc::new(Mutex::new(Vec::new()));
        let seen = hits.clone();
        thread::spawn(move || {
            for stream in server.incoming().flatten() {
                let seen = seen.clone();
                thread::spawn(move || answer(stream, port, &seen));
            }
        });
        Ok(Self { port, hits })
    }

    fn url(&self, host: &str, path: &str) -> String {
        format!("http://{host}.localhost:{}{path}", self.port)
    }

    fn count(&self, hit: &str) -> usize {
        self.hits
            .lock()
            .unwrap()
            .iter()
            .filter(|h| *h == hit)
            .count()
    }

    fn clear(&self) {
        self.hits.lock().unwrap().clear();
    }
}

fn answer(mut stream: std::net::TcpStream, port: u16, seen: &Mutex<Vec<String>>) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
    let mut lines = BufReader::new(&stream).lines().map_while(Result::ok);
    let Some(path) = lines
        .next()
        .and_then(|l| l.split(' ').nth(1).map(str::to_owned))
    else {
        return;
    };
    let (mut host, mut cookie) = (String::new(), String::new());
    for line in lines.take_while(|l| !l.is_empty()) {
        let line = line.to_ascii_lowercase();
        if let Some(value) = line.strip_prefix("host: ") {
            host = value.to_owned();
        } else if let Some(value) = line.strip_prefix("cookie: ") {
            cookie = format!(" {value}");
        }
    }
    let name = host
        .split(".localhost")
        .next()
        .unwrap_or_default()
        .to_owned();
    seen.lock().unwrap().push(format!("{name}{path}{cookie}"));
    if name == "deep.news" {
        // About the time that a nearby server takes to answer.
        thread::sleep(Duration::from_millis(60));
    }
    let (kind, body) = if path == "/worker.js" {
        let ask = format!("fetch('http://ads.localhost:{port}/data', {{mode:'no-cors'}})");
        (
            "text/javascript",
            format!("{ask}.then(() => postMessage('loaded'), () => postMessage('blocked'))"),
        )
    } else if path == "/endless" {
        (
            "text/html",
            "<!doctype html><title>Endless</title><script>setTimeout(() => { for (;;) {} }, 400)</script>"
                .to_owned(),
        )
    } else if path == "/worker" {
        (
            "text/html",
            "<!doctype html><title>Loading</title><script>new Worker('/worker.js').onmessage = \
             e => document.title = `worker ${e.data}`</script>"
                .to_owned(),
        )
    } else if path == "/separators" {
        let urls = SEPARATORS
            .map(|(url, _)| format!("'{}'", url.replace("PORT", &port.to_string())))
            .join(",");
        (
            "text/html",
            format!(
                "<!doctype html><title>Loading</title><script>ran = {{}};\
                 Promise.all([{urls}].map(src => new Promise(done => {{\
                 const e = document.createElement('script'); e.src = src;\
                 e.onload = () => done('loaded'); e.onerror = () => done('blocked');\
                 document.documentElement.append(e) }}))).then(all => document.title = all.join(' '))\
                 </script>"
            ),
        )
    } else if path.ends_with(".js") {
        (
            "text/javascript",
            "ran[document.currentScript.id] = true".to_owned(),
        )
    } else if let Some(next) = path.strip_prefix("/go/") {
        let to = format!("http://{next}.localhost:{port}/");
        (
            "text/html",
            format!(
                "<!doctype html><title>Going</title><script>setTimeout(()=>location='{to}',300)</script>"
            ),
        )
    } else {
        (
            "text/html",
            format!(
                "<!doctype html><title>Loading</title><script>ran = {{}}</script><div id=banner>Ad</div>\
                 <script id=ad src='http://ads.localhost:{port}/ad.js'></script>\
                 <script id=own src='/own.js'></script>\
                 <script>document.title = `ad ${{!!ran.ad}}, own ${{!!ran.own}}, banner ${{\
                 getComputedStyle(banner).display}}`</script>"
            ),
        )
    };
    let _ = write!(
        stream,
        "HTTP/1.1 200 OK\r\nContent-Type: {kind}\r\nContent-Length: {}\r\n\
         Cache-Control: no-store\r\n{}Connection: close\r\n\r\n{body}",
        body.len(),
        match path == "/sign-in" {
            true => "Set-Cookie: session=mine; Max-Age=3600; HttpOnly\r\n",
            false => "",
        }
    );
}

struct Folders {
    _root: tempfile::TempDir,
    home: PathBuf,
    shared: PathBuf,
    sites: PathBuf,
}

impl Folders {
    fn new() -> Result<Self> {
        let root = tempfile::tempdir()?;
        // Match the host. canonicalize() adds a verbatim prefix on Windows
        // that Ladybird rejects as a non-absolute --profile-path.
        let path = std::path::absolute(root.path())?;
        let [home, shared, sites] = ["home", "blocking", "ladybird"].map(|name| path.join(name));
        for dir in [&home, &shared, &sites] {
            fs::create_dir(dir)?;
        }
        Ok(Self {
            _root: root,
            home,
            shared,
            sites,
        })
    }

    fn publish(&self, text: &[u8]) -> Result<String> {
        let hash = Sha256::digest(text)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>();
        fs::write(self.shared.join(format!("{hash}.txt")), text)?;
        Ok(hash)
    }
}

struct Helper {
    child: Child,
    input: Option<ChildStdin>,
    /// A view without a packet is gone.
    events: mpsc::Receiver<(ViewId, Option<Packet>)>,
}

impl Drop for Helper {
    fn drop(&mut self) {
        // EOF asks the adapter to shut down its browser too. Killing the
        // adapter first can leave Windows children holding the test pipes.
        drop(self.input.take());
        if self.wait().is_err() {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}

fn view(id: u32) -> ViewId {
    id.try_into().unwrap()
}

impl Helper {
    fn start(folders: &Folders, saved: bool) -> Result<Self> {
        let runtime = env::var_os("MELLOW_LADYBIRD_RUNTIME").context(NEEDS)?;
        let mut command = Command::new(env!("CARGO_BIN_EXE_mellow-ladybird-browser"));
        command
            .current_dir(&folders.home)
            .env("MELLOW_MODE", mellow_surface::ladybird_protocol(true))
            .env("MELLOW_LADYBIRD_RUNTIME", runtime)
            .env(RULES_DIR, &folders.shared)
            .env_remove("MELLOW_SITES")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped());
        for name in [
            "HOME",
            "TMPDIR",
            "TEMP",
            "TMP",
            "USERPROFILE",
            "APPDATA",
            "LOCALAPPDATA",
        ] {
            command.env(name, &folders.home);
        }
        if saved {
            command.env("MELLOW_SITES", &folders.sites);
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
        Ok(Self {
            input: child.stdin.take(),
            child,
            events,
        })
    }

    fn send(&mut self, command: P) -> Result<()> {
        command.write(self.input.as_mut().context("input")?)
    }

    fn rules(&mut self, generation: u64, base: &str, overlay: Overlay) -> Result<()> {
        self.send(P::Rules(RulesUpdate {
            generation,
            base: base.to_owned(),
            lists: Vec::new(),
            overlay,
        }))
    }

    fn rules_for(
        &mut self,
        space: u32,
        generation: u64,
        base: &str,
        overlay: Overlay,
    ) -> Result<()> {
        let (base, lists) = (base.to_owned(), Vec::new());
        self.send(P::RulesFor {
            space: view(space),
            update: RulesUpdate {
                generation,
                base,
                lists,
                overlay,
            },
        })
    }

    fn open(&mut self, id: u32, url: String, filtering: Option<bool>) -> Result<()> {
        self.open_in(None, id, url, filtering)
    }

    fn open_in(
        &mut self,
        space: Option<u32>,
        id: u32,
        url: String,
        filtering: Option<bool>,
    ) -> Result<()> {
        self.send(P::Prepare(view(id)))?;
        self.send(P::Open {
            space: space.map(view),
            id: view(id),
            size: Size::new(480, 320),
            url,
            shield: false,
            filtering,
            linked: false,
        })
    }

    fn web(&mut self, id: u32, action: W) -> Result<()> {
        self.send(P::Send {
            id: view(id),
            command: Control::Web(action),
        })
    }

    fn close(&mut self, id: u32) -> Result<()> {
        self.send(P::Send {
            id: view(id),
            command: Control::Close,
        })
    }

    /// The page reports that it has no rules, and its view goes.
    fn refused(&mut self, id: u32, url: &str) -> Result<()> {
        self.until(
            id,
            |e| matches!(e, E::Failure { url: u, code } if u == url && *code == RULES_UNUSABLE),
        )?;
        let limit = Duration::from_secs(5);
        while !matches!(self.events.recv_timeout(limit)?, (from, None) if from == view(id)) {}
        Ok(())
    }

    fn gone(&mut self, id: u32) -> Result<()> {
        // A page that answers nothing is given up after half a minute.
        let limit = Duration::from_secs(45);
        while !matches!(self.events.recv_timeout(limit)?, (from, None) if from == view(id)) {}
        Ok(())
    }

    fn until(&mut self, id: u32, mut found: impl FnMut(&E) -> bool) -> Result<()> {
        let end = Instant::now() + Duration::from_secs(20);
        let mut seen = Vec::new();
        loop {
            let left = end.saturating_duration_since(Instant::now());
            let (from, packet) = match self.events.recv_timeout(left) {
                Ok(next) => next,
                Err(error) => {
                    anyhow::bail!("{error}, exit {:?}, saw {seen:?}", self.child.try_wait())
                }
            };
            if let Some(Packet::Event(event)) = packet
                && from == view(id)
            {
                if found(&event) {
                    return Ok(());
                }
                seen.push(format!("{event:?}"));
            }
        }
    }

    fn title(&mut self, id: u32, expected: &str) -> Result<()> {
        self.until(
            id,
            |e| matches!(e, E::Title { title, .. } if title == expected),
        )
        .with_context(|| format!("waiting for {expected:?}"))
    }

    fn applied(&mut self, id: u32, generation: u64) -> Result<()> {
        self.until(id, |e| *e == E::RulesApplied(generation))
    }

    fn wait(&mut self) -> Result<ExitStatus> {
        let end = Instant::now() + Duration::from_secs(20);
        loop {
            if let Some(status) = self.child.try_wait()? {
                return Ok(status);
            }
            ensure!(Instant::now() < end, "the helper keeps running");
            thread::sleep(Duration::from_millis(10));
        }
    }

    fn quit(&mut self) -> Result<()> {
        self.send(P::Shutdown)?;
        ensure!(self.wait()?.success());
        Ok(())
    }
}

const BLOCKED: &str = "ad false, own true, banner none";
const OPEN: &str = "ad true, own true, banner block";

fn off(host: &str) -> SiteRule {
    SiteRule {
        host: format!("{host}.localhost"),
        exact: false,
        on: false,
    }
}

fn sites(sites: Vec<SiteRule>) -> Overlay {
    Overlay {
        sites,
        ..Default::default()
    }
}

#[test]
#[ignore = "requires a Ladybird runtime"]
fn the_first_page_is_blocked() -> Result<()> {
    let (site, folders) = (Site::start()?, Folders::new()?);
    let base = folders.publish(LIST.as_bytes())?;
    let mut helper = Helper::start(&folders, false)?;
    helper.rules(7, &base, Overlay::default())?;
    helper.open(1, site.url("news", "/"), None)?;
    helper.applied(1, 7)?;
    helper.title(1, BLOCKED)?;
    assert_eq!((site.count("ads/ad.js"), site.count("news/own.js")), (0, 1));
    helper.web(1, W::Load(site.url("news", "/worker")))?;
    helper.title(1, "worker blocked")?;
    // A rule for a whole host never refuses a page the owner opens there.
    helper.web(1, W::Load(site.url("ads", "/")))?;
    helper.title(1, "ad false, own false, banner none")?;
    assert_eq!(site.count("ads/"), 1);
    helper.quit()
}

#[test]
#[ignore = "requires a Ladybird runtime"]
fn ladybird_fetches_no_list_itself() -> Result<()> {
    let (site, folders) = (Site::start()?, Folders::new()?);
    // Ladybird downloads one list after another. This one is the first.
    fs::create_dir(folders.sites.join("config"))?;
    fs::write(
        folders.sites.join("config/Settings.json"),
        format!(
            r#"{{"languages":["nl"],"backgroundNetworking":{{"enabled":true,"features":{{
            "contentBlockerSubscriptionUpdates":true}}}},"contentBlockers":{{"enabled":true,
            "customSubscriptions":[{{"identifier":"own","url":"{}","enabled":true}}]}}}}"#,
            site.url("lists", "/list.txt")
        ),
    )?;
    let base = folders.publish(LIST.as_bytes())?;
    let mut helper = Helper::start(&folders, true)?;
    helper.rules(1, &base, Overlay::default())?;
    helper.open(1, site.url("news", "/"), None)?;
    helper.title(1, BLOCKED)?;
    // A live change must not start a download either.
    helper.rules(2, &base, sites(vec![off("news")]))?;
    helper.applied(1, 2)?;
    thread::sleep(Duration::from_secs(1));
    assert_eq!(site.count("lists/list.txt"), 0);
    helper.quit()?;
    let saved = fs::read_to_string(folders.sites.join("config/Settings.json"))?;
    assert!(saved.contains("nl"), "the other settings stay");
    Ok(())
}

#[test]
#[ignore = "requires a Ladybird runtime"]
fn the_site_switch_works_live_and_covers_new_subdomains() -> Result<()> {
    let (site, folders) = (Site::start()?, Folders::new()?);
    let base = folders.publish(LIST.as_bytes())?;
    let mut helper = Helper::start(&folders, false)?;
    helper.rules(1, &base, Overlay::default())?;
    helper.open(1, site.url("news", "/"), None)?;
    helper.title(1, BLOCKED)?;
    helper.open(2, site.url("other", "/"), None)?;
    helper.title(2, BLOCKED)?;

    for generation in [2, 3] {
        // The first change also opens Ladybird's settings page.
        let start = Instant::now();
        helper.rules(
            generation,
            &base,
            sites(if generation == 2 {
                vec![off("news")]
            } else {
                vec![off("news"), off("x")]
            }),
        )?;
        helper.applied(1, generation)?;
        println!("switch {generation}: {} ms", start.elapsed().as_millis());
        helper.applied(2, generation)?;
    }
    helper.web(1, W::Reload { fresh: false })?;
    helper.title(1, OPEN)?;
    // Ladybird does not pass the switch on to workers. The day it does, take
    // this out of the limits that the shield shows.
    helper.web(1, W::Load(site.url("news", "/worker")))?;
    helper.title(1, "worker blocked")?;
    // A subdomain that Ladybird has not seen before, without any reload.
    helper.web(1, W::Load(site.url("shop.news", "/")))?;
    helper.title(1, OPEN)?;
    assert!(site.count("shop.news/") == 1);
    // A link inside the page may need one reload.
    site.clear();
    helper.web(1, W::Load(site.url("news", "/go/deep.news")))?;
    helper.title(1, "Going")?;
    helper.until(
        1,
        |e| matches!(e, E::Title { title, .. } if title.starts_with("ad ")),
    )?;
    println!(
        "link to a new subdomain: {} ad requests",
        site.count("ads/ad.js")
    );
    helper.web(1, W::Reload { fresh: false })?;
    helper.title(1, OPEN)?;
    // The other site keeps its protection, and so does a lookalike.
    site.clear();
    helper.web(2, W::Load(site.url("fakenews", "/")))?;
    helper.title(2, BLOCKED)?;
    assert_eq!(site.count("ads/ad.js"), 0);

    helper.rules(4, &base, Overlay::default())?;
    helper.applied(1, 4)?;
    site.clear();
    helper.web(1, W::Reload { fresh: false })?;
    helper.title(1, BLOCKED)?;
    assert_eq!(site.count("ads/ad.js"), 0);
    helper.quit()
}

#[test]
#[ignore = "requires a Ladybird runtime"]
fn rules_and_switches_change_while_pages_are_open() -> Result<()> {
    let (site, folders) = (Site::start()?, Folders::new()?);
    let base = folders.publish(b"||nothing.localhost^\n")?;
    let mut helper = Helper::start(&folders, false)?;
    let mut overlay = Overlay::default();
    helper.rules(1, &base, overlay.clone())?;
    helper.open(1, site.url("news", "/"), None)?;
    helper.title(1, OPEN)?;
    // The owner's own rules.
    overlay.rules = LIST.into();
    helper.rules(2, &base, overlay.clone())?;
    helper.applied(1, 2)?;
    helper.web(1, W::Reload { fresh: false })?;
    helper.title(1, BLOCKED)?;
    // The global switch, and a Space that decides for itself.
    overlay.enabled = false;
    helper.rules(3, &base, overlay)?;
    helper.applied(1, 3)?;
    helper.web(1, W::Reload { fresh: false })?;
    helper.title(1, OPEN)?;
    helper.web(1, W::Load(site.url("news", "/worker")))?;
    helper.title(1, "worker loaded")?;
    helper.open(2, site.url("space", "/"), Some(true))?;
    helper.title(2, BLOCKED)?;
    // Both share one blocker, so the stricter one wins while it is open.
    helper.web(1, W::Load(site.url("plain", "/")))?;
    helper.title(1, BLOCKED)?;
    helper.close(2)?;
    helper.web(1, W::Reload { fresh: false })?;
    helper.title(1, OPEN)?;
    // Another set of lists.
    let next = folders.publish(LIST.as_bytes())?;
    helper.rules(4, &next, Overlay::default())?;
    helper.applied(1, 4)?;
    helper.web(1, W::Reload { fresh: false })?;
    helper.title(1, BLOCKED)?;
    helper.quit()
}

#[test]
#[ignore = "requires a Ladybird runtime"]
fn a_malicious_page_is_stopped_until_the_owner_opens_it() -> Result<()> {
    let (site, folders) = (Site::start()?, Folders::new()?);
    let base =
        folders.publish(format!("{LIST}||evil.localhost^$document,important\n").as_bytes())?;
    let mut helper = Helper::start(&folders, false)?;
    helper.rules(1, &base, Overlay::default())?;
    helper.open(1, site.url("news", "/"), None)?;
    helper.title(1, BLOCKED)?;
    let evil = site.url("evil", "/");
    for _ in 0..2 {
        helper.web(1, W::Load(evil.clone()))?;
        helper.until(1, |e| {
            assert!(!matches!(e, E::Failure { .. } | E::Address { .. }), "{e:?}");
            matches!(e, E::Stopped { url } if *url == evil)
        })?;
    }
    assert_eq!(site.count("evil/"), 0);
    helper.web(1, W::OpenStopped(evil.clone()))?;
    helper.title(1, OPEN)?;
    assert_eq!(site.count("evil/"), 1);
    // Once only.
    helper.web(1, W::Load(site.url("news", "/")))?;
    helper.title(1, BLOCKED)?;
    helper.web(1, W::Load(evil.clone()))?;
    helper.until(1, |e| matches!(e, E::Stopped { .. }))?;
    assert_eq!(site.count("evil/"), 1);
    // A port that no browser opens says nothing about the site.
    helper.web(1, W::Load("http://news.localhost:6000/".into()))?;
    helper.until(1, |e| {
        assert!(!matches!(e, E::Stopped { .. }), "{e:?}");
        matches!(e, E::Failure { .. })
    })?;
    helper.quit()
}

#[test]
#[ignore = "requires a Ladybird runtime"]
fn a_space_that_blocks_is_never_unfiltered_by_another() -> Result<()> {
    let (site, folders) = (Site::start()?, Folders::new()?);
    let list = format!("{LIST}||evil.localhost^$document,important\n");
    let base = folders.publish(list.as_bytes())?;
    let mut helper = Helper::start(&folders, false)?;
    helper.rules(1, &base, Overlay::default())?;
    // The first Space has blocking off, and a page on two sites.
    helper.open(1, site.url("news", "/"), Some(false))?;
    helper.title(1, OPEN)?;
    helper.open(2, site.url("shop", "/"), Some(false))?;
    helper.title(2, OPEN)?;
    // The second one blocks. Its very first request is on such a site.
    site.clear();
    helper.open(3, site.url("news", "/"), None)?;
    helper.title(3, BLOCKED)?;
    // So is a page that one of its own links opens.
    helper.web(3, W::Load(site.url("other", "/go/shop")))?;
    helper.title(3, "Going")?;
    helper.title(3, BLOCKED)?;
    assert_eq!(site.count("ads/ad.js"), 0);
    helper.web(1, W::Reload { fresh: false })?;
    helper.title(1, BLOCKED)?;
    // Opening a malicious page once would open it for both.
    let evil = site.url("evil", "/");
    helper.web(1, W::OpenStopped(evil.clone()))?;
    helper.until(1, |e| matches!(e, E::Stopped { .. }))?;
    assert_eq!(site.count("evil/"), 0);
    helper.close(3)?;
    helper.web(1, W::OpenStopped(evil))?;
    helper.title(1, OPEN)?;
    helper.web(2, W::Reload { fresh: false })?;
    helper.title(2, OPEN)?;
    helper.quit()
}

#[test]
#[ignore = "requires a Ladybird runtime"]
fn spaces_in_one_profile_keep_their_own_rules_apart_where_it_matters() -> Result<()> {
    let (site, folders) = (Site::start()?, Folders::new()?);
    let base = folders.publish(b"||nothing.localhost^\n")?;
    let mut helper = Helper::start(&folders, false)?;
    helper.rules(1, &base, Overlay::default())?;
    // No rules for this key, so no page. Not even with the first ones.
    let url = site.url("news", "/");
    helper.open_in(Some(7), 1, url.clone(), None)?;
    helper.refused(1, &url)?;
    assert_eq!(site.count("news/"), 0);

    let own = |rules: &str| Overlay {
        rules: rules.into(),
        ..Default::default()
    };
    // Alone, a Space gets exactly what it asked for.
    helper.rules_for(
        1,
        2,
        &base,
        own("||ads.localhost^\n@@||ads.localhost^*/ad.js\n"),
    )?;
    helper.open_in(Some(1), 2, url.clone(), None)?;
    helper.applied(2, 2)?;
    helper.title(2, OPEN)?;
    // The blocking rules of a second Space count for both, and the
    // exception of the first one no longer does.
    helper.rules_for(2, 3, &base, own("###banner\n"))?;
    helper.open_in(Some(2), 3, url.clone(), None)?;
    helper.until(3, |e| {
        assert_ne!(*e, E::RulesApplied(2));
        *e == E::RulesApplied(3)
    })?;
    helper.title(3, BLOCKED)?;
    helper.web(2, W::Reload { fresh: false })?;
    helper.title(2, BLOCKED)?;
    // An exception that both have does.
    helper.rules_for(2, 4, &base, own("###banner\n@@||ads.localhost^*/ad.js\n"))?;
    helper.until(3, |e| *e == E::RulesApplied(4))?;
    helper.web(2, W::Reload { fresh: false })?;
    helper.until(2, |e| {
        assert!(!matches!(e, E::RulesApplied(_)), "only for its own rules");
        matches!(e, E::Title { title, .. } if title == "ad true, own true, banner none")
    })?;

    // Lists that are no good end one Space. The other one goes on.
    helper.rules_for(2, 5, &"c".repeat(64), Overlay::default())?;
    helper.refused(3, &url)?;
    helper.open_in(Some(2), 4, url.clone(), None)?;
    helper.refused(4, &url)?;
    helper.web(2, W::Reload { fresh: false })?;
    helper.title(2, OPEN)?;
    helper.rules_for(2, 6, &base, own("###banner\n"))?;
    helper.open_in(Some(2), 5, url.clone(), None)?;
    helper.title(5, BLOCKED)?;

    // A Space that is gone takes its pages and its rules along.
    helper.send(P::DropSpace(view(2)))?;
    while !matches!(helper.events.recv_timeout(Duration::from_secs(5))?, (id, None) if id == view(5))
    {
    }
    helper.web(2, W::Reload { fresh: false })?;
    helper.title(2, OPEN)?;
    helper.rules_for(2, 7, &base, Overlay::default())?;
    helper.open_in(Some(2), 6, url.clone(), None)?;
    helper.refused(6, &url)?;
    helper.quit()
}

fn holds(folder: &Path, needle: &str, live: bool) -> Result<bool> {
    for entry in fs::read_dir(folder)? {
        let path = entry?.path();
        let kind = path.symlink_metadata()?;
        if path.to_string_lossy().contains(needle) || kind.is_dir() && holds(&path, needle, live)? {
            return Ok(true);
        }
        if kind.is_file() {
            let bytes = match fs::read(&path) {
                Ok(bytes) => bytes,
                // ERROR_SHARING_VIOLATION. Check the entire tree again
                // without exceptions once Ladybird releases its profile.
                Err(error) if cfg!(windows) && live && error.raw_os_error() == Some(32) => continue,
                Err(error) => return Err(error).with_context(|| format!("{path:?}")),
            };
            if String::from_utf8_lossy(&bytes).contains(needle) {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

#[cfg(windows)]
#[test]
fn the_final_privacy_scan_requires_every_profile_file() -> Result<()> {
    use std::os::windows::fs::OpenOptionsExt;
    let folder = tempfile::tempdir()?;
    let path = folder.path().join("profile");
    fs::write(&path, "secret-rule")?;
    let lock = fs::OpenOptions::new().read(true).share_mode(0).open(path)?;
    assert!(!holds(folder.path(), "secret-", true)?);
    assert!(holds(folder.path(), "secret-", false).is_err());
    drop(lock);
    assert!(holds(folder.path(), "secret-", false)?);
    Ok(())
}

#[test]
#[ignore = "requires a Ladybird runtime"]
fn a_private_overlay_stays_in_the_temporary_home() -> Result<()> {
    let (site, folders) = (Site::start()?, Folders::new()?);
    let base = folders.publish(LIST.as_bytes())?;
    for saved in [false, true] {
        let mut helper = Helper::start(&folders, saved)?;
        let overlay = |generation: u64| Overlay {
            sites: vec![off("secret-site")],
            rules: format!("##.secret-rule-{generation}\n"),
            ..Default::default()
        };
        helper.rules(1, &base, overlay(1))?;
        helper.open(1, site.url("news", "/"), None)?;
        helper.title(1, BLOCKED)?;
        helper.rules(2, &base, overlay(2))?;
        helper.applied(1, 2)?;
        let rules = fs::read_to_string(folders.home.join("mellow-rules.txt"))?;
        assert!(rules.contains("secret-rule-2"));
        assert!(!holds(&folders.shared, "secret-rule", false)?);
        assert!(!holds(&folders.sites, "secret-rule", saved)?);
        helper.quit()?;
        for folder in [&folders.home, &folders.shared, &folders.sites] {
            assert!(
                !holds(folder, "secret-", false)?,
                "{folder:?}, saved {saved}"
            );
        }
    }
    Ok(())
}

#[test]
#[ignore = "requires a Ladybird runtime"]
fn unusable_rules_open_no_page() -> Result<()> {
    let site = Site::start()?;
    for case in ["missing", "damaged", "empty", "binary", "late", "absent"] {
        let folders = Folders::new()?;
        let base = match case {
            "missing" => "a".repeat(64),
            "empty" => folders.publish(b"! Title: nothing\n\n")?,
            "binary" => folders.publish(b"||ads.localhost^\n\xff\xfe\n")?,
            _ => folders.publish(LIST.as_bytes())?,
        };
        if case == "damaged" {
            fs::write(
                folders.shared.join(format!("{base}.txt")),
                "||ads.localhosT^\n",
            )?;
        }
        let mut helper = Helper::start(&folders, false)?;
        if !matches!(case, "late" | "absent") {
            helper.rules(1, &base, Overlay::default())?;
        }
        // The helper may be gone before it has read everything.
        let _ = helper.open(1, site.url("news", "/"), None);
        if case == "late" {
            let _ = helper.rules(1, &base, Overlay::default());
        }
        assert_eq!(helper.wait()?.code(), Some(RULES_UNUSABLE), "{case}");
        assert!(site.hits.lock().unwrap().is_empty(), "{case}");
    }
    // A later generation that cannot be used ends the helper as well.
    let folders = Folders::new()?;
    let base = folders.publish(LIST.as_bytes())?;
    let mut helper = Helper::start(&folders, false)?;
    helper.rules(1, &base, Overlay::default())?;
    helper.open(1, site.url("news", "/"), None)?;
    helper.title(1, BLOCKED)?;
    helper.rules(2, &"b".repeat(64), Overlay::default())?;
    assert_eq!(helper.wait()?.code(), Some(RULES_UNUSABLE));
    Ok(())
}

/// A page that no longer answers ends its own view. The helper, and so every
/// other tab of the profile, goes on.
#[test]
#[ignore = "requires a Ladybird runtime"]
fn a_frozen_page_takes_no_other_tab_along() -> Result<()> {
    let (site, folders) = (Site::start()?, Folders::new()?);
    let base = folders.publish(LIST.as_bytes())?;
    let mut helper = Helper::start(&folders, false)?;
    helper.rules(1, &base, Overlay::default())?;
    helper.open(1, site.url("news", "/"), None)?;
    helper.title(1, BLOCKED)?;
    helper.open(2, site.url("other", "/endless"), None)?;
    helper.title(2, "Endless")?;
    let start = Instant::now();
    helper.gone(2)?;
    println!(
        "gave up on the frozen page after {} ms",
        start.elapsed().as_millis()
    );
    helper.web(1, W::Load(site.url("shop", "/")))?;
    helper.title(1, BLOCKED)?;
    helper.quit()
}

/// Giving up on a page ends nothing of Ladybird itself. That would cost the
/// cookies, which it writes only now and then and when it quits.
#[test]
#[ignore = "requires a Ladybird runtime"]
fn a_frozen_page_costs_no_sign_in() -> Result<()> {
    let (site, folders) = (Site::start()?, Folders::new()?);
    let base = folders.publish(LIST.as_bytes())?;
    for round in 0..3 {
        site.clear();
        let mut helper = Helper::start(&folders, true)?;
        helper.rules(1, &base, Overlay::default())?;
        let name = format!("bank{round}");
        helper.open(1, site.url(&name, "/sign-in"), None)?;
        helper.title(1, BLOCKED)?;
        helper.open(2, site.url("other", "/endless"), None)?;
        helper.gone(2)?;
        helper.quit()?;
        let mut helper = Helper::start(&folders, true)?;
        helper.rules(1, &base, Overlay::default())?;
        helper.open(1, site.url(&name, "/"), None)?;
        helper.title(1, BLOCKED)?;
        helper.quit()?;
        assert_eq!(
            site.count(&format!("{name}/ session=mine")),
            1,
            "round {round}"
        );
    }
    Ok(())
}

/// A crash must be over at once. A process that is still writing its memory
/// to disk looks alive to Ladybird, and that file would hold the page.
#[test]
#[cfg(target_os = "linux")]
#[ignore = "requires a Ladybird runtime"]
fn a_crashed_page_fails_alone_and_at_once() -> Result<()> {
    fn renderers(pid: u32) -> Vec<u32> {
        let children = fs::read_to_string(format!("/proc/{pid}/task/{pid}/children"));
        let mut all = Vec::new();
        for pid in children.unwrap_or_default().split_whitespace() {
            let pid = pid.parse().unwrap();
            let name = fs::read_to_string(format!("/proc/{pid}/comm")).unwrap_or_default();
            let name = name.trim();
            if name == "ladybird-render" {
                all.push(pid);
            }
            all.extend(renderers(pid));
        }
        all
    }
    let (site, folders) = (Site::start()?, Folders::new()?);
    let base = folders.publish(LIST.as_bytes())?;
    let mut helper = Helper::start(&folders, false)?;
    helper.rules(1, &base, Overlay::default())?;
    helper.open(1, site.url("news", "/"), None)?;
    helper.title(1, BLOCKED)?;
    let before = renderers(helper.child.id());
    helper.open(2, site.url("other", "/"), None)?;
    helper.title(2, BLOCKED)?;
    let new = renderers(helper.child.id())
        .into_iter()
        .filter(|pid| !before.contains(pid));
    let start = Instant::now();
    for pid in new {
        let limits = fs::read_to_string(format!("/proc/{pid}/limits"))?;
        let core = limits.lines().find(|l| l.starts_with("Max core file size"));
        let expected = match rustix::process::getrlimit(rustix::process::Resource::Core).maximum {
            Some(0) => "0",
            _ => "1",
        };
        assert_eq!(
            core.and_then(|line| line.split_whitespace().nth(5)),
            Some(expected),
            "{core:?}"
        );
        Command::new("kill")
            .args(["-ILL", &pid.to_string()])
            .status()?;
    }
    helper.gone(2)?;
    println!("noticed the crash after {} ms", start.elapsed().as_millis());
    assert!(start.elapsed() < Duration::from_secs(4));
    helper.web(1, W::Load(site.url("shop", "/")))?;
    helper.title(1, BLOCKED)?;
    helper.open(3, site.url("other", "/"), None)?;
    helper.title(3, BLOCKED)?;
    helper.quit()
}

/// `^` stands for the end of an address, or for one character that can't be
/// part of a name. A browser that reads it differently blocks too much.
const SEPARATOR_RULES: &str = "||new.local^\n||ads.localhost^*/a.js|\n\
    ||pop.localhost^\n/n.js^$script\n||cdn.localhost^\n@@||cdn.local^\n\
    ||web.localhost.localhost^\n@@||web.localhost^\n||img.localhost^\n@@||img.localhost^\n";
const SEPARATORS: [(&str, &str); 13] = [
    ("http://new.localhost:PORT/1.js", "loaded"),
    ("http://pop.localhost:PORT/2.js", "blocked"),
    ("http://a.pop.localhost:PORT/3.js", "blocked"),
    ("http://pop.localhost.localhost:PORT/4.js", "loaded"),
    ("http://ads.localhost:PORT/x/a.js", "blocked"),
    ("http://ads.localhost:PORT/x/a.js?1", "loaded"),
    ("http://ads.localhost:PORT/x/b.js", "loaded"),
    ("http://own.localhost:PORT/n.js", "blocked"),
    ("http://own.localhost:PORT/n.js?1", "blocked"),
    ("http://own.localhost:PORT/n.jsx.js", "loaded"),
    // An exception must not reach a longer name.
    ("http://cdn.localhost:PORT/5.js", "blocked"),
    ("http://web.localhost.localhost:PORT/6.js", "blocked"),
    ("http://img.localhost:PORT/7.js", "loaded"),
];

#[test]
#[ignore = "requires a Ladybird runtime"]
fn separators_mean_what_they_mean_elsewhere() -> Result<()> {
    use mellow_blocking::{Flavor, Source, Target, Trust, ladybird_text};
    let (site, folders) = (Site::start()?, Folders::new()?);
    let text = ladybird_text(
        Target {
            flavor: Flavor::Ladybird,
            mobile: false,
        },
        &[Source {
            id: "test",
            text: SEPARATOR_RULES,
            trust: Trust::Standard,
            stop: false,
        }],
    );
    assert_eq!(text.lines().count(), SEPARATOR_RULES.lines().count());
    let base = folders.publish(text.as_bytes())?;
    let mut helper = Helper::start(&folders, false)?;
    helper.rules(1, &base, Overlay::default())?;
    helper.open(1, site.url("news", "/separators"), None)?;
    let expected = SEPARATORS.map(|(_, result)| result).join(" ");
    helper.title(1, &expected)?;
    let hits = site.hits.lock().unwrap().clone();
    for (url, result) in SEPARATORS {
        let (_, path) = url.split_once("PORT").context("port")?;
        let arrived = hits.iter().any(|hit| hit.ends_with(path));
        assert_eq!(arrived, result == "loaded", "{url} in {hits:?}");
    }
    helper.quit()
}

/// The most that an owner can have: 2,000 sites and 48 KiB of rules.
fn full(sites: usize) -> Overlay {
    let line = "||tracker.advertising-network.example^$third-party,domain=news.example\n";
    let mut rules = line.repeat(48 * 1024 / line.len());
    rules.replace_range(..line.len(), "||ads.localhost^\n###banner\n");
    Overlay {
        sites: (0..sites)
            .map(|n| SiteRule {
                host: format!("afdeling-{n:04}.regionale-nieuwssite.example"),
                exact: false,
                on: false,
            })
            .collect(),
        rules,
        ..Default::default()
    }
}

#[test]
#[ignore = "requires a Ladybird runtime"]
fn the_largest_settings_still_work() -> Result<()> {
    let (site, folders) = (Site::start()?, Folders::new()?);
    let base = folders.publish(b"||nothing.localhost^\n")?;
    let mut helper = Helper::start(&folders, false)?;
    let mut overlay = full(1999);
    helper.rules(1, &base, overlay.clone())?;
    helper.open(1, site.url("news", "/"), None)?;
    helper.title(1, BLOCKED)?;
    overlay.sites.push(off("news"));
    let start = Instant::now();
    helper.rules(2, &base, overlay)?;
    helper.applied(1, 2)?;
    println!("one switch among 2000: {} ms", start.elapsed().as_millis());
    helper.web(1, W::Reload { fresh: false })?;
    helper.title(1, OPEN)?;
    helper.quit()?;

    // More than that never leaves the host. A helper that gets it anyway
    // stops before it opens a page.
    site.clear();
    let mut helper = Helper::start(&folders, false)?;
    let update = RulesUpdate {
        generation: 1,
        base,
        lists: Vec::new(),
        overlay: full(2001),
    };
    assert!(P::Rules(update.clone()).write(&mut Vec::new()).is_err());
    let update = serde_json::json!({"Rules": update}).to_string();
    writeln!(helper.input.as_mut().context("input")?, "{update}")?;
    let _ = helper.open(1, site.url("news", "/"), None);
    helper.wait()?;
    assert!(site.hits.lock().unwrap().is_empty());
    Ok(())
}

/// Private memory of the helper and everything that it started.
#[cfg(target_os = "linux")]
fn memory(pid: u32) -> u64 {
    let rollup = fs::read_to_string(format!("/proc/{pid}/smaps_rollup")).unwrap_or_default();
    let own = rollup
        .lines()
        .filter(|l| l.starts_with("Private_"))
        .filter_map(|l| l.split_whitespace().nth(1)?.parse::<u64>().ok())
        .sum::<u64>();
    let children = fs::read_to_string(format!("/proc/{pid}/task/{pid}/children"));
    let children = children.unwrap_or_default();
    own + children
        .split_whitespace()
        .filter_map(|pid| pid.parse().ok())
        .map(memory)
        .sum::<u64>()
}

/// Prints figures and judges none. Use a release build on a quiet machine.
#[test]
#[cfg(target_os = "linux")]
#[ignore = "requires a Ladybird runtime and MELLOW_LADYBIRD_LIST"]
fn measure_the_default_lists() -> Result<()> {
    let Some(path) = env::var_os("MELLOW_LADYBIRD_LIST") else {
        println!("Set MELLOW_LADYBIRD_LIST to the text of the default lists.");
        return Ok(());
    };
    let text = fs::read_to_string(path)?;
    let (site, folders) = (Site::start()?, Folders::new()?);
    let bases = [
        folders.publish(LIST.as_bytes())?,
        folders.publish(&[text.as_bytes(), LIST.as_bytes()].concat())?,
    ];
    let host = |end: &str| {
        let mut hosts = text.lines().filter_map(|line| {
            let host = line.strip_prefix("||")?.strip_suffix(end)?;
            host.ends_with(".com").then(|| format!("http://{host}/"))
        });
        hosts.next().context("a rule for a host")
    };
    let (stopped, ordinary) = (host("^$document,important")?, host("^$third-party")?);
    let mut starts = [Vec::new(), Vec::new()];
    for round in 0..8 {
        for (size, base) in bases.iter().enumerate() {
            site.clear();
            let start = Instant::now();
            let mut helper = Helper::start(&folders, false)?;
            helper.rules(1, base, Overlay::default())?;
            helper.open(1, site.url("news", "/"), None)?;
            while site.count("news/") == 0 {
                ensure!(start.elapsed() < Duration::from_secs(20), "no request");
                thread::sleep(Duration::from_millis(1));
            }
            starts[size].push(start.elapsed().as_millis());
            helper.title(1, BLOCKED)?;
            if round == 0 && size == 1 {
                // There is no network here. Only the blocker can tell them apart.
                helper.web(1, W::Load(stopped.clone()))?;
                helper.until(1, |e| {
                    assert!(!matches!(e, E::Failure { .. }), "{e:?}");
                    matches!(e, E::Stopped { .. })
                })?;
                helper.web(1, W::Load(ordinary.clone()))?;
                helper.until(1, |e| {
                    assert!(!matches!(e, E::Stopped { .. }), "{e:?}");
                    matches!(e, E::Failure { .. })
                })?;
                println!("stopped a site on the real malware lists, and no advertiser");
                helper.web(1, W::Load(site.url("news", "/")))?;
                helper.title(1, BLOCKED)?;
            }
            if round == 0 {
                thread::sleep(Duration::from_secs(1));
                println!(
                    "list {size}: {} MB private",
                    memory(helper.child.id()) / 1024
                );
                let mut overlay = Overlay::default();
                let all = (0..40)
                    .map(|n| off(&format!("site{n}")))
                    .collect::<Vec<_>>();
                for (generation, name, sites, rules) in [
                    (2, "first switch", &all[..1], ""),
                    (3, "switch", &all[..2], ""),
                    (4, "40 switches", &all[..], ""),
                    (5, "40 back on", &all[..0], ""),
                    (6, "own rule", &all[..0], "##.a"),
                ] {
                    overlay.sites = sites.to_vec();
                    overlay.rules = rules.into();
                    let start = Instant::now();
                    helper.rules(generation, base, overlay.clone())?;
                    helper.applied(1, generation)?;
                    println!("list {size}: {name} {} ms", start.elapsed().as_millis());
                    if generation == 3 {
                        println!(
                            "list {size}: {} MB private with switches",
                            memory(helper.child.id()) / 1024
                        );
                    }
                }
            }
            helper.quit()?;
        }
    }
    for (size, times) in starts.iter_mut().enumerate() {
        times.sort_unstable();
        println!("list {size}: first request {times:?} ms");
    }
    Ok(())
}
