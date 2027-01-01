use anyhow::{Result, ensure};
use std::{
    io::{BufRead, BufReader, Write},
    net::{SocketAddr, TcpListener, TcpStream},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

/// A page that no helper may ask for before it is ready.
///
/// Give [`Gate::url`] to the helper, call [`Gate::ready`] when the helper says
/// its rules are in use, and use [`Gate::opened`] or [`Gate::stays_closed`].
pub struct Gate {
    address: SocketAddr,
    state: Arc<State>,
}

#[derive(Default)]
struct State {
    ready: Mutex<Option<Instant>>,
    /// Engines may open a connection and send nothing. That counts too.
    connections: Mutex<Vec<Instant>>,
    requests: Mutex<Vec<(Instant, String)>>,
    done: AtomicBool,
}

const PAGE: &str = r#"<!doctype html><meta charset=utf-8><title>Gate open</title>
<link rel=icon href="/icon.png"><script src="/first.js"></script><p>Gate open"#;

impl Gate {
    pub fn start() -> Result<Self> {
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let address = listener.local_addr()?;
        let state = Arc::new(State::default());
        let shared = state.clone();
        thread::Builder::new().name("gate".into()).spawn(move || {
            for stream in listener.incoming() {
                // Before anything else, so a connection is never missed.
                let now = Instant::now();
                if shared.done.load(Ordering::Acquire) {
                    return;
                }
                let Ok(stream) = stream else { continue };
                shared.connections.lock().unwrap().push(now);
                let state = shared.clone();
                thread::spawn(move || answer(stream, &state));
            }
        })?;
        Ok(Self { address, state })
    }

    pub fn url(&self) -> String {
        format!("http://{}/gate", self.address)
    }

    /// The rules are in use. Call this before anything that lets the helper
    /// go on, or an honest request can look early.
    pub fn ready(&self) {
        self.state
            .ready
            .lock()
            .unwrap()
            .get_or_insert_with(Instant::now);
    }

    /// Request lines in the order of arrival.
    pub fn requests(&self) -> Vec<String> {
        let requests = self.state.requests.lock().unwrap();
        requests.iter().map(|(_, line)| line.clone()).collect()
    }

    fn early(&self) -> Result<()> {
        let ready = *self.state.ready.lock().unwrap();
        let early = |at: &Instant| ready.is_none_or(|ready| *at < ready);
        let connections = self.state.connections.lock().unwrap();
        let count = connections.iter().filter(|at| early(at)).count();
        ensure!(
            count == 0,
            "{count} connections before the rules were ready. Requests: {:?}",
            self.requests()
        );
        Ok(())
    }

    /// For rules that can't be used: watch for this long that nothing
    /// connects. `stopped` can end it as soon as the helper has exited.
    pub fn stays_closed(&self, watch: Duration, mut stopped: impl FnMut() -> bool) -> Result<()> {
        let start = Instant::now();
        loop {
            let last = start.elapsed() >= watch || stopped();
            self.early()?;
            if last {
                return Ok(());
            }
            thread::sleep(Duration::from_millis(10));
        }
    }

    /// Wait for the page's first request. Fails if anything came before
    /// `ready`. Returns the time from `ready` to that request.
    pub fn opened(&self, limit: Duration) -> Result<Duration> {
        let start = Instant::now();
        loop {
            self.early()?;
            let first = self.state.requests.lock().unwrap().first().map(|r| r.0);
            if let (Some(first), Some(ready)) = (first, *self.state.ready.lock().unwrap()) {
                return Ok(first.saturating_duration_since(ready));
            }
            ensure!(start.elapsed() < limit, "the page was never requested");
            thread::sleep(Duration::from_millis(5));
        }
    }
}

impl Drop for Gate {
    fn drop(&mut self) {
        self.state.done.store(true, Ordering::Release);
        // Wake the accept loop.
        let _ = TcpStream::connect(self.address);
    }
}

fn answer(stream: TcpStream, state: &State) -> std::io::Result<()> {
    stream.set_read_timeout(Some(Duration::from_secs(10)))?;
    let mut reader = BufReader::new(&stream);
    let mut line = String::new();
    reader.read_line(&mut line)?;
    if line.trim().is_empty() {
        return Ok(());
    }
    let request = line.trim().trim_end_matches(" HTTP/1.1").to_owned();
    state
        .requests
        .lock()
        .unwrap()
        .push((Instant::now(), request.clone()));
    loop {
        line.clear();
        if reader.read_line(&mut line)? == 0 || line == "\r\n" {
            break;
        }
    }
    let (mime, body) = match request.split(' ').nth(1) {
        Some("/gate") => ("text/html", PAGE.as_bytes()),
        Some("/first.js") => ("text/javascript", b"window.first = 1".as_slice()),
        _ => ("image/png", crate::SAMPLE_ICON),
    };
    let head = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: {mime}\r\nContent-Length: {}\r\n\
         Cache-Control: no-store\r\nConnection: close\r\n\r\n",
        body.len()
    );
    let mut stream = &stream;
    stream.write_all(head.as_bytes())?;
    stream.write_all(body)
}

/// Ways in which a good rules file can be unusable. `None` is a missing file.
/// A file that comes too late is the caller's to delay.
pub fn broken_rules(good: &[u8]) -> Vec<(&'static str, Option<Vec<u8>>)> {
    let mut flipped = good.to_vec();
    if let Some(byte) = flipped.get_mut(good.len() / 2) {
        *byte ^= 1;
    }
    let mut longer = good.to_vec();
    longer.push(0);
    vec![
        ("missing", None),
        ("empty", Some(Vec::new())),
        ("one flipped bit", Some(flipped)),
        ("cut in half", Some(good[..good.len() / 2].to_vec())),
        ("one byte too long", Some(longer)),
        ("another file", Some(b"These are no rules.".to_vec())),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;

    fn get(url: &str) -> String {
        let rest = url.strip_prefix("http://").unwrap();
        let (host, path) = rest.split_once('/').unwrap();
        let mut stream = TcpStream::connect(host).unwrap();
        write!(stream, "GET /{path} HTTP/1.1\r\nHost: {host}\r\n\r\n").unwrap();
        let mut text = String::new();
        stream.read_to_string(&mut text).unwrap();
        text
    }

    #[test]
    fn a_request_before_the_rules_are_ready_fails_the_gate() {
        let gate = Gate::start().unwrap();
        assert!(get(&gate.url()).contains("Gate open"));
        assert!(gate.stays_closed(Duration::ZERO, || false).is_err());
        gate.ready();
        assert!(gate.opened(Duration::ZERO).is_err());
    }

    #[test]
    fn a_silent_connection_also_counts() {
        let gate = Gate::start().unwrap();
        let _open = TcpStream::connect(gate.address).unwrap();
        assert!(gate.stays_closed(Duration::from_secs(5), || false).is_err());
    }

    #[test]
    fn a_page_opens_after_the_rules_are_ready() {
        let gate = Gate::start().unwrap();
        gate.stays_closed(Duration::from_millis(50), || false)
            .unwrap();
        gate.ready();
        get(&gate.url());
        assert!(gate.opened(Duration::from_secs(5)).unwrap() < Duration::from_secs(5));
        assert_eq!(gate.requests(), ["GET /gate"]);
    }

    #[test]
    fn every_broken_file_differs_from_the_good_one() {
        let good = b"compiled rules".to_vec();
        for (name, bytes) in broken_rules(&good) {
            assert_ne!(bytes.as_ref(), Some(&good), "{name}");
        }
    }
}
