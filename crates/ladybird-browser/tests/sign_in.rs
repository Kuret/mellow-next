//! Sign-in through the adapter's own pipe, with a Ladybird runtime that has
//! helpers/ladybird/fill-target.patch, or a stock one to see it refuse.
//!
//! Everything is made up: a loopback HTTPS site with a certificate that
//! only this test's browser trusts, and values that no account has. The
//! page never echoes a value. Its title says how long each field is and
//! gives a checksum, which is how the test knows what was written.
#![cfg(target_os = "linux")]
use anyhow::{Context, Result, ensure};
use mellow_surface::{
    Control, Overlay, Packet, ProfileCommand as P, ProfileReply, RULES_DIR, RulesUpdate, Size,
    ViewId, WebAction as W, WebEvent as E,
    forms::{
        Capabilities, Command, Document, Event, Field, Form, Purpose, Reason, Role, Secret, Target,
    },
    write_forms,
};
use sha2::{Digest, Sha256};
use std::{
    env, fs,
    io::{BufReader, Read, Write},
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::{Child, ChildStdin, Command as Process, Stdio},
    sync::{Arc, Mutex, mpsc},
    thread,
    time::{Duration, Instant},
};

const NEEDS: &str = "Set MELLOW_LADYBIRD_RUNTIME to a Ladybird browser.";
const USER: &str = "fixture-user@site.test";
/// Nothing but the private frame and the renderer may ever hold this.
const PASS: &str = "Mellow-Canary-7f3a9c51-password";

const SERVER: &str = r#"
import ssl, sys
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
folder = sys.argv[1]
page = open(folder + "/form.html", "rb").read()
class Page(BaseHTTPRequestHandler):
    def do_GET(self):
        self.send_response(200)
        self.send_header("Content-Type", "text/html; charset=utf-8")
        self.send_header("Content-Length", str(len(page)))
        self.send_header("Cache-Control", "no-store")
        self.end_headers()
        self.wfile.write(page)
    def log_message(self, *_):
        pass
def serve(secure):
    server = ThreadingHTTPServer(("127.0.0.1", 0), Page)
    if secure:
        context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
        context.load_cert_chain(folder + "/site.crt", folder + "/site.key")
        server.socket = context.wrap_socket(server.socket, server_side=True)
    return server
servers = [serve(True), serve(False)]
open(folder + "/ports.part", "w").write(" ".join(str(s.server_port) for s in servers))
import os, threading
os.rename(folder + "/ports.part", folder + "/ports")
threading.Thread(target=servers[1].serve_forever, daemon=True).start()
servers[0].serve_forever()
"#;

/// One page for every case. `?case=` picks what the page does, and when.
const FORM: &str = r#"<!doctype html><meta charset=utf-8><title>loading</title>
<style>input { display: block; margin: 8px; width: 200px; height: 24px }</style>
<form id=f><input id=user name=user><input id=pass name=pass type=password>
<input id=other type=checkbox><button>Sign in</button></form>
<script>
const mode = new URLSearchParams(location.search).get('case') || 'basic';
let inputs = 0, submits = 0, changed = '';
const sum = text => [...text].reduce((a, c) => (a * 31 + c.charCodeAt(0)) >>> 0, 7);
const say = field => field ? `${field.value.length}:${sum(field.value)}` : 'gone';
const show = () => document.title = `${mode} user=${say(document.getElementById('user'))} ` +
    `pass=${say(document.getElementById('pass'))} inputs=${inputs} submits=${submits}${changed}`;
f.addEventListener('submit', event => { event.preventDefault(); submits++; show(); });
document.addEventListener('input', () => { inputs++; show(); }, true);
const cover = () => {
    const box = document.createElement('div');
    box.style.cssText = 'position:fixed;inset:0;background:white';
    document.body.append(box);
};
const during = {
    swap() { const next = pass.cloneNode(); next.value = ''; pass.replaceWith(next); },
    retype() { pass.type = 'text'; },
    cover,
    detach() { pass.remove(); },
    readonly() { pass.readOnly = true; },
};
// While the browser fills the first field, the page changes the second.
if (during[mode]) user.addEventListener('input', () => { during[mode](); changed = ' changed'; show(); }, { once: true });
// The browser moves focus to the first field, and the page moves it on.
if (mode === 'steal') user.addEventListener('focus', () => { other.focus(); changed = ' changed'; show(); });
if (mode === 'hidden') pass.style.visibility = 'hidden';
if (mode === 'covered') cover();
if (mode === 'transparent') pass.style.opacity = '0';
if (mode === 'invisible') pass.parentElement.style.opacity = '0';
if (mode === 'tiny') pass.style.cssText = 'width:2px;height:2px;padding:0;border:0';
if (mode === 'locked') pass.readOnly = true;
if (mode === 'new') pass.autocomplete = 'new-password';
if (mode === 'two') { const again = pass.cloneNode(); again.id = 'again'; pass.after(again); }
if (mode === 'sandbox') document.body.innerHTML = '<iframe sandbox="allow-scripts" src="?case=basic"></iframe>';
if (mode === 'frame') document.body.innerHTML = '<iframe src="?case=basic"></iframe>';
if (mode === 'late') setTimeout(() => { pass.autocomplete = 'new-password'; changed = ' changed'; show(); }, 2500);
document.getElementById('pass')?.focus();
show();
</script>"#;

fn sum(text: &str) -> u32 {
    text.encode_utf16()
        .fold(7u32, |a, c| a.wrapping_mul(31).wrapping_add(c.into()))
}

fn says(mode: &str, user: &str, pass: &str, inputs: u32, changed: bool) -> String {
    let field = |text: &str| format!("{}:{}", text.encode_utf16().count(), sum(text));
    format!(
        "{mode} user={} pass={} inputs={inputs} submits=0{}",
        field(user),
        field(pass),
        if changed { " changed" } else { "" }
    )
}

struct Site {
    folder: tempfile::TempDir,
    server: Child,
    secure: u16,
    plain: u16,
}

impl Drop for Site {
    fn drop(&mut self) {
        let _ = self.server.kill();
        let _ = self.server.wait();
    }
}

impl Site {
    fn start() -> Result<Self> {
        let folder = tempfile::tempdir()?;
        let path = |name: &str| folder.path().join(name);
        fs::write(path("form.html"), FORM)?;
        let made = Process::new("openssl")
            .args([
                "req",
                "-x509",
                "-newkey",
                "ec",
                "-pkeyopt",
                "ec_paramgen_curve:prime256v1",
            ])
            .args([
                "-nodes",
                "-days",
                "2",
                "-subj",
                "/CN=Mellow sign-in fixture",
            ])
            .args([
                "-addext",
                "subjectAltName=DNS:localhost,DNS:other.localhost",
            ])
            .args(["-addext", "basicConstraints=critical,CA:TRUE"])
            .arg("-keyout")
            .arg(path("site.key"))
            .arg("-out")
            .arg(path("site.crt"))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .context("openssl")?;
        ensure!(made.success(), "no certificate");
        let server = Process::new("python3")
            .args(["-I", "-c", SERVER])
            .arg(folder.path())
            .stdin(Stdio::null())
            .spawn()
            .context("python3")?;
        let mut site = Self {
            folder,
            server,
            secure: 0,
            plain: 0,
        };
        let end = Instant::now() + Duration::from_secs(10);
        let ports = loop {
            if let Ok(ports) = fs::read_to_string(site.folder.path().join("ports")) {
                break ports;
            }
            ensure!(
                Instant::now() < end && site.server.try_wait()?.is_none(),
                "no site"
            );
            thread::sleep(Duration::from_millis(20));
        };
        let mut ports = ports.split(' ').map(str::parse);
        site.secure = ports.next().context("port")??;
        site.plain = ports.next().context("port")??;
        Ok(site)
    }

    fn origin(&self) -> String {
        format!("https://localhost:{}", self.secure)
    }

    fn url(&self, mode: &str) -> String {
        format!("{}/?case={mode}", self.origin())
    }
}

fn view(id: u32) -> ViewId {
    id.try_into().unwrap()
}

struct Helper {
    child: Child,
    input: Option<ChildStdin>,
    events: mpsc::Receiver<(ViewId, Option<Packet>)>,
    /// Every byte the adapter wrote to the shell.
    output: Arc<Mutex<Vec<u8>>>,
    root: tempfile::TempDir,
    titles: Vec<String>,
    forms: Vec<Event>,
}

struct Tee<R>(R, Arc<Mutex<Vec<u8>>>);
impl<R: Read> Read for Tee<R> {
    fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
        let count = self.0.read(buffer)?;
        self.1.lock().unwrap().extend_from_slice(&buffer[..count]);
        Ok(count)
    }
}

impl Drop for Helper {
    fn drop(&mut self) {
        drop(self.input.take());
        let end = Instant::now() + Duration::from_secs(10);
        while Instant::now() < end && matches!(self.child.try_wait(), Ok(None)) {
            thread::sleep(Duration::from_millis(10));
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Helper {
    /// The runtime trusts the fixture's certificate and nothing else new.
    fn start(site: &Site) -> Result<Self> {
        let runtime = PathBuf::from(env::var_os("MELLOW_LADYBIRD_RUNTIME").context(NEEDS)?);
        let root = tempfile::tempdir()?;
        let path = std::path::absolute(root.path())?;
        let [home, shared] = ["home", "blocking"].map(|name| path.join(name));
        fs::create_dir(&home)?;
        fs::create_dir(&shared)?;
        let list = b"||ads.invalid^\n";
        let base = Sha256::digest(list)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>();
        fs::write(shared.join(format!("{base}.txt")), list)?;
        let launcher = path.join("ladybird");
        fs::write(
            &launcher,
            format!(
                "#!/bin/sh\nexec '{}' \"$@\" --certificate '{}' 2>'{}'\n",
                runtime.display(),
                site.folder.path().join("site.crt").display(),
                path.join("browser.log").display()
            ),
        )?;
        fs::set_permissions(&launcher, fs::Permissions::from_mode(0o700))?;
        let mut command = Process::new(env!("CARGO_BIN_EXE_mellow-ladybird-browser"));
        command
            .current_dir(&home)
            .env("MELLOW_MODE", mellow_surface::ladybird_protocol(true))
            .env("MELLOW_LADYBIRD_RUNTIME", &launcher)
            .env(RULES_DIR, &shared)
            .env_remove("MELLOW_SITES")
            .env("HOME", &home)
            .env("TMPDIR", &home)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(fs::File::create(path.join("stderr"))?);
        let mut child = command.spawn()?;
        let output = Arc::new(Mutex::new(Vec::new()));
        let tee = Tee(child.stdout.take().context("output")?, output.clone());
        let mut reader = BufReader::new(tee);
        let (sender, events) = mpsc::channel();
        thread::spawn(move || {
            while let Ok(reply) = ProfileReply::read(&mut reader) {
                if let Some(ProfileReply { id, packet }) = reply
                    && sender.send((id, packet)).is_err()
                {
                    break;
                }
            }
        });
        let mut helper = Self {
            input: child.stdin.take(),
            child,
            events,
            output,
            root,
            titles: Vec::new(),
            forms: Vec::new(),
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

    fn private(&mut self, command: Command) -> Result<()> {
        let input = self.input.as_mut().context("input")?;
        write_forms(input, Some(view(1)), command)?;
        Ok(input.flush()?)
    }

    fn web(&mut self, action: W) -> Result<()> {
        self.send(P::Send {
            id: view(1),
            command: Control::Web(action),
        })
    }

    fn open(&mut self, url: String, linked: bool) -> Result<()> {
        self.send(P::Prepare(view(1)))?;
        self.send(P::Open {
            space: None,
            id: view(1),
            size: Size::new(480, 320),
            url,
            shield: false,
            filtering: None,
            linked,
        })?;
        self.web(W::Focus(true))
    }

    /// Take what the adapter sent until `found`, or for `limit` if it never is.
    fn pump(&mut self, limit: Duration, mut found: impl FnMut(&Self) -> bool) -> Result<bool> {
        let end = Instant::now() + limit;
        loop {
            if found(self) {
                return Ok(true);
            }
            let left = end.saturating_duration_since(Instant::now());
            match self.events.recv_timeout(left) {
                Ok((_, Some(Packet::Event(E::Title { title, .. })))) => self.titles.push(title),
                Ok((_, Some(Packet::Forms(event)))) => self.forms.push(event),
                Ok((_, None)) => anyhow::bail!("the view is gone, titles {:?}", self.titles),
                Ok(_) => {}
                Err(mpsc::RecvTimeoutError::Timeout) => return Ok(false),
                Err(error) => {
                    // A debug build says why it stopped, without page data.
                    let log = fs::read_to_string(self.root.path().join("stderr"));
                    let browser = fs::read_to_string(self.root.path().join("browser.log"));
                    anyhow::bail!(
                        "{error}, exit {:?}, {log:?}, {browser:?}",
                        self.child.try_wait()
                    )
                }
            }
        }
    }

    fn title(&mut self, expected: &str) -> Result<()> {
        let seen = self.pump(Duration::from_secs(25), |h| {
            h.titles.last().is_some_and(|t| t == expected)
        })?;
        ensure!(seen, "waiting for {expected:?}, saw {:?}", self.titles);
        Ok(())
    }

    fn capabilities(&mut self) -> Result<Capabilities> {
        let found = |h: &Self| h.forms.iter().any(|e| matches!(e, Event::Capabilities(_)));
        ensure!(
            self.pump(Duration::from_secs(25), found)?,
            "no capabilities"
        );
        let position = self
            .forms
            .iter()
            .position(|e| matches!(e, Event::Capabilities(_)));
        let Event::Capabilities(caps) = self.forms.remove(position.unwrap()) else {
            unreachable!()
        };
        Ok(caps)
    }

    /// The form that the browser reports, once it has one.
    fn form(&mut self) -> Result<Target> {
        let found = |h: &Self| matches!(h.forms.last(), Some(Event::Forms { forms, .. }) if !forms.is_empty());
        ensure!(
            self.pump(Duration::from_secs(25), found)?,
            "no form, titles {:?}",
            self.titles
        );
        let Some(Event::Forms {
            document,
            revision,
            forms,
            ..
        }) = self.forms.pop()
        else {
            unreachable!()
        };
        let Form {
            id,
            purpose,
            fields,
            ..
        } = forms.into_iter().next().unwrap();
        Ok(Target {
            document,
            revision,
            id,
            purpose,
            fields,
        })
    }

    fn answer(&mut self, ticket: u64) -> Result<Event> {
        let found = |h: &Self| {
            h.forms.iter().any(|e| {
                matches!(e, Event::Prepared { ticket: t, .. } | Event::Filled { ticket: t, .. }
                    | Event::Refused { ticket: t, .. } if *t == ticket)
            })
        };
        ensure!(self.pump(Duration::from_secs(25), found)?, "no answer");
        let position = self.forms.iter().position(|e| {
            matches!(e, Event::Prepared { ticket: t, .. } | Event::Filled { ticket: t, .. }
                | Event::Refused { ticket: t, .. } if *t == ticket)
        });
        Ok(self.forms.remove(position.unwrap()))
    }

    fn watch(&mut self) -> Result<Capabilities> {
        self.forms.retain(|e| !matches!(e, Event::Capabilities(_)));
        self.private(Command::Watch {
            forms: true,
            submits: false,
            generation: 4,
        })?;
        self.capabilities()
    }

    fn prepare(&mut self, ticket: u64, target: &Target) -> Result<Event> {
        self.private(Command::Prepare {
            ticket,
            target: target.clone(),
        })?;
        self.answer(ticket)
    }

    fn fill(&mut self, ticket: u64, target: &Target) -> Result<Event> {
        let values = target
            .roles()
            .into_iter()
            .map(|role| {
                let text = if role == Role::Username { USER } else { PASS };
                Ok((role, Secret::new(text.as_bytes().to_vec())?))
            })
            .collect::<Result<_>>()?;
        self.private(Command::Fill {
            ticket,
            target: target.clone(),
            values,
        })?;
        self.answer(ticket)
    }

    /// Stop the adapter and its browser, and look for the password in
    /// everything they left behind.
    fn finish(mut self) -> Result<()> {
        self.send(P::Shutdown)?;
        let end = Instant::now() + Duration::from_secs(20);
        while self.child.try_wait()?.is_none() {
            ensure!(Instant::now() < end, "the helper keeps running");
            thread::sleep(Duration::from_millis(10));
        }
        let holds = |bytes: &[u8]| bytes.windows(PASS.len()).any(|w| w == PASS.as_bytes());
        ensure!(
            !holds(&self.output.lock().unwrap()),
            "the password left the adapter"
        );
        let mut folders = vec![self.root.path().to_owned()];
        let mut files = 0;
        while let Some(folder) = folders.pop() {
            for entry in fs::read_dir(folder)? {
                let path = entry?.path();
                let kind = fs::symlink_metadata(&path)?;
                if kind.is_dir() {
                    folders.push(path);
                } else if kind.is_file() {
                    files += 1;
                    ensure!(
                        !holds(&fs::read(&path)?),
                        "the password is in {}",
                        rel(&path)
                    );
                }
            }
        }
        ensure!(files > 2, "no profile to look through");
        Ok(())
    }
}

fn rel(path: &Path) -> String {
    path.file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into()
}

fn refused(event: &Event, reason: Reason) -> bool {
    matches!(event, Event::Refused { reason: r, .. } if *r == reason)
}

/// A page with the form in focus, in a runtime that can fill it.
fn ready(site: &Site, mode: &str) -> Result<(Helper, Target)> {
    let mut helper = Helper::start(site)?;
    helper.open(site.url(mode), false)?;
    ensure!(
        helper.capabilities()?.fill,
        "this runtime has no bound write"
    );
    ensure!(helper.watch()?.fill);
    helper.title(&says(mode, "", "", 0, false))?;
    let target = helper.form()?;
    ensure!(target.document.top_level() && target.document.origin == site.origin());
    ensure!(target.roles() == [Role::Username, Role::CurrentPassword]);
    Ok((helper, target))
}

#[test]
#[ignore = "requires a patched Ladybird runtime"]
fn a_chosen_login_fills_the_focused_form_once() -> Result<()> {
    let site = Site::start()?;
    let (mut helper, target) = ready(&site, "basic")?;
    ensure!(
        matches!(helper.prepare(1, &target)?, Event::Prepared { target: t, .. } if t == target)
    );
    ensure!(
        matches!(helper.fill(1, &target)?, Event::Filled { roles, .. } if roles == target.roles())
    );
    // One edit for each field, nothing submitted.
    helper.title(&says("basic", USER, PASS, 2, false))?;
    // The ticket is used up, and the old target is no reason to write again.
    ensure!(refused(&helper.fill(1, &target)?, Reason::Stale));
    ensure!(!helper.pump(Duration::from_secs(1), |h| {
        h.titles.last().unwrap().contains("inputs=3")
    })?);
    helper.finish()
}

#[test]
#[ignore = "requires a patched Ladybird runtime"]
fn one_chosen_field_is_filled_alone() -> Result<()> {
    let site = Site::start()?;
    let (mut helper, mut target) = ready(&site, "basic")?;
    target.fields.remove(0);
    ensure!(matches!(
        helper.prepare(1, &target)?,
        Event::Prepared { .. }
    ));
    ensure!(matches!(helper.fill(1, &target)?, Event::Filled { .. }));
    helper.title(&says("basic", "", PASS, 1, false))?;
    helper.finish()
}

#[test]
#[ignore = "requires a patched Ladybird runtime"]
fn a_form_that_changes_during_the_write_gets_no_second_value() -> Result<()> {
    let site = Site::start()?;
    for mode in ["swap", "retype", "cover", "detach", "readonly"] {
        let (mut helper, target) = ready(&site, mode)?;
        ensure!(
            matches!(helper.prepare(1, &target)?, Event::Prepared { .. }),
            "{mode}"
        );
        ensure!(
            refused(&helper.fill(1, &target)?, Reason::Partial),
            "{mode}"
        );
        let pass = if mode == "detach" {
            "gone".to_owned()
        } else {
            format!("0:{}", sum(""))
        };
        let expected = format!(
            "{mode} user={}:{} pass={pass} inputs=1 submits=0 changed",
            USER.len(),
            sum(USER)
        );
        helper.title(&expected)?;
        helper.finish()?;
    }
    Ok(())
}

#[test]
#[ignore = "requires a patched Ladybird runtime"]
fn a_page_that_moves_focus_away_gets_nothing() -> Result<()> {
    let site = Site::start()?;
    let (mut helper, target) = ready(&site, "steal")?;
    ensure!(matches!(
        helper.prepare(1, &target)?,
        Event::Prepared { .. }
    ));
    ensure!(refused(&helper.fill(1, &target)?, Reason::Unsafe));
    helper.title(&says("steal", "", "", 0, true))?;
    helper.finish()
}

#[test]
#[ignore = "requires a patched Ladybird runtime"]
fn a_target_the_browser_cannot_vouch_for_is_never_reported() -> Result<()> {
    let site = Site::start()?;
    let plain = format!("http://localhost:{}/?case=basic", site.plain);
    let mut pages: Vec<(String, String)> = [
        "hidden",
        "covered",
        "transparent",
        "invisible",
        "tiny",
        "locked",
        "new",
        "two",
    ]
    .map(|mode| (site.url(mode), says(mode, "", "", 0, false)))
    .into();
    for mode in ["frame", "sandbox"] {
        pages.push((
            site.url(mode),
            format!("{mode} user=gone pass=gone inputs=0 submits=0"),
        ));
    }
    pages.push((plain, says("basic", "", "", 0, false)));
    for (url, title) in pages {
        let mut helper = Helper::start(&site)?;
        helper.open(url.clone(), false)?;
        ensure!(helper.watch()?.fill);
        helper.title(&title)?;
        let reported = helper.pump(Duration::from_millis(1500), |h| {
            h.forms.iter().any(|e| matches!(e, Event::Forms { .. }))
        })?;
        ensure!(!reported, "{url}");
        helper.finish()?;
    }
    Ok(())
}

#[test]
#[ignore = "requires a patched Ladybird runtime"]
fn nothing_is_filled_after_the_page_or_the_view_changed() -> Result<()> {
    let site = Site::start()?;
    // A reload of the same address is another document.
    let (mut helper, target) = ready(&site, "basic")?;
    ensure!(matches!(
        helper.prepare(1, &target)?,
        Event::Prepared { .. }
    ));
    helper.titles.clear();
    helper.web(W::Reload { fresh: false })?;
    helper.title(&says("basic", "", "", 0, false))?;
    ensure!(refused(&helper.fill(1, &target)?, Reason::Stale));
    // Nor does the old target prepare against the new document.
    let next = helper.form()?;
    ensure!(next.document != target.document && next.roles() == target.roles());
    ensure!(refused(&helper.prepare(2, &target)?, Reason::Stale));
    ensure!(!helper.pump(Duration::from_secs(1), |h| {
        h.titles.last().unwrap().contains("inputs=1")
    })?);
    helper.finish()?;

    // The window lost focus while the owner approved.
    let (mut helper, target) = ready(&site, "basic")?;
    ensure!(matches!(
        helper.prepare(1, &target)?,
        Event::Prepared { .. }
    ));
    helper.web(W::Focus(false))?;
    ensure!(refused(&helper.fill(1, &target)?, Reason::Stale));
    // Without focus the browser reports no form, and prepares none.
    ensure!(refused(&helper.prepare(2, &target)?, Reason::Stale));
    helper.finish()?;

    // The page changed its form by itself after the approval.
    let (mut helper, target) = ready(&site, "late")?;
    ensure!(matches!(
        helper.prepare(1, &target)?,
        Event::Prepared { .. }
    ));
    helper.title(&says("late", "", "", 0, true))?;
    ensure!(refused(&helper.fill(1, &target)?, Reason::Stale));
    ensure!(!helper.pump(Duration::from_secs(1), |h| {
        h.titles.last().unwrap().contains("inputs=1")
    })?);
    helper.finish()?;

    // A pane of a linked comparison says nothing and takes nothing.
    let mut helper = Helper::start(&site)?;
    helper.open(site.url("basic"), true)?;
    ensure!(helper.watch()? == Capabilities::default());
    ensure!(refused(&helper.prepare(1, &target)?, Reason::Unsupported));
    ensure!(refused(&helper.fill(1, &target)?, Reason::Unsupported));
    helper.finish()
}

#[test]
#[ignore = "requires a stock Ladybird runtime"]
fn a_stock_runtime_refuses_and_keeps_working() -> Result<()> {
    let site = Site::start()?;
    let mut helper = Helper::start(&site)?;
    helper.open(site.url("basic"), false)?;
    helper.title(&says("basic", "", "", 0, false))?;
    ensure!(helper.watch()? == Capabilities::default());
    // About what a patched runtime would report for this page.
    let target = Target {
        document: Document {
            generation: 4,
            top: 1,
            frame: 1,
            frame_id: 0,
            top_origin: site.origin(),
            origin: site.origin(),
        },
        revision: 1,
        id: 1,
        purpose: Purpose::SignIn,
        fields: vec![Field {
            id: 2,
            role: Role::CurrentPassword,
            min: None,
            max: None,
            patterned: false,
        }],
    };
    ensure!(refused(&helper.prepare(1, &target)?, Reason::Unsupported));
    ensure!(refused(&helper.fill(1, &target)?, Reason::Unsupported));
    ensure!(!helper.pump(Duration::from_millis(1500), |h| {
        h.forms.iter().any(|e| matches!(e, Event::Forms { .. }))
    })?);
    // The page still loads and answers afterwards.
    helper.titles.clear();
    helper.web(W::Reload { fresh: false })?;
    helper.title(&says("basic", "", "", 0, false))?;
    helper.finish()
}
