//! Pause at an exact request while real browser processes run independently.
//! A browser can open a speculative socket and send nothing on it. Wait for
//! an actual GET on any connection before advancing the test.
use super::*;
use std::io::{ErrorKind, Read};
use std::net::TcpStream;

pub(super) struct Origin {
    listener: TcpListener,
    active: Vec<TcpStream>,
}

pub(super) struct Request {
    pub path: String,
    stream: TcpStream,
}

impl Origin {
    pub fn new() -> Result<Self> {
        let listener = TcpListener::bind("127.0.0.1:0")?;
        listener.set_nonblocking(true)?;
        Ok(Self {
            listener,
            active: Vec::new(),
        })
    }

    pub fn port(&self) -> Result<u16> {
        Ok(self.listener.local_addr()?.port())
    }

    pub fn poll(&mut self) -> Result<Option<Request>> {
        while let Ok((stream, _)) = self.listener.accept() {
            stream.set_nonblocking(true)?;
            self.active.push(stream);
        }
        let mut buf = [0; 8192];
        for i in (0..self.active.len()).rev() {
            let stream = &mut self.active[i];
            match stream.peek(&mut buf) {
                Ok(0) => {}
                Ok(n) if buf[..n].ends_with(b"\r\n\r\n") => {
                    stream.read_exact(&mut buf[..n])?;
                    let mut line = std::str::from_utf8(&buf[..n])?.split_whitespace();
                    ensure!(line.next() == Some("GET"));
                    let path = line.next().ok_or_else(|| anyhow::anyhow!("Missing path"))?;
                    return Ok(Some(Request {
                        path: path.into(),
                        stream: self.active.swap_remove(i),
                    }));
                }
                Ok(n) => {
                    ensure!(n < buf.len(), "Oversized test request");
                    continue;
                }
                Err(e) if e.kind() == ErrorKind::WouldBlock => continue,
                Err(_) => {}
            }
            self.active.swap_remove(i);
        }
        Ok(None)
    }
}

impl Request {
    pub fn redirect(mut self, port: u16) -> std::io::Result<()> {
        write!(
            self.stream,
            "HTTP/1.1 302 Found\r\nLocation: http://127.0.0.1:{port}/rules.txt\r\nConnection: close\r\nContent-Length: 0\r\n\r\n"
        )
    }

    pub fn serve(mut self, mime: &str, body: &str) -> std::io::Result<()> {
        write!(
            self.stream,
            "HTTP/1.1 200 OK\r\nConnection: close\r\nCache-Control: no-store\r\nContent-Type: {mime}\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        )
    }
}
