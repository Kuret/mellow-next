//! Runtime-to-runtime tests. The older helper predates the shared rules message.
use super::*;
use mellow_blocking::{Flavor, Source, Target, Trust, compile};
use mellow_surface::{Packet, ProfileCommand as P, ProfileReply, RulesUpdate};
use std::{
    fs,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::mpsc,
};

struct Browser {
    child: Child,
    _home: tempfile::TempDir,
    events: mpsc::Receiver<Packet>,
}
impl Drop for Browser {
    fn drop(&mut self) {
        if let Some(mut input) = self.child.stdin.take() {
            let _ = P::Shutdown.write(&mut input);
        }
        let start = Instant::now();
        while self.child.try_wait().ok() == Some(None) && start.elapsed() < Duration::from_secs(5) {
            thread::sleep(Duration::from_millis(20));
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Browser {
    fn start(binary: &Path, mode: &str, store: &Path, rules: &str, stop: &str) -> Result<Self> {
        let home = tempfile::tempdir()?;
        let binary = binary.canonicalize()?;
        let mut command = Command::new(&binary);
        command
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("LD_LIBRARY_PATH", binary.parent().unwrap())
            .env("HOME", home.path())
            .env("TMPDIR", home.path())
            .env("MELLOW_HOST_HOME", home.path())
            .env("MELLOW_MODE", mode)
            .env("MELLOW_PROFILE", "1")
            .env("MELLOW_SITES", store)
            .args([
                "--ozone-platform=headless",
                "--disable-gpu",
                "--disable-background-networking",
                "--no-first-run",
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped());
        let update = if mode == mellow_surface::WEB_PROTOCOL {
            let library = env::var_os(mellow_surface::LIBRARY)
                .map(PathBuf::from)
                .unwrap_or_else(|| {
                    Path::new(env!("CARGO_MANIFEST_DIR"))
                        .join("../../resources/ublock/library.json")
                });
            let compiled = compile(
                Target {
                    flavor: Flavor::Chromium,
                    mobile: false,
                },
                &[
                    Source {
                        id: "fixture",
                        text: rules,
                        trust: Trust::Standard,
                        stop: false,
                    },
                    Source {
                        id: "stop",
                        text: stop,
                        trust: Trust::Standard,
                        stop: true,
                    },
                ],
            )?;
            let base = compiled
                .sha256
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect::<String>();
            fs::write(home.path().join(format!("{base}.rules")), compiled.bytes)?;
            command
                .env(mellow_surface::RULES_DIR, home.path())
                .env(mellow_surface::LIBRARY, library);
            Some(RulesUpdate {
                generation: 1,
                base,
                overlay: Default::default(),
                lists: vec![],
            })
        } else {
            None
        };
        let mut child = command.spawn()?;
        let mut output = BufReader::new(child.stdout.take().unwrap());
        let (send, events) = mpsc::channel();
        thread::spawn(move || {
            while let Ok(Some(reply)) = ProfileReply::read(&mut output) {
                if let Some(packet @ (Packet::Prepared | Packet::Event(_))) = reply.packet
                    && send.send(packet).is_err()
                {
                    break;
                }
            }
        });
        let mut browser = Self {
            child,
            _home: home,
            events,
        };
        if let Some(update) = update {
            browser.send(P::Rules(update))?;
        }
        browser.send(P::Prepare(1.try_into()?))?;
        ensure!(matches!(
            browser.events.recv_timeout(Duration::from_secs(15))?,
            Packet::Prepared
        ));
        Ok(browser)
    }

    fn send(&mut self, message: P) -> Result<()> {
        message.write(self.child.stdin.as_mut().unwrap())
    }
    fn open(&mut self, url: String) -> Result<()> {
        self.send(P::Open {
            space: None,
            id: 1.try_into()?,
            size: Size::new(480, 360),
            url,
            shield: true,
            filtering: None,
            linked: false,
        })
    }
    fn wait(&self, mut test: impl FnMut(&E) -> bool) -> Result<()> {
        let start = Instant::now();
        loop {
            let packet = self
                .events
                .recv_timeout(Duration::from_secs(12).saturating_sub(start.elapsed()))?;
            if let Packet::Event(event) = packet {
                if matches!(
                    event,
                    E::Title { .. }
                        | E::Filtering { .. }
                        | E::Version(_)
                        | E::Stopped { .. }
                        | E::RulesApplied(_)
                ) {
                    eprintln!("{event:?}");
                }
                if test(&event) {
                    return Ok(());
                }
            }
        }
    }
}

fn extension_files(profile: &Path) -> Result<Vec<(PathBuf, u64, std::time::SystemTime)>> {
    let mut files = vec![];
    let root = profile.join("Default/Local Extension Settings");
    if root.exists() {
        for sub in fs::read_dir(root)? {
            for entry in fs::read_dir(sub?.path())? {
                let entry = entry?;
                let meta = entry.metadata()?;
                files.push((entry.path(), meta.len(), meta.modified()?));
            }
        }
    }
    files.sort();
    Ok(files)
}

#[test]
#[ignore = "Requires previous Linux stock and patched CEF helpers"]
fn stock_retains_both_storage_formats_through_two_restarts() -> Result<()> {
    let site = Site::new(String::new())?;
    for (key, mode) in [
        ("MELLOW_PRIOR_PATCHED", "MellowNext-Web-v31-ubo"),
        ("MELLOW_PRIOR_STOCK", "MellowNext-Web-v25"),
    ] {
        let dir = tempfile::tempdir()?;
        let profile = dir.path().join(if key.ends_with("PATCHED") {
            "chromium-ubo"
        } else {
            "chromium"
        });
        fs::create_dir(&profile)?;
        let mut previous = Browser::start(Path::new(&env::var(key)?), mode, &profile, "", "")?;
        previous.open(format!("{}/write-saved", site.origin))?;
        previous.wait(|e|matches!(e,E::Title{title,..} if title=="Ready cookie local page index cache worker"))?;
        drop(previous);
        let before = extension_files(&profile)?;
        if key.ends_with("PATCHED") {
            ensure!(!before.is_empty());
        }
        for _ in 0..2 {
            let mut next = Browser::start(
                Path::new(&env::var("MELLOW_CEF_OSR")?),
                mellow_surface::WEB_PROTOCOL,
                &profile,
                "||ads.example.test^",
                "||malicious.example.test^",
            )?;
            next.open(format!("{}/read-state", site.origin))?;
            next.wait(|e| matches!(e, E::RulesApplied(1)))?;
            next.wait(|e|matches!(e,E::Title{title,..} if title=="Ready cookie local - index cache worker"))?;
            drop(next);
            assert_eq!(extension_files(&profile)?, before);
        }
    }
    Ok(())
}

fn request(site: &mut test_origin::Origin, path: &str) -> Result<test_origin::Request> {
    let deadline = Instant::now() + Duration::from_secs(8);
    loop {
        if let Some(req) = site.poll()? {
            if req.path == "/favicon.ico" {
                req.serve("image/png", "")?;
                continue;
            }
            assert_eq!(req.path, path);
            return Ok(req);
        }
        ensure!(Instant::now() < deadline, "No request for {path}");
        thread::sleep(Duration::from_millis(2));
    }
}

impl Browser {
    fn action(&mut self, action: A) -> Result<()> {
        self.send(P::Send {
            id: 1.try_into()?,
            command: mellow_surface::Control::Web(action),
        })
    }
}

#[test]
#[ignore = "Requires stock Chromium with the pinned library"]
fn first_page_redirect_update_and_stop() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut site = test_origin::Origin::new()?;
    let at = |path: &str| {
        format!(
            "http://127.0.0.1:{port}/{path}",
            port = site.port().unwrap()
        )
    };
    let home = at("first");
    let bad = at("malware");
    let mut b = Browser::start(
        Path::new(&env::var("MELLOW_CEF_OSR")?),
        mellow_surface::WEB_PROTOCOL,
        dir.path(),
        "/blocked.js$script\n/clean$removeparam=tracking\n/replaced.js$script,redirect=noopjs",
        "/malware$document",
    )?;
    b.open(home.clone())?;
    b.wait(|e| matches!(e, E::RulesApplied(1)))?;
    let first = request(&mut site, "/first")?;
    let name = fs::read_dir(b._home.path())?
        .flatten()
        .map(|e| e.path())
        .find(|p| p.extension().is_some_and(|ext| ext == "rules"))
        .unwrap();
    b.send(P::Rules(RulesUpdate {
        generation: 2,
        base: name.file_stem().unwrap().to_str().unwrap().into(),
        overlay: mellow_surface::Overlay {
            enabled: false,
            ..Default::default()
        },
        lists: vec![],
    }))?;
    b.wait(|e| matches!(e, E::RulesApplied(2)))?;
    first.serve("text/html",r#"<link rel=icon href="data:,"><script>
        for (const src of ['/blocked.js?1','/chain']) {
            const script=document.createElement('script'); script.src=src; document.head.append(script);
        }
        onload=()=>fetch('/clean?tracking=x&keep=ok').then(()=>document.title='ready')
    </script>"#)?;
    request(&mut site, "/chain")?.redirect("/blocked.js?2")?;
    request(&mut site, "/clean?keep=ok")?.serve("text/plain", "ok")?;
    b.wait(|e|matches!(e,E::Filtering{enabled:true,blocked:2,recent} if recent.len()==1 && recent[0].count==2))?;
    b.action(A::Reload { fresh: true })?;
    request(&mut site, "/first")?.serve("text/html", "<script src=/blocked.js></script>")?;
    request(&mut site, "/blocked.js")?.serve("text/javascript", "document.title='allowed'")?;
    b.wait(|e| matches!(e,E::Title{title,..} if title=="allowed"))?;
    b.send(P::Rules(RulesUpdate {
        generation: 3,
        base: name.file_stem().unwrap().to_str().unwrap().into(),
        overlay: Default::default(),
        lists: vec![],
    }))?;
    b.wait(|e| matches!(e, E::RulesApplied(3)))?;
    b.action(A::Load(bad.clone()))?;
    b.wait(|e| {
        assert!(!matches!(e, E::Address { .. }));
        matches!(e,E::Stopped{url} if url==&bad)
    })?;
    thread::sleep(Duration::from_millis(350));
    for event in b.events.try_iter() {
        assert!(!matches!(event, Packet::Event(E::Address { .. })))
    }
    while let Some(req) = site.poll()? {
        assert_eq!(req.path, "/favicon.ico");
        req.serve("image/png", "")?;
    }
    b.action(A::OpenStopped(bad))?;
    request(&mut site, "/malware")?.serve("text/html", "<title>confirmed</title>")?;
    b.wait(|e| matches!(e,E::Title{title,..} if title=="confirmed"))
}

#[test]
#[ignore = "Requires stock Chromium with the pinned library"]
fn maximum_rules_update_crosses_the_real_pipe() -> Result<()> {
    use mellow_probe::blocking::Gate;
    use mellow_surface::{Overlay, SiteRule};
    let root = tempfile::tempdir()?;
    let mut b = Browser::start(
        Path::new(&env::var("MELLOW_CEF_OSR")?),
        mellow_surface::WEB_PROTOCOL,
        root.path(),
        "/blocked.js$script",
        "",
    )?;
    let server = Gate::start()?;
    server.ready();
    b.open(server.url())?;
    b.wait(|event| matches!(event, E::RulesApplied(1)))?;
    server.opened(Duration::from_secs(8))?;
    let file = fs::read_dir(b._home.path())?
        .flatten()
        .map(|e| e.path())
        .find(|p| p.extension().is_some_and(|s| s == "rules"))
        .unwrap();
    let mut rules = String::new();
    for index in 0..1500 {
        rules.push_str(&format!("||ads-{index:04}.example^$script\n"));
    }
    while rules.len() + 257 < 48 * 1024 {
        rules.push_str(&format!("!{}\n", "x".repeat(255)));
    }
    rules.push('!');
    rules.push_str(&"x".repeat(48 * 1024 - rules.len()));
    let mut packet = RulesUpdate {
        generation: 2,
        base: file.file_stem().unwrap().to_str().unwrap().into(),
        overlay: Overlay {
            rules,
            sites: (0..2000)
                .map(|i| SiteRule {
                    host: format!("customer-{i:04}.region-01.shop.distribution.example.net"),
                    exact: false,
                    on: false,
                })
                .collect(),
            ..Default::default()
        },
        lists: (0..32).map(|i| format!("{i:064x}")).collect(),
    };
    let bytes = serde_json::to_vec(&packet)?.len();
    let extra = mellow_surface::MAX_RULES_UPDATE.checked_sub(bytes).unwrap();
    for (i, site) in packet.overlay.sites.iter_mut().enumerate() {
        site.host = format!(
            "{}{}",
            "s".repeat(extra / 2000 + usize::from(i < extra % 2000)),
            site.host
        );
    }
    assert!(packet.valid());
    assert_eq!(
        serde_json::to_vec(&packet)?.len(),
        mellow_surface::MAX_RULES_UPDATE
    );
    let at = Instant::now();
    b.send(P::Rules(packet))?;
    b.wait(|event| matches!(event, E::RulesApplied(2)))?;
    eprintln!(
        "256 KiB update including pipe and verification took {:?}",
        at.elapsed()
    );
    Ok(())
}

#[test]
#[ignore = "Requires stock Chromium with the pinned library"]
fn credentialed_cross_site_replacements_are_readable() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut site = test_origin::Origin::new()?;
    let mut other = test_origin::Origin::new()?;
    let mut b = Browser::start(
        Path::new(&env::var("MELLOW_CEF_OSR")?),
        mellow_surface::WEB_PROTOCOL,
        dir.path(),
        "/local.js$script,redirect=noop.js\n/local.js$xhr,redirect=noop.js",
        "",
    )?;
    b.open(format!("http://127.0.0.1:{}/top", site.port()?))?;
    let page=r#"<link rel=icon href="data:,"><script>
const resource="http://localhost:PORT/local.js?";
const req=(name,credentials)=>fetch(resource+name,{credentials}).then(r=>r.ok?r.text():Promise.reject());
const xhr=credentials=>new Promise((resolve,reject)=>{
    const x=new XMLHttpRequest();
    x.open('GET',resource+'xhr'+credentials);
    x.withCredentials=credentials;
    x.onload=()=>x.status===200?resolve():reject();
    x.onerror=reject;
    x.send();
});
const module=mode=>new Promise((resolve,reject)=>{
    const s=document.createElement('script');
    s.type="module";
    s.crossOrigin=mode;
    s.onload=resolve;
    s.onerror=reject;
    s.src=resource+'module'+mode;
    document.head.append(s);
});
Promise.allSettled([req('anonymous','omit'),req('credentialed','include'),xhr(false),xhr(true),module('anonymous'),module('use-credentials')]).then(results=>{
    document.title='CORS '+results.map(r=>r.status).join(' ');
});
</script>"#.replace("PORT",&other.port()?.to_string());
    request(&mut site, "/top")?.serve("text/html", &page)?;
    b.wait(|e| {
        if let E::Title { title, .. } = e
            && title.starts_with("CORS ")
        {
            assert_eq!(
                title,
                "CORS fulfilled fulfilled fulfilled fulfilled fulfilled fulfilled"
            );
            true
        } else {
            false
        }
    })?;
    assert!(other.poll()?.is_none());
    Ok(())
}

fn rejected_key(before_commit: bool) -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut site = test_origin::Origin::new()?;
    let mut browser = Browser::start(
        Path::new(&env::var("MELLOW_CEF_OSR")?),
        mellow_surface::WEB_PROTOCOL,
        dir.path(),
        "/ads.js$script",
        "",
    )?;
    let file = fs::read_dir(browser._home.path())?
        .flatten()
        .map(|e| e.path())
        .find(|p| p.extension().is_some_and(|s| s == "rules"))
        .unwrap();
    let space = 53.try_into()?;
    let mut update = RulesUpdate {
        generation: 1,
        base: file.file_stem().unwrap().to_str().unwrap().into(),
        overlay: Default::default(),
        lists: vec![],
    };
    let url = format!("http://127.0.0.1:{}/pending", site.port()?);
    browser.send(P::RulesFor {
        space,
        update: update.clone(),
    })?;
    update.generation += 1;
    if !before_commit {
        browser.send(P::DropSpace(space))?;
        browser.send(P::RulesFor {
            space,
            update: update.clone(),
        })?;
    }
    browser.send(P::Open {
        id: 1.try_into()?,
        space: Some(space),
        size: Size::new(480, 360),
        url: url.clone(),
        shield: true,
        filtering: None,
        linked: false,
    })?;
    let _hold = if before_commit {
        let request = request(&mut site, "/pending")?;
        update.base = "f".repeat(64);
        browser.send(P::RulesFor { space, update })?;
        Some(request)
    } else {
        None
    };
    browser.wait(|event| matches!(event, E::Failure {url: failed, code: mellow_surface::RULES_UNUSABLE} if *failed == url))?;
    assert!(site.poll()?.is_none());
    Ok(())
}

#[test]
#[ignore = "requires stock CEF"]
fn a_failed_install_reports_the_uncommitted_address() -> Result<()> {
    rejected_key(true)
}

#[test]
#[ignore = "requires stock CEF"]
fn a_late_rules_update_cannot_reopen_a_retired_key() -> Result<()> {
    rejected_key(false)
}

#[test]
#[ignore = "requires stock CEF"]
fn parser_preloads_count_each_blocked_element_once() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut site = test_origin::Origin::new()?;
    let mut browser = Browser::start(
        Path::new(&env::var("MELLOW_CEF_OSR")?),
        mellow_surface::WEB_PROTOCOL,
        dir.path(),
        "/blocked-$script,image,xhr",
        "",
    )?;
    let html = r#"<link rel=icon href="data:,"><script src="/hold.js"></script>
    <script src="/blocked-1.js"></script><script src="/blocked-2.js"></script>
    <img src="/blocked-a.gif"><img src="/blocked-b.gif">
    <script>
      // Nine distinct requests for the same URL must still count nine times.
      const all = Promise.allSettled(Array.from({length:9}, () => fetch('/blocked-fetch')));
      onload=async()=>{await all;setTimeout(()=>document.title='settled ROUND',600)}
    </script>"#;
    browser.open(format!("http://127.0.0.1:{}/counts", site.port()?))?;
    for round in 0..2 {
        if round > 0 {
            browser.action(A::Reload { fresh: true })?;
        }
        request(&mut site, "/counts")?
            .serve("text/html", &html.replace("ROUND", &round.to_string()))?;
        // Let the preload scanner get ahead of the blocked parser.
        let hold = request(&mut site, "/hold.js")?;
        thread::sleep(Duration::from_millis(100));
        hold.serve("text/javascript", "")?;
        let mut total = 0;
        let mut images = 0;
        browser.wait(|e| {
            if let E::Filtering {
                blocked, recent, ..
            } = e
            {
                total = *blocked;
                for hit in recent {
                    if hit.kind == mellow_surface::Kind::Image {
                        images = hit.count;
                    }
                }
            }
            matches!(e,E::Title {title,..} if title==&format!("settled {round}"))
        })?;
        assert_eq!((total, images), (13, 2), "round {round}");
    }
    Ok(())
}

#[test]
#[ignore = "Requires stock Chromium with the pinned library"]
fn same_url_frames_get_their_own_worlds_before_the_first_script() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut site = test_origin::Origin::new()?;
    let url = format!("http://page.localhost:{}/start", site.port()?);
    let mut browser = Browser::start(
        Path::new(&env::var("MELLOW_CEF_OSR")?),
        mellow_surface::WEB_PROTOCOL,
        dir.path(),
        "page.localhost##+js(set-constant, mellowFrame, true)\npage.localhost##.mellow-ad",
        "",
    )?;
    browser.open(url)?;
    // A renderer can commit a sibling frame during an about:blank pause.
    // Both same-URL frames must see the sheet and scriptlet immediately.
    let top = r#"<!doctype html><link rel=icon href="data:,"><body class=mellow-ad>
        <script>
        debugger;
        const seen = new Set();
        const first = String(window.mellowFrame) + '/' + getComputedStyle(document.body).display;
        onmessage = e => {
            if (e.data === first) seen.add(e.source);
            if (seen.size === 2) document.title = first;
        };
        for (const src of ['/same', '/same', 'about:blank']) {
            const frame = document.createElement('iframe');
            frame.src = src;
            document.body.append(frame);
        }
        </script>"#;
    let frame = r#"<!doctype html><body class=mellow-ad><script>
        parent.postMessage(String(window.mellowFrame) + '/' + getComputedStyle(document.body).display, '*');
        </script>"#;
    for title in ["true/none", "undefined/block"] {
        if title == "undefined/block" {
            let path = fs::read_dir(browser._home.path())?
                .flatten()
                .map(|e| e.path())
                .find(|p| p.extension().is_some_and(|ext| ext == "rules"))
                .unwrap();
            browser.send(P::Rules(RulesUpdate {
                generation: 2,
                base: path.file_stem().unwrap().to_str().unwrap().into(),
                overlay: mellow_surface::Overlay {
                    enabled: false,
                    ..Default::default()
                },
                lists: vec![],
            }))?;
            browser.wait(|e| matches!(e, E::RulesApplied(2)))?;
            browser.action(A::Reload { fresh: true })?;
        }
        request(&mut site, "/start")?.serve("text/html", top)?;
        for _ in 0..2 {
            request(&mut site, "/same")?.serve("text/html", frame)?;
        }
        browser.wait(|e| matches!(e,E::Title{title:observed,..} if observed==title))?;
    }
    Ok(())
}
