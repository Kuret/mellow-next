//! Disposable panes and regular Ladybird tabs with an isolated test site.
#![cfg(all(feature = "windows-ladybird", any(windows, target_os = "linux")))]

mod support;
use anyhow::{Result, ensure};
use mellow_host::{
    Button, Edit, Host, Input, SiteData, Size, WebAction, WebEvent, browse_ladybird,
};
use std::{
    io::{BufRead, BufReader, Write},
    net::TcpListener,
    path::PathBuf,
    thread,
    time::{Duration, Instant},
};

#[test]
fn refuse_an_implicit_helper_or_a_privileged_address() -> Result<()> {
    let size = Size::new(640, 480);
    let exe = std::env::current_exe()?;
    let dir = tempfile::tempdir()?;
    let url = "https://example.test/";
    assert!(browse_ladybird("mellow-ladybird".as_ref(), url, size).is_err());
    assert!(browse_ladybird(dir.path(), url, size).is_err());
    assert!(browse_ladybird(&dir.path().join("missing"), url, size).is_err());
    for url in [
        "file:///etc/hosts",
        "javascript:alert(1)",
        "data:text/html,x",
    ] {
        assert!(browse_ladybird(&exe, url, size).is_err());
    }
    Ok(())
}

#[test]
#[cfg(target_os = "linux")]
fn the_helper_gets_a_disposable_home_then_resize_rules_and_load() -> Result<()> {
    support::seed();
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir()?;
    let helper = dir.path().join("helper");
    let log = dir.path().join("log");
    std::fs::write(
        &helper,
        format!(
            "#!/bin/sh\nread -r size\nread -r rules\nread -r load\n\
             printf '%s\\n' \"$MELLOW_MODE\" \"$HOME\" \"$size\" \"$rules\" \"$load\" > '{0}.part'\n\
             mv '{0}.part' '{0}'\nread -r close\n",
            log.display()
        ),
    )?;
    std::fs::set_permissions(&helper, std::fs::Permissions::from_mode(0o700))?;
    let host = browse_ladybird(&helper, "https://example.test/", Size::new(640, 480))?;
    ensure!(!host.can_request_capture() && !host.can_inspect() && !host.uses_saved_site_data());
    let end = Instant::now() + Duration::from_secs(5);
    while !log.exists() {
        ensure!(Instant::now() < end, "{:?}", host.error());
        thread::sleep(Duration::from_millis(10));
    }
    let text = std::fs::read_to_string(log)?;
    let lines: Vec<_> = text.lines().collect();
    ensure!(lines[0] == mellow_surface::ladybird_protocol(false));
    ensure!(lines[2].contains("Resize"), "{text}");
    ensure!(lines[3].contains("Rules"), "{text}");
    ensure!(
        lines[4] == r#"{"Web":{"Load":"https://example.test/"}}"#,
        "{text}"
    );
    let home = PathBuf::from(lines[1]);
    ensure!(home.is_dir());
    drop(host);
    ensure!(!home.exists());
    Ok(())
}

#[test]
#[ignore = "Set MELLOW_LADYBIRD_BROWSER to the built helper"]
fn a_real_loopback_page_reaches_the_host() -> Result<()> {
    let helper = PathBuf::from(std::env::var("MELLOW_LADYBIRD_BROWSER")?);
    let site = serve(
        "<!doctype html><title>Mellow fixture</title><style>*{margin:0}body{background:#20594b;height:200vh}input{width:180px;height:60px}footer{position:absolute;top:100vh;background:#035bcc;width:100%;height:100vh}</style><input oninput='document.title=this.value'><footer></footer>",
    )?;
    let url = site.url.clone();
    let size = Size::new(640, 480);
    let mut host = browse_ladybird(&helper, &url, size)?;
    ensure!(!host.can_request_capture() && !host.can_inspect() && !host.uses_saved_site_data());
    let top = [0x4b, 0x59, 0x20, 0xff];
    let below = [0xcc, 0x5b, 0x03, 0xff];
    let other = [0x27, 0x5c, 0x6f, 0xff];
    observe(&*host, size, Some(&url), Some("Mellow fixture"), Some(top))?;
    host.web(WebAction::Focus(true));
    host.send(Input::Motion(60., 28.));
    for down in [true, false] {
        host.web(WebAction::Click {
            button: Button::Left,
            down,
            modifiers: 0,
            count: 1,
        });
    }
    for down in [true, false] {
        host.web(WebAction::Key {
            code: 84,
            down,
            modifiers: 0,
            text: if down { "t".into() } else { String::new() },
        });
    }
    host.web(WebAction::Text("ext".into()));
    observe(&*host, size, None, Some("text"), None)?;
    host.send(Input::Motion(320., 220.));
    host.send(Input::Scroll(0., 500.));
    observe(&*host, size, None, None, Some(below))?;
    let size = Size::new(704, 420).scaled(1.25);
    host.send(Input::Resize(size));
    observe(&*host, size, None, None, Some(below))?;
    let second = format!("{url}other");
    host.web(WebAction::Load(second.clone()));
    observe(&*host, size, Some(&second), Some("Other"), Some(other))?;
    host.web(WebAction::Back);
    observe(&*host, size, Some(&url), None, None)?;
    host.web(WebAction::Forward);
    observe(&*host, size, Some(&second), Some("Other"), Some(other))?;
    drop(host);
    Ok(())
}

fn observe(
    host: &dyn Host,
    size: Size,
    address: Option<&str>,
    title: Option<&str>,
    pixel: Option<[u8; 4]>,
) -> Result<()> {
    let end = Instant::now() + Duration::from_secs(50);
    let mut location = address.is_none();
    let mut named = title.is_none();
    let mut painted = pixel.is_none();
    while !(location && named && painted) {
        ensure!(host.error().is_none(), "{:?}", host.error());
        ensure!(
            Instant::now() < end,
            "expected {address:?} {title:?} {pixel:?}, saw address {location}, title {named}, pixels {painted}"
        );
        for event in host.events() {
            match event {
                WebEvent::Address { url, share, .. } => {
                    ensure!(share);
                    location |= Some(url.as_str()) == address;
                }
                WebEvent::Title { title: found, .. } => named |= Some(found.as_str()) == title,
                WebEvent::Failure { .. } | WebEvent::Refused => {
                    anyhow::bail!("unexpected event {event:?}")
                }
                _ => (),
            }
        }
        if let Some(frame) = host.take_frame()
            && let Some(expected) = pixel
            && size.accepts(frame.size)
        {
            let middle = ((frame.size.height() / 2 * frame.size.width() + frame.size.width() / 2)
                * 4) as usize;
            painted |= frame.pixels[middle..].starts_with(&expected);
        }
        thread::sleep(Duration::from_millis(10));
    }
    Ok(())
}

const LINK: &str = "<!doctype html><title>Ready</title><style>*{margin:0}\
    a{display:block;height:200px}</style><a href='/other' target='_blank'>Open</a>";
const FIELD: &str = "<!doctype html><title>Ready</title><style>*{margin:0}</style>\
    <textarea style='width:400px;height:200px' \
    oninput='document.title=this.value.split(\"\\n\").join(\"|\")'></textarea>";

struct Site {
    url: String,
    release: std::sync::mpsc::Sender<()>,
    _active: std::sync::Arc<()>,
}

fn serve(home: &'static str) -> Result<Site> {
    support::seed();
    let server = TcpListener::bind("127.0.0.1:0")?;
    let url = format!("http://{}/", server.local_addr()?);
    server.set_nonblocking(true)?;
    let (release, recv) = std::sync::mpsc::channel();
    let resume = std::sync::Arc::new(std::sync::Mutex::new(recv));
    let active = std::sync::Arc::new(());
    let owner = std::sync::Arc::downgrade(&active);
    thread::spawn(move || {
        while owner.strong_count() > 0 {
            let mut stream = match server.accept() {
                Ok((s, _)) => s,
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(5));
                    continue;
                }
                Err(_) => break,
            };
            let resume = resume.clone();
            thread::spawn(move || {
                let _ = stream.set_nonblocking(false);
                let _ = stream.set_read_timeout(Some(Duration::from_secs(8)));
                let mut lines = BufReader::new(&stream).lines();
                let Some(Ok(request)) = lines.next() else {
                    return;
                };
                while lines.next().is_some_and(|l| l.is_ok_and(|l| !l.is_empty())) {}
                let body = if request.starts_with("GET /slow ") {
                    // Only a live page helper can release this response.
                    if resume
                        .lock()
                        .unwrap()
                        .recv_timeout(Duration::from_secs(10))
                        .is_err()
                    {
                        return;
                    }
                    "<!doctype html><title>Slow</title>"
                } else if request.starts_with("POST /result ") {
                    "<!doctype html><title>Posted</title>"
                } else if request.starts_with("GET /other ") {
                    "<!doctype html><title>Other</title><body style='background:#6f5c27'>"
                } else {
                    home
                };
                let _ = write!(
                    stream,
                    "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\n\
                     Connection: close\r\n\r\n{body}",
                    body.len()
                );
            });
        }
    });
    Ok(Site {
        url,
        release,
        _active: active,
    })
}

fn open(url: &str) -> Result<Box<dyn Host>> {
    support::seed();
    let helper = PathBuf::from(std::env::var("MELLOW_LADYBIRD_BROWSER")?);
    let host = browse_ladybird(&helper, url, Size::new(640, 480))?;
    until(&*host, |e| titled(e, "Ready"))?;
    Ok(host)
}

fn titled(event: &WebEvent, expected: &str) -> bool {
    matches!(event, WebEvent::Title { title, .. } if title == expected)
}

/// Fails when the helper exits or refuses an action.
fn until(host: &dyn Host, mut found: impl FnMut(&WebEvent) -> bool) -> Result<()> {
    let end = Instant::now() + Duration::from_secs(50);
    loop {
        ensure!(host.error().is_none(), "{:?}", host.error());
        ensure!(Instant::now() < end, "timed out");
        for event in host.events() {
            if found(&event) {
                return Ok(());
            }
            ensure!(!matches!(event, WebEvent::Refused), "refused");
        }
        thread::sleep(Duration::from_millis(10));
    }
}

fn click(host: &mut dyn Host) {
    host.web(WebAction::Focus(true));
    host.send(Input::Motion(60., 60.));
    for down in [true, false] {
        host.web(WebAction::Click {
            button: Button::Left,
            down,
            modifiers: 0,
            count: 1,
        });
    }
}

#[test]
#[ignore = "Set MELLOW_LADYBIRD_BROWSER to the built helper"]
fn a_new_window_link_never_stops_the_engine() -> Result<()> {
    let site = serve(LINK)?;
    let url = &site.url;
    let mut host = open(url)?;
    click(&mut *host);
    until(&*host, |event| matches!(event, WebEvent::Refused))?;
    host.web(WebAction::Load(format!("{url}other")));
    until(&*host, |e| titled(e, "Other"))
}

#[test]
#[ignore = "Set MELLOW_LADYBIRD_BROWSER to the built helper"]
fn script_prompts_cannot_leave_an_invisible_modal_over_a_page() -> Result<()> {
    let site = serve(
        r#"<!doctype html><title>Ready</title>
        <button style="width:300px;height:200px" onclick="ask()">Ask</button>
        <script>
        function ask(){
            if (confirm('Question') || prompt('Enter text', 'initial') !== null) {
                document.title = 'Accepted';
                return;
            }
            alert('Message');
            document.title = 'Dismissed';
        }
        </script>"#,
    )?;
    let mut host = open(&site.url)?;
    check_dismissal(&mut *host)?;
    host.web(WebAction::Load(format!("{}other", site.url)));
    until(&*host, |event| titled(event, "Other"))
}

fn check_dismissal(host: &mut dyn Host) -> Result<()> {
    click(host);
    let end = Instant::now() + Duration::from_secs(8);
    let mut refused = false;
    let mut dismissed = false;
    while !(dismissed && refused) {
        ensure!(host.error().is_none(), "{:?}", host.error());
        ensure!(
            Instant::now() < end,
            "dialog refused={refused}, dismissed={dismissed}"
        );
        for event in host.events() {
            assert!(!titled(&event, "Accepted"));
            refused |= matches!(event, WebEvent::Refused);
            dismissed |= titled(&event, "Dismissed");
        }
        thread::sleep(Duration::from_millis(10));
    }
    Ok(())
}

#[test]
#[ignore = "Set MELLOW_LADYBIRD_BROWSER to the built helper"]
fn a_delayed_prompt_affects_only_its_own_tab() -> Result<()> {
    let site = serve(
        r#"<!doctype html><title>Ready</title>
        <button style="width:300px;height:200px"
          onclick="document.title='Clicked';setTimeout(() => document.title = confirm('Question') ? 'Accepted' : 'Dismissed', 300)">
          Ask
        </button>"#,
    )?;
    let mut profile = SiteData::default();
    let mut first = tab(&mut profile, &site.url, "Ready")?;
    let second = tab(&mut profile, &format!("{}other", site.url), "Other")?;
    check_dismissal(&mut *first)?;
    // The sibling still accepts navigation, with no refusal of its own.
    second.web(WebAction::Load(site.url.clone()));
    until(&*second, |e| titled(e, "Ready"))
}

#[test]
#[ignore = "Set MELLOW_LADYBIRD_BROWSER to the built helper"]
fn a_slow_server_never_stops_the_engine() -> Result<()> {
    let site = serve(LINK)?;
    let url = &site.url;
    let host = open(url)?;
    host.web(WebAction::Load(format!("{url}slow")));
    let pulse = std::num::NonZeroU32::MIN;
    host.pulse(pulse, false);
    until(&*host, |e| matches!(e, WebEvent::Pulse(id) if *id == pulse))?;
    site.release.send(())?;
    until(&*host, |e| titled(e, "Slow"))
}

#[test]
#[ignore = "Set MELLOW_LADYBIRD_BROWSER to the built helper"]
fn typed_text_marks_the_page_as_edited() -> Result<()> {
    let site = serve(FIELD)?;
    let mut host = open(&site.url)?;
    click(&mut *host);
    host.web(WebAction::Text("draft".into()));
    until(&*host, |e| matches!(e, WebEvent::Edited))
}

#[test]
#[ignore = "Set MELLOW_LADYBIRD_BROWSER to the built helper"]
fn paste_more_than_one_line() -> Result<()> {
    let site = serve(FIELD)?;
    let mut host = open(&site.url)?;
    click(&mut *host);
    host.web(WebAction::Paste("one\r\ntwo".into()));
    until(&*host, |e| titled(e, "one|two"))
}

#[test]
#[ignore = "Set MELLOW_LADYBIRD_BROWSER to the built helper"]
fn form_results_stay_local_while_the_next_get_can_sync() -> Result<()> {
    let site = serve(
        "<!doctype html><title>Ready</title><form method=post action=/result>\
         <button style='width:200px;height:120px'>Post</button></form>",
    )?;
    let mut host = open(&site.url)?;
    click(&mut *host);
    let mut result = None;
    until(&*host, |event| {
        if let WebEvent::Address { share, url, .. } = event
            && url.ends_with("/result")
        {
            result = Some(*share);
        }
        titled(event, "Posted")
    })?;
    assert_eq!(result, Some(false));
    host.web(WebAction::Load(format!("{}other", site.url)));
    until(
        &*host,
        |event| matches!(event, WebEvent::Address { share: true, url, .. } if url.ends_with("/other")),
    )
}

#[tokio::test]
#[ignore = "Set MELLOW_LADYBIRD_BROWSER to the built helper"]
async fn redirected_post_stays_private_through_reload_and_history() -> Result<()> {
    use mellow_probe::{FormResult, Probe};

    let site = Probe::start().await?;
    let (id, mut published) = site.form_page();
    let helper = PathBuf::from(std::env::var("MELLOW_LADYBIRD_BROWSER")?);
    let host = browse_ladybird(&helper, &published, Size::new(640, 480))?;
    let mut revision = None;
    let mut step = FormResult::Loading;
    let end = Instant::now() + Duration::from_secs(50);
    loop {
        ensure!(host.error().is_none(), "{:?}", host.error());
        ensure!(Instant::now() < end, "timed out at {step:?}");
        for event in host.events() {
            if let WebEvent::Address { url, share, .. } = event {
                if share && published != url {
                    revision = Some(mellow_model::Id::new_v4());
                    published.clone_from(&url);
                }
                step = site.sample_form(id, &url, share, &published, revision);
                assert!(
                    !matches!(step, FormResult::Invalid | FormResult::SharedResult),
                    "{step:?}"
                );
            }
        }
        if step == FormResult::Passed {
            return Ok(());
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

const STORAGE: &str = r#"<!doctype html><meta charset="utf-8"><script>
if (location.pathname == '/save') {
    localStorage.setItem('test-login', 'yes');
    document.cookie = 'login=yes; Path=/; Max-Age=3600';
    document.cookie = 'temp=yes; Path=/';
    sessionStorage.setItem('tab', 'yes');
}
document.title = 'state-' + [
    localStorage.getItem('test-login') === 'yes', document.cookie.includes('login=yes'),
    document.cookie.includes('temp=yes'), sessionStorage.getItem('tab') === 'yes'
].map(Number).join('');
</script>"#;

fn tab(data: &mut SiteData, url: &str, expected: &str) -> Result<Box<dyn Host>> {
    let helper = PathBuf::from(std::env::var("MELLOW_LADYBIRD_BROWSER")?);
    let host = data.ladybird(helper, url.to_owned(), Size::new(480, 320))?;
    ensure!(!host.can_request_capture() && !host.can_inspect());
    until(&*host, |event| {
        if let WebEvent::Title { title, .. } = event
            && title.starts_with("state-")
        {
            assert_eq!(title, expected);
        }
        titled(event, expected)
    })?;
    Ok(host)
}

#[test]
#[ignore = "Set MELLOW_LADYBIRD_BROWSER to the built helper"]
fn link_hover_context_and_new_tab_follow_the_pointer() -> Result<()> {
    let site = serve(
        r#"<!doctype html><title>state-ready</title><style>*{margin:0}
        a{display:block;height:140px}</style>
        <a href="/other" target="_blank">Open</a><a href="/next">Next</a>"#,
    )?;
    let mut profile = SiteData::default();
    let mut host = tab(&mut profile, &site.url, "state-ready")?;
    let other = format!("{}other", site.url);
    host.web(WebAction::Focus(true));
    host.send(Input::Motion(30., 50.));
    until(
        &*host,
        |event| matches!(event, WebEvent::Hover(url) if url == &other),
    )?;
    let press = |button, down| WebAction::Click {
        button,
        down,
        count: 1,
        modifiers: 0,
    };
    for down in [true, false] {
        host.web(press(Button::Right, down));
    }
    until(&*host, |event| {
        matches!(event,
            WebEvent::Context {link,x:30, y:50, editable:false, ..} if link == &other
        )
    })?;
    for down in [true, false] {
        host.web(press(Button::Left, down));
    }
    until(&*host, |event| {
        matches!(event,
            WebEvent::Open {url, background:false} if url == &other
        )
    })?;
    host.web(press(Button::Middle, true));
    host.send(Input::Motion(40., 180.));
    host.web(press(Button::Middle, false));
    let pulse = std::num::NonZeroU32::MIN;
    host.pulse(pulse, true);
    until(&*host, |e| {
        assert!(!matches!(e, WebEvent::Open { .. }));
        matches!(e, WebEvent::Pulse(id) if *id == pulse)
    })?;
    for down in [true, false] {
        host.web(press(Button::Middle, down));
    }
    until(&*host, |event| {
        matches!(event,
            WebEvent::Open {url, background:true} if url == &format!("{}next", site.url)
        )
    })
}

#[test]
#[ignore = "Set MELLOW_LADYBIRD_BROWSER to the built helper"]
fn find_counts_visible_matches_and_wraps_in_both_directions() -> Result<()> {
    let site = serve(
        r#"<!doctype html><title>state-ready</title><p>Blue sky <em>trees</em> and BLUE water</p>
        <p hidden>Blue hidden</p><div style="margin-top:110vh">blue orange</div>
        <script>
        window.find = () => document.title = 'query in page';
        const long = document.createElement('p');
        long.textContent = 'a '.repeat(23940) + 'x'.repeat(500);
        document.body.append(long);
        </script>"#,
    )?;
    let mut profile = SiteData::default();
    let host = tab(&mut profile, &site.url, "state-ready")?;
    for (text, forward, next, expected) in [
        ("bLuE", true, false, (1, 3)),
        ("bLuE", true, true, (2, 3)),
        ("bLuE", true, true, (3, 3)),
        ("bLuE", true, true, (1, 3)),
        ("bLuE", false, true, (3, 3)),
        (&"x".repeat(500), true, false, (1, 1)),
        ("never here", false, false, (0, 0)),
        ("", true, false, (0, 0)),
    ] {
        host.web(WebAction::Find {
            text: text.into(),
            forward,
            next,
        });
        until(&*host, |event| {
            assert!(!titled(event, "query in page"));
            if let WebEvent::Matches { index, total } = event {
                assert_eq!((*index, *total), expected);
                return true;
            }
            false
        })?;
    }
    Ok(())
}

#[test]
#[ignore = "Set MELLOW_LADYBIRD_BROWSER to the built helper"]
fn cut_only_a_visible_selection_and_never_report_a_password() -> Result<()> {
    let site = serve(
        r#"<!doctype html><title>state-ready</title><style>*{margin:0}
        input{display:block;width:300px;height:90px}</style>
        <input value="Sample words" oninput="document.title='state-text-'+this.value">
        <input type="password" value="hidden-sample" onfocus="document.title='state-password'">
        <script>document.addEventListener('keydown', e => {
          if (e.key === 'm') document.title = 'state-command';
        })</script>"#,
    )?;
    let mut profile = SiteData::default();
    let mut host = tab(&mut profile, &site.url, "state-ready")?;
    host.web(WebAction::Text("m".into()));
    until(&*host, |event| {
        assert_ne!(event, &WebEvent::Edited);
        titled(event, "state-command")
    })?;
    click(&mut *host);
    host.web(WebAction::Edit(Edit::SelectAll));
    until(
        &*host,
        |event| matches!(event, WebEvent::Selection(s) if s == "Sample words"),
    )?;
    host.web(WebAction::Edit(Edit::Copy));
    host.web(WebAction::Edit(Edit::Cut));
    until(&*host, |e| titled(e, "state-text-"))?;
    host.web(WebAction::Key {
        code: 9,
        down: true,
        modifiers: 0,
        text: String::new(),
    });
    host.web(WebAction::Key {
        code: 9,
        down: false,
        modifiers: 0,
        text: String::new(),
    });
    until(&*host, |event| {
        assert!(!matches!(event, WebEvent::Selection(s) if !s.is_empty()));
        titled(event, "state-password")
    })?;
    host.web(WebAction::Edit(Edit::SelectAll));
    host.web(WebAction::Edit(Edit::Copy));
    let pulse = std::num::NonZeroU32::MIN;
    host.pulse(pulse, true);
    until(&*host, |e| {
        assert!(!matches!(e, WebEvent::Selection(s) if !s.is_empty()));
        matches!(e, WebEvent::Pulse(id) if *id == pulse)
    })
}

#[test]
#[ignore = "Set MELLOW_LADYBIRD_BROWSER to the built helper"]
fn opening_a_tab_does_not_grant_popup_permission_to_the_site() -> Result<()> {
    let site = serve(
        r#"<!doctype html><title>Loading</title><script>
        document.title = window.open("about:blank") ? "state-popup" : "state-blocked";
        </script>"#,
    )?;
    let mut profile = SiteData::default();
    let _first = tab(&mut profile, &site.url, "state-blocked")?;
    let _second = tab(&mut profile, &site.url, "state-blocked")?;
    Ok(())
}

#[test]
#[ignore = "Set MELLOW_LADYBIRD_BROWSER to the built helper"]
fn two_tabs_in_one_space_can_paint_at_the_same_time() -> Result<()> {
    let site = serve("<!doctype html><title>First</title><body style='background:#20594b'>")?;
    let binary = PathBuf::from(std::env::var("MELLOW_LADYBIRD_BROWSER")?);
    let mut profile = SiteData::default();
    let size = Size::new(701, 746);
    let mut first = profile.ladybird(binary.clone(), site.url.clone(), size)?;
    let other = format!("{}other", site.url);
    let second = profile.ladybird(binary, other.clone(), size)?;
    let green = Some([0x4b, 0x59, 0x20, 0xff]);
    observe(
        &*second,
        size,
        Some(&other),
        Some("Other"),
        Some([0x27, 0x5c, 0x6f, 0xff]),
    )?;
    observe(&*first, size, Some(&site.url), Some("First"), green)?;
    // Shrink the viewport while a screenshot can still be in flight.
    // On Windows a single frame at these sizes needs several strips.
    for step in 0..12 {
        first.send(Input::Resize(Size::new(900 - 16 * step, 840 - 8 * step)));
        thread::sleep(Duration::from_millis(12));
    }
    let new_size = Size::new(590, 695);
    first.send(Input::Resize(new_size));
    observe(&*first, new_size, None, None, green)
}

#[test]
#[ignore = "Set MELLOW_LADYBIRD_BROWSER to the built helper"]
fn comparison_can_prove_a_consent_button_in_a_shadow_root_after_zoom() -> Result<()> {
    use mellow_host::compare::{Point, Probe, Purpose, Replay, Reply, Target};
    let site = serve(
        r#"<!doctype html><title>Ready</title><div></div><script>
        const root = document.querySelector('div').attachShadow({mode:'open'});
        const dialog = document.createElement('section');
        dialog.setAttribute('role','dialog');
        dialog.setAttribute('aria-modal','true');
        dialog.setAttribute('aria-label','Cookie preferences');
        root.append(dialog);
        const button = document.createElement('button');
        button.id = 'decline';
        button.textContent = 'Decline';
        button.style = 'position:fixed;inset:10px auto auto 10px;width:180px;height:120px';
        button.onclick = () => { button.removeAttribute('id'); document.title = 'Declined'; };
        dialog.append(button);
        </script>"#,
    )?;
    let mut host = open(&site.url)?;
    host.web(WebAction::Zoom(125));
    let viewport = Replay::new(2, 0).unwrap().viewport().unwrap();
    host.web(WebAction::Compare(viewport.clone()));
    until(&*host, |event| {
        matches!(event,
            WebEvent::Compared(Reply::Viewport { id, viewport: size }) if *id == viewport.id
            && (size.width.get(), size.height.get()) == (512,384)
        )
    })?;
    let mut question = Probe {
        id: std::num::NonZeroU32::MAX,
        at: Point::from_ratio(60. / 640., 60. / 480.).unwrap(),
        purpose: Purpose::Press,
        frame: vec![],
        reveal: false,
        expected: None,
    };
    for _ in 0..2 {
        host.web(WebAction::Compare(question.clone()));
        until(&*host, |event| {
            if let WebEvent::Compared(reply) = event
                && reply.id() == question.id
            {
                let hit = reply.clone().hit().expect("a consent button");
                assert!(hit.target.is(Target::CONSENT));
                question.expected = Some(hit.target);
                return true;
            }
            false
        })?;
    }
    click(&mut *host);
    until(&*host, |event| titled(event, "Declined"))
}

#[test]
#[ignore = "Set MELLOW_LADYBIRD_BROWSER to the built helper"]
fn returning_to_start_keeps_only_the_open_comparisons_login() -> Result<()> {
    let site = serve(STORAGE)?;
    let helper = PathBuf::from(std::env::var("MELLOW_LADYBIRD_BROWSER")?);
    let start = || browse_ladybird(&helper, &site.url, Size::new(480, 320));
    let first = start()?;
    until(&*first, |e| titled(e, "state-0000"))?;
    first.web(WebAction::Load(format!("{}save", site.url)));
    until(&*first, |e| titled(e, "state-1111"))?;
    first.web(WebAction::Load(format!("{}other", site.url)));
    until(&*first, |e| titled(e, "Other"))?;
    first.web(WebAction::Load(site.url.clone()));
    until(&*first, |e| titled(e, "state-1111"))?;
    let second = start()?;
    until(&*second, |e| titled(e, "state-0000"))?;
    drop((first, second));
    until(&*start()?, |e| titled(e, "state-0000"))
}

#[test]
#[ignore = "Set MELLOW_LADYBIRD_BROWSER to the built helper"]
fn tabs_share_a_login_only_inside_their_own_space() -> Result<()> {
    let site = serve(STORAGE)?;
    let mut profile = SiteData::default();
    let first = tab(&mut profile, &format!("{}save", site.url), "state-1111")?;
    ensure!(!first.uses_saved_site_data());
    let second = tab(&mut profile, &site.url, "state-1110")?;
    let mut separate = SiteData::default();
    let other = tab(&mut separate, &site.url, "state-0000")?;
    let binary = PathBuf::from(std::env::var("MELLOW_LADYBIRD_BROWSER")?);
    let comparison = browse_ladybird(&binary, &site.url, Size::new(480, 320))?;
    until(&*comparison, |event| titled(event, "state-0000"))?;
    drop((comparison, other, separate, first));
    second.web(WebAction::Reload { fresh: false });
    until(&*second, |e| {
        matches!(e, WebEvent::Loading { running: false, .. })
    })?;
    drop((second, profile));
    drop(tab(&mut SiteData::default(), &site.url, "state-0000")?);
    Ok(())
}

#[test]
#[ignore = "Set MELLOW_LADYBIRD_BROWSER to the built helper"]
fn saved_site_data_survives_a_restart_until_erased() -> Result<()> {
    let site = serve(STORAGE)?;
    let dir = tempfile::tempdir()?;
    let owner = mellow_model::Id::new_v4();
    let store = mellow_sites::Store::reserve(dir.path(), owner)?;
    let mut first = SiteData::saved(store.clone());
    let tab1 = tab(&mut first, &format!("{}save", site.url), "state-1111")?;
    ensure!(tab1.uses_saved_site_data());
    drop((tab1, first));
    let mut second = SiteData::saved(store.clone());
    let tab2 = tab(&mut second, &site.url, "state-1100")?;
    drop((tab2, second));
    store.erase()?;
    let mut clean = SiteData::saved(mellow_sites::Store::reserve(dir.path(), owner)?);
    drop(tab(&mut clean, &site.url, "state-0000")?);
    Ok(())
}

#[test]
#[ignore = "Set MELLOW_LADYBIRD_BROWSER to the built helper"]
fn clearing_one_saved_space_keeps_the_other_signed_in() -> Result<()> {
    let site = serve(STORAGE)?;
    let dir = tempfile::tempdir()?;
    // Both stores are below a real user-style path. A fallback to a
    // global profile would either share a login or lose it on restart.
    let root = dir.path().join("Zoë García").join("Mellow Next");
    std::fs::create_dir_all(&root)?;
    let owner = mellow_model::Id::new_v4();
    let first = mellow_sites::Store::reserve(&root, owner)?;
    let second = mellow_sites::Store::reserve(&root, mellow_model::Id::new_v4())?;
    let mut a = SiteData::saved(first.clone());
    let mut b = SiteData::saved(second.clone());
    let save = format!("{}save", site.url);
    let signed_in = tab(&mut a, &save, "state-1111")?;
    let other = tab(&mut b, &site.url, "state-0000")?;
    let also_signed_in = tab(&mut b, &save, "state-1111")?;
    drop((signed_in, a));
    first.erase()?;
    let mut replacement = SiteData::saved(mellow_sites::Store::reserve(&root, owner)?);
    drop(tab(&mut replacement, &site.url, "state-0000")?);
    drop(tab(&mut b, &site.url, "state-1110")?);
    drop((other, also_signed_in, b));
    drop(tab(&mut SiteData::saved(second), &site.url, "state-1100")?);
    Ok(())
}

#[test]
fn protected_spaces_refuse_ladybird() -> Result<()> {
    let binary = std::env::current_exe()?;
    let mut profile = SiteData::restricted(None);
    ensure!(
        profile
            .ladybird(binary, "https://example.test/".into(), Size::new(320, 240))
            .is_err()
    );
    ensure!(!profile.in_use());
    Ok(())
}

#[tokio::test]
#[ignore = "Set MELLOW_LADYBIRD_BROWSER to the built helper"]
async fn indexed_db_is_shared_within_one_session_only() -> Result<()> {
    let site = mellow_probe::Probe::start().await?;
    let helper = PathBuf::from(std::env::var("MELLOW_LADYBIRD_BROWSER")?);
    let dir = tempfile::tempdir()?;
    let store = mellow_sites::Store::reserve(dir.path(), mellow_model::Id::new_v4())?;
    let mut profile = SiteData::saved(store.clone());
    for (index, expected) in [(1, (1, 0, 0, 0)), (2, (0, 1, 1, 0)), (3, (0, 0, 0, 1))] {
        if index == 3 {
            drop(profile.retire());
            profile = SiteData::saved(store.clone());
        }
        let (id, url) = site.saved_storage(0);
        let host = profile.ladybird(helper.clone(), url, Size::new(480, 320))?;
        let end = Instant::now() + Duration::from_secs(50);
        loop {
            ensure!(host.error().is_none(), "{:?}", host.error());
            ensure!(Instant::now() < end, "timed out at visit {index}");
            let c = site.counters(id).unwrap();
            if c.ready > 0 {
                assert_eq!((c.ready, c.stored, c.leaks, c.reused_tab), (1, 1, 0, 0));
                assert_eq!(
                    (
                        c.fresh,
                        c.restored,
                        c.reused_session,
                        c.local_and_cookie_only
                    ),
                    expected,
                    "visit {index}: {}",
                    c.storage_details()
                );
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }
    drop(profile);
    store.erase()?;
    Ok(())
}
