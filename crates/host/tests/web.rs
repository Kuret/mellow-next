//! Real Chromium, disposable profiles, a pair of local origins and no personal data.
use anyhow::{Result, bail, ensure};
use mellow_host::{Button, Host, Input, Size, WebAction as A, WebEvent as E, browse};
use std::{
    env,
    io::{BufRead, BufReader, Write},
    net::TcpListener,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

struct Site {
    origin: String,
    done: Arc<AtomicBool>,
    worker: Option<thread::JoinHandle<()>>,
}
impl Site {
    fn new(remote: String) -> Result<Self> {
        let socket = TcpListener::bind("127.0.0.1:0")?;
        socket.set_nonblocking(true)?;
        let origin = format!("http://{}", socket.local_addr()?);
        let done = Arc::new(AtomicBool::new(false));
        let stop = done.clone();
        let worker = thread::spawn(move || {
            while !stop.load(Ordering::Acquire) {
                let Ok((mut stream, _)) = socket.accept() else {
                    thread::sleep(Duration::from_millis(5));
                    continue;
                };
                let remote = remote.clone();
                thread::spawn(move || -> std::io::Result<()> {
                    stream.set_read_timeout(Some(Duration::from_secs(2)))?;
                    let mut reader = BufReader::new(&stream);
                    let mut request = String::new();
                    reader.read_line(&mut request)?;
                    let mut header = String::new();
                    loop {
                        header.clear();
                        if reader.read_line(&mut header)? == 0 || header == "\r\n" {
                            break;
                        }
                    }
                    let mut status = "200 OK".to_string();
                    let mut mime = "text/html; charset=utf-8";
                    let body=match request.split(' ').nth(1).unwrap_or_default(){
                        "/" => r#"<!doctype html><meta charset=utf-8><title>Seabirds</title>
                            <link rel=icon href=/icon.png>
                            <style>body{margin:0;background:#1470d0}input,button,a{display:block;width:200px;height:50px;box-sizing:border-box}</style>
                            <input autofocus oninput="document.title='Typed '+this.value">
                            <a href="/across">Across</a>
                            <a target="_blank" href="/another">Another</a>
                            <form method=post action="/save"><button>Submit</button></form>
                            <a href="/download" download>Save file</a>
                            <p>Puffin and puffin</p>
                            <img src="https://ads.doubleclick.net/favicon.ico" referrerpolicy=no-referrer>"#.as_bytes().to_vec(),
                        "/icon.png" => {
                            mime="image/png";
                            // A 1x1 PNG.
                            vec![137,80,78,71,13,10,26,10,0,0,0,13,73,72,68,82,0,0,0,1,0,0,0,1,8,4,0,0,0,181,28,12,2,0,0,0,11,73,68,65,84,120,218,99,100,248,15,0,1,5,1,1,39,24,227,102,0,0,0,0,73,69,78,68,174,66,96,130]
                        }
                        "/across" => {
                            status=format!("302 Found\r\nLocation: {remote}/second");
                            Vec::new()
                        }
                        "/second" => b"<title>Cliffs</title><body style='background:#b3ca81'>Off the coast</body>".to_vec(),
                        "/save" if request.starts_with("POST ") => b"<title>Private form</title>".to_vec(),
                        "/download" => {mime="application/octet-stream"; b"file".to_vec()}
                        _ => {status="404 Not Found".into(); b"<title>Not found</title>".to_vec()}
                    };
                    write!(
                        stream,
                        "HTTP/1.1 {status}\r\nConnection: close\r\nContent-Type: {mime}\r\nContent-Length: {}\r\n\r\n",
                        body.len()
                    )?;
                    stream.write_all(&body)
                });
            }
        });
        Ok(Self {
            origin,
            done,
            worker: Some(worker),
        })
    }
}
impl Drop for Site {
    fn drop(&mut self) {
        self.done.store(true, Ordering::Release);
        self.worker.take().unwrap().join().unwrap();
    }
}

struct Tab {
    host: Box<dyn Host>,
    seen: Vec<E>,
}
impl Tab {
    fn open(url: &str) -> Result<Self> {
        Ok(Self {
            host: browse(
                env::var("MELLOW_CEF_OSR")?.into(),
                url.into(),
                Size::new(720, 460),
                true,
            )?,
            seen: Vec::new(),
        })
    }
    #[track_caller]
    fn wait(&mut self, condition: impl Fn(&E) -> bool) -> Result<()> {
        let start = Instant::now();
        loop {
            self.seen.extend(self.host.events());
            if let Some(i) = self.seen.iter().position(&condition) {
                self.seen.remove(i);
                return Ok(());
            }
            if let Some(reason) = self.host.error() {
                bail!("{reason}")
            };
            ensure!(
                start.elapsed() < Duration::from_secs(8),
                "No matching event at {}. Remaining events {:#?}",
                std::panic::Location::caller(),
                self.seen
            );
            thread::sleep(Duration::from_millis(8));
        }
    }
    #[track_caller]
    fn title(&mut self, value: &str) -> Result<()> {
        self.wait(|e| matches!(e,E::Title{title,..} if title==value))
    }
    #[track_caller]
    fn address(&mut self, value: &str, shared: bool) -> Result<()> {
        self.wait(|e| matches!(e,E::Address{url,share} if url==value && *share==shared))
    }
    #[track_caller]
    fn painted(&mut self, corner: [u8; 4]) -> Result<()> {
        let start = Instant::now();
        loop {
            if let Some(f) = self.host.take_frame()
                && f.pixels.ends_with(&corner)
            {
                return Ok(());
            }
            if let Some(reason) = self.host.error() {
                bail!("{reason}")
            }
            ensure!(
                start.elapsed() < Duration::from_secs(5),
                "No matching page paint at {}",
                std::panic::Location::caller()
            );
            thread::sleep(Duration::from_millis(8));
        }
    }
    fn press(&mut self, y: f64, button: Button) {
        self.host.send(Input::Motion(30., y));
        for down in [true, false] {
            self.host.web(A::Click {
                button,
                down,
                count: 1,
                modifiers: 0,
            });
        }
    }
    fn click(&mut self, y: f64) {
        self.press(y, Button::Left);
    }
}

#[test]
#[ignore = "Run via scripts/desktop-lab.sh with the sandboxed CEF helper"]
fn browser_navigation() -> Result<()> {
    let b = Site::new(String::new())?;
    let a = Site::new(b.origin.clone())?;
    let root = format!("{}/", a.origin);
    let next = format!("{}/second", b.origin);
    let mut tab = Tab::open(&root)?;
    for i in 0..10000 {
        tab.host.send(Input::Motion((i % 700) as f64, 340.));
    }
    tab.address(&root, true)?;
    tab.title("Seabirds")?;
    tab.wait(|e| matches!(e, E::Blocked))?;
    tab.wait(|e| matches!(e, E::Loading { running: false, .. }))?;
    tab.wait(|e| matches!(e,E::Icon{url,..} if url==&root))?;
    let blue = [208, 112, 20, 255];
    tab.painted(blue)?;
    tab.host.web(A::Find {
        text: "puffin".into(),
        forward: true,
        next: false,
    });
    tab.wait(|e| matches!(e, E::Matches { total: 2, .. }))?;
    tab.host.web(A::Find {
        text: "".into(),
        forward: true,
        next: false,
    });
    tab.click(25.);
    for down in [true, false] {
        tab.host.web(A::Key {
            code: 65,
            modifiers: 0,
            text: "a".into(),
            down,
        });
    }
    tab.title("Typed a")?;
    tab.host.web(A::Text("é🧩".into()));
    tab.title("Typed aé🧩")?;
    tab.press(70., Button::Right);
    tab.wait(|e| matches!(e,E::Context{link,..} if link==&format!("{}/across",a.origin)))?;
    tab.click(120.);
    tab.wait(|e| matches!(e,E::Open{url,..} if url==&format!("{}/another",a.origin)))?;
    tab.click(225.);
    tab.wait(|e| matches!(e, E::Refused))?;
    tab.click(75.);
    tab.address(&next, true)?;
    tab.title("Cliffs")?;
    tab.wait(|e| {
        matches!(
            e,
            E::Loading {
                running: false,
                back: true,
                ..
            }
        )
    })?;
    tab.host.web(A::Back);
    tab.address(&root, true)?;
    tab.wait(|e| {
        matches!(
            e,
            E::Loading {
                running: false,
                forward: true,
                ..
            }
        )
    })?;
    tab.host.web(A::Forward);
    tab.address(&next, true)?;
    // Chromium can announce its URL or title before the hit-test tree
    // switches to the new document. Wait for the round trip in pixels.
    tab.painted([129, 202, 179, 255])?;
    tab.seen.clear();
    tab.host.web(A::Load(root.clone()));
    tab.address(&root, true)?;
    tab.title("Seabirds")?;
    tab.painted(blue)?;
    tab.click(170.);
    tab.address(&format!("{}/save", a.origin), false)?;
    tab.title("Private form")?;
    tab.host.web(A::Load(next.clone()));
    tab.address(&next, true)?;
    Ok(())
}

#[test]
#[ignore = "Requires internet access to example.org and the sandboxed CEF helper"]
fn https_document() -> Result<()> {
    let mut tab = Tab::open("https://example.org/")?;
    tab.title("Example Domain")?;
    tab.address("https://example.org/", true)?;
    Ok(())
}
