//! Both tests stop an extension process while a second tab is loading.
//! Already sent requests cannot be recalled. No script discovered by
//! parsing the held response may reach this origin.
use super::*;
use std::io::Read;

pub(crate) enum Response {
    Serve(&'static str, &'static str),
    Hold(&'static str),
}

pub(crate) fn interrupt(
    mut first: Tab,
    open: impl FnOnce(u16) -> Result<Tab>,
    mut respond: impl FnMut(&str) -> Result<Response>,
    mut stop: impl FnMut(&mut Tab) -> Result<()>,
) -> Result<()> {
    let server = TcpListener::bind("127.0.0.1:0")?;
    server.set_nonblocking(true)?;
    let loading = open(server.local_addr()?.port())?;
    let start = Instant::now();
    let mut connections = Vec::new();
    let mut stopped = None;
    loop {
        while let Ok((stream, _)) = server.accept() {
            stream.set_nonblocking(true)?;
            connections.push(stream);
        }
        let mut i = 0;
        while i < connections.len() {
            let mut buf = [0; 8192];
            match connections[i].peek(&mut buf) {
                Ok(0) => {}
                Ok(n) if buf[..n].ends_with(b"\r\n\r\n") => {
                    let stream = &mut connections[i];
                    stream.read_exact(&mut buf[..n])?;
                    let path = std::str::from_utf8(&buf[..n])?
                        .split_whitespace()
                        .nth(1)
                        .ok_or_else(|| anyhow::anyhow!("Missing path"))?;
                    ensure!(
                        stopped.is_none(),
                        "Follow-up request reached the server after uBO stopped: {path}"
                    );
                    let (mime, body) = match respond(path)? {
                        Response::Serve(mime, body) => (mime, body),
                        Response::Hold(html) => {
                            stop(&mut first)?;
                            stopped = Some(Instant::now());
                            thread::sleep(Duration::from_millis(15));
                            ("text/html", html)
                        }
                    };
                    let result = write!(
                        stream,
                        "HTTP/1.1 200 OK\r\nConnection: close\r\nCache-Control: no-store\r\nContent-Type: {mime}\r\nContent-Length: {}\r\n\r\n{body}",
                        body.len()
                    );
                    if stopped.is_none() {
                        result?;
                    }
                }
                Err(e) if e.kind() != std::io::ErrorKind::WouldBlock => {}
                _ => {
                    i += 1;
                    continue;
                }
            }
            connections.swap_remove(i);
        }
        if first.host.error().is_some()
            && loading.host.error().is_some()
            && stopped.is_some_and(|t| t.elapsed() > Duration::from_millis(300))
        {
            break;
        }
        ensure!(
            start.elapsed() < Duration::from_secs(8),
            "Expected both views to stop"
        );
        thread::sleep(Duration::from_millis(3));
    }
    Ok(())
}
