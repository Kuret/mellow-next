//! The disposable Ladybird view. The real helper check is opt-in.
#![cfg(all(feature = "windows-ladybird", any(windows, target_os = "linux")))]

use anyhow::{Result, ensure};
use mellow_host::{Size, WebEvent, browse_ladybird};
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
            while lines.next().is_some_and(|l| l.is_ok_and(|l| !l.is_empty())) {}
            let body = "<title>Mellow fixture</title><body style='background:#20594b'>";
            let _ = write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\n\
                 Connection: close\r\n\r\n{body}",
                body.len()
            );
        }
    });
    let size = Size::new(640, 480);
    let host = browse_ladybird(&helper, &url, size)?;
    let (mut titled, mut painted) = (false, false);
    let end = Instant::now() + Duration::from_secs(30);
    while !(titled && painted) {
        ensure!(host.error().is_none(), "{:?}", host.error());
        ensure!(Instant::now() < end, "title {titled}, pixels {painted}");
        titled |= host
            .events()
            .iter()
            .any(|e| matches!(e, WebEvent::Title { title, .. } if title == "Mellow fixture"));
        painted |= host.take_frame().is_some_and(|f| {
            // The middle of the page, in BGRA order.
            f.pixels[f.pixels.len() / 2..].starts_with(&[0x4b, 0x59, 0x20, 0xff])
        });
        thread::sleep(Duration::from_millis(10));
    }
    Ok(())
}
