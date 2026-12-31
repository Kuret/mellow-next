//! The disposable Ladybird view. The real helper check is opt-in.
#![cfg(all(feature = "windows-ladybird", any(windows, target_os = "linux")))]

use anyhow::{Result, ensure};
use mellow_host::{Button, Host, Input, Size, WebAction, WebEvent, browse_ladybird};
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
fn the_helper_gets_a_disposable_home_then_resize_and_load() -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir()?;
    let helper = dir.path().join("helper");
    let log = dir.path().join("log");
    std::fs::write(
        &helper,
        format!(
            "#!/bin/sh\nread -r size\nread -r load\n\
             printf '%s\\n' \"$MELLOW_MODE\" \"$HOME\" \"$size\" \"$load\" > '{0}.part'\n\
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
    ensure!(lines[0] == "ladybird-browser-1");
    ensure!(lines[2].contains("Resize"), "{text}");
    ensure!(
        lines[3] == r#"{"Web":{"Load":"https://example.test/"}}"#,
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
    let server = TcpListener::bind("127.0.0.1:0")?;
    let url = format!("http://{}/", server.local_addr()?);
    thread::spawn(move || {
        for mut stream in server.incoming().flatten() {
            let mut lines = BufReader::new(&stream).lines();
            let Some(Ok(request)) = lines.next() else {
                continue;
            };
            while lines.next().is_some_and(|l| l.is_ok_and(|l| !l.is_empty())) {}
            let body = if request.starts_with("GET /other ") {
                "<!doctype html><title>Other</title><body style='background:#6f5c27'>"
            } else {
                "<!doctype html><title>Mellow fixture</title><style>*{margin:0}body{background:#20594b;height:200vh}input{width:180px;height:60px}footer{position:absolute;top:100vh;background:#035bcc;width:100%;height:100vh}</style><input oninput='document.title=this.value'><footer></footer>"
            };
            let _ = write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\n\
                 Connection: close\r\n\r\n{body}",
                body.len()
            );
        }
    });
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
    let end = Instant::now() + Duration::from_secs(30);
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
                    ensure!(!share);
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
