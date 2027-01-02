//! Disposable Chromium and Gecko profiles, local origins and no personal data.
mod support;
use anyhow::{Context, Result, bail, ensure};
use mellow_host::{Button, Host, Input, SiteData, Size, WebAction as A, WebEvent as E, browse};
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

#[path = "web/accessibility.rs"]
mod accessibility;
#[cfg(target_os = "linux")]
#[path = "web/chromium_profile.rs"]
mod chromium_profile;
#[path = "web/chromium_stock.rs"]
mod chromium_stock;
#[path = "web/comparison.rs"]
mod comparison;
#[path = "web/composition.rs"]
mod composition;
#[path = "web/consent.rs"]
mod consent;
#[path = "web/dialogs.rs"]
mod dialogs;
#[path = "web/downloads.rs"]
mod downloads;
#[path = "web/filter_probe.rs"]
mod filter_probe;
#[cfg(any(target_os = "linux", target_os = "windows"))]
#[path = "web/graphics.rs"]
mod graphics;
#[path = "web/history.rs"]
mod history;
#[path = "web/input_order.rs"]
mod input_order;
#[cfg(all(target_os = "linux", feature = "ladybird-comparison"))]
#[path = "web/ladybird.rs"]
mod ladybird;
#[cfg(feature = "ladybird-guide")]
#[path = "web/ladybird_guide.rs"]
mod ladybird_guide;
#[cfg(all(target_os = "linux", feature = "ladybird-profiles"))]
#[path = "web/ladybird_profiles.rs"]
mod ladybird_profiles;
#[path = "web/linked_safety.rs"]
mod linked_safety;
#[path = "web/pace.rs"]
mod pace;
#[path = "web/partitions.rs"]
mod partitions;
#[cfg(all(target_os = "linux", feature = "patch-tests"))]
#[path = "web/patch.rs"]
mod patch;
#[path = "web/permissions.rs"]
mod permissions;
#[path = "web/sign_in.rs"]
mod sign_in;
#[cfg(all(target_os = "linux", feature = "audio-tests"))]
#[path = "web/sound.rs"]
mod sound;
#[path = "web/storage_probe.rs"]
mod storage_probe;
#[cfg(target_os = "linux")]
#[path = "web/test_origin.rs"]
mod test_origin;
#[path = "web/uploads.rs"]
mod uploads;
#[path = "web/video.rs"]
mod video;
#[cfg(all(target_os = "linux", feature = "webkit-tests"))]
#[path = "web/webkit.rs"]
mod webkit;

fn installed(profile: &mut SiteData, url: String, size: Size) -> Result<Box<dyn Host>> {
    support::seed();
    let chromium = mellow_host::chromium().context("Set MELLOW_CEF_OSR.")?;
    profile.open_chromium(&chromium, url, size)
}

/// Start a Chromium helper the way the host does and return why it refused.
/// The host itself only learns that it stopped, which any crash would show.
fn refusal(helper: &str, mode: &str, vars: &[(&str, &str)]) -> Result<String> {
    use std::process::{Command, Stdio};
    let helper = std::fs::canonicalize(helper)?;
    // A copied helper still uses the libraries of the original on Linux.
    let original = std::fs::canonicalize(env::var("MELLOW_CEF_OSR")?)?;
    let home = tempfile::tempdir()?;
    let listener = TcpListener::bind("127.0.0.1:0")?;
    listener.set_nonblocking(true)?;
    let mut child = Command::new(&helper)
        .env_clear()
        .env("LD_LIBRARY_PATH", original.parent().unwrap())
        .env("HOME", home.path())
        .env("MELLOW_HOST_HOME", home.path())
        .env(
            "MELLOW_MODE",
            format!("{}{mode}", mellow_surface::WEB_PROTOCOL),
        )
        .envs(vars.iter().copied())
        .args([
            "--ozone-platform=headless",
            "--disable-gpu",
            "--no-first-run",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let request = mellow_surface::ProfileCommand::Open {
        space: None,
        id: std::num::NonZeroU32::new(1).unwrap(),
        url: format!("http://{}/protection", listener.local_addr()?),
        size: Size::new(720, 460),
        shield: false,
        filtering: None,
        linked: false,
    };
    let _ = request.write(&mut child.stdin.take().unwrap());
    let out = child.wait_with_output()?;
    let reason = String::from_utf8_lossy(&out.stderr).into_owned();
    ensure!(!out.status.success() && out.stdout.is_empty(), "{reason}");
    assert_eq!(
        listener.accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
    Ok(reason)
}

struct Site {
    origin: String,
    done: Arc<AtomicBool>,
    worker: Option<thread::JoinHandle<()>>,
}
impl Site {
    fn new(remote: String) -> Result<Self> {
        Self::at_port(remote, 0)
    }

    fn at_port(remote: String, port: u16) -> Result<Self> {
        support::seed();
        let socket = TcpListener::bind(("127.0.0.1", port))?;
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
                    // Winsock inherits the listener's nonblocking mode. A
                    // speculative connection might not have sent any bytes.
                    stream.set_nonblocking(false)?;
                    stream.set_read_timeout(Some(Duration::from_secs(2)))?;
                    let mut reader = BufReader::new(&stream);
                    let mut request = String::new();
                    reader.read_line(&mut request)?;
                    let mut header = String::new();
                    let mut signed_in = false;
                    let mut host = String::new();
                    let mut length = 0usize;
                    loop {
                        header.clear();
                        if reader.read_line(&mut header)? == 0 || header == "\r\n" {
                            break;
                        }
                        if let Some(raw) =
                            header.to_ascii_lowercase().strip_prefix("content-length:")
                        {
                            length = raw.trim().parse().unwrap_or_default();
                        }
                        if let Some(name) = header.to_ascii_lowercase().strip_prefix("host:") {
                            host = name.trim().to_owned();
                        }
                        if header.to_ascii_lowercase().starts_with("cookie:")
                            && header.contains("signed_in=1")
                        {
                            signed_in = true;
                        }
                    }
                    let mut status = "200 OK".to_string();
                    let mut mime = "text/html; charset=utf-8";
                    let body=match request.split(' ').nth(1).unwrap_or_default(){
                        "/once"=>br#"<!doctype html><title>One page</title><style>*{margin:0}body>*{display:block;width:360px;height:40px}</style><a href="/across">Go</a><button onclick="window.open('/across')">Popup</button><form action="/save" method=post><button>Post</button></form><a download href="/download">Download</a><input type=file><button onclick="navigator.mediaDevices.getUserMedia({audio:true})">Mic</button>"#.to_vec(),
                        "/dynamic"=>format!(r#"<!doctype html>
                            <style>body{{background:#1470d0}}</style>
                            <script src="{remote}/badge.js"></script>
                            <script>document.title=window.badge?"Badge loaded":"Badge blocked"</script>"#).into_bytes(),
                        "/badge.js"=>{mime="text/javascript";b"window.badge=1".to_vec()}
                        #[cfg(all(target_os = "linux", feature = "webkit-tests"))]
                        "/watch-click" | "/watch-history" | "/watch-load" => webkit::WATCH_CLICK.as_bytes().to_vec(),
                        #[cfg(all(target_os = "linux", feature = "webkit-tests"))]
                        "/case/guide" => webkit::guide_scroll_check(),
                        #[cfg(all(target_os = "linux", feature = "webkit-tests"))]
                        "/read-controls" => include_bytes!("web/read-controls.html").to_vec(),
                        #[cfg(all(target_os = "linux", feature = "webkit-tests"))]
                        "/last-write" => webkit::LAST_WRITE.as_bytes().to_vec(),
                        "/sign-in" => sign_in::form(&remote).into_bytes(),
                        "/sign-in-frame" => sign_in::FRAME.as_bytes().to_vec(),
                        "/sign-in-autofocus" => sign_in::AUTOFOCUS.as_bytes().to_vec(),
                        "/fields-frame" => b"<!doctype html><style>body{margin:0}</style><iframe src=/lagged-fields width=720 height=460 style=border:none></iframe>".to_vec(),
                        "/lagged-fields" | "/busy-fields" | "/key-fields" | "/slow-keys" | "/file-fields" => input_order::LAGGED_FIELDS.as_bytes().to_vec(),
                        "/fields" => br#"<!doctype html><meta charset=utf-8><title>Fields</title>
                            <style>body{margin:0;background:#1470d0}input{display:block;width:200px;height:50px;box-sizing:border-box}</style>
                            <input id=one><input id=two>
                            <script>oninput=()=>document.title=one.value+'/'+two.value</script>"#.to_vec(),
                        "/remember" => comparison::REMEMBER.as_bytes().to_vec(),
                        "/login" => include_bytes!("web/login.html").to_vec(),
                        path if path.split('?').next() == Some("/find") => include_bytes!("web/find.html").to_vec(),
                        "/stray" => include_bytes!("web/stray.html").to_vec(),
                        path if path.starts_with("/cookies/") => {
                            let (line, body) = consent::serve(path, request.starts_with("POST "), &remote, &host);
                            status = line;
                            body
                        }
                        path if path.starts_with("/guard/") => {
                            let (line, body) = linked_safety::serve(path, &remote);
                            status = line;
                            body
                        }
                        "/gutter" => include_bytes!("web/gutter.html").to_vec(),
                        "/sample" => include_bytes!("web/sample.html").to_vec(),
                        "/compare" | "/case/compare" => include_bytes!("web/compare.html").to_vec(),
                        "/privacy" => include_bytes!("web/privacy.html").to_vec(),
                        "/wrapping" => include_bytes!("web/wrapping.html").to_vec(),
                        "/scroll-chain" => include_bytes!("web/scroll-chain.html").to_vec(),
                        "/movie" if !remote.is_empty() => video::embed(&remote),
                        "/movie" => video::PAGE.as_bytes().to_vec(),
                        #[cfg(all(target_os = "linux", feature = "audio-tests"))]
                        "/tone-a" | "/tone-b" => sound::PAGE.as_bytes().to_vec(),
                        #[cfg(all(target_os = "linux", feature = "audio-tests"))]
                        path @ ("/tone-a.webm" | "/tone-b.webm") => {
                            mime = "video/webm";
                            std::fs::read(format!("/tmp{path}")).unwrap()
                        }
                        "/luma.webm" => {
                            mime = "video/webm";
                            include_bytes!("web/luma.webm").to_vec()
                        }
                        "/cinema" => br#"<!doctype html><title>Player</title>
                            <style>body{margin:0;background:#1470d0}video{display:block;width:60vw;height:60vh;background:#1470d0}
                            video:fullscreen{background:#de4123}</style>
                            <video muted id=movie></video><script>
                            movie.onclick=()=>document.fullscreenElement?document.exitFullscreen():
                              movie.requestFullscreen().catch(e=>{document.title=e.name});
                            document.onfullscreenchange=()=>document.title=document.fullscreenElement?'Full screen':'Windowed';
                            </script>"#.to_vec(),
                        "/wheel" => mellow_probe::WHEEL.as_bytes().to_vec(),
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
                        #[cfg(any(target_os = "linux",target_os = "windows"))]
                        "/animation" => graphics::ANIMATION.to_vec(),
                        #[cfg(all(target_os = "linux", feature = "ladybird-profiles"))]
                        "/crash-view" => b"<title>Disposable view</title>".to_vec(),
                        #[cfg(all(target_os = "linux", feature = "ladybird-profiles"))]
                        "/observe" => partitions::page(false),
                        #[cfg(all(target_os = "linux", feature = "ladybird-profiles"))]
                        "/read-filter" | "/write-filter" => ladybird_profiles::FILTER_PAGE.to_vec(),
                        #[cfg(all(target_os = "linux", feature = "ladybird-profiles"))]
                        "/lighting-sample.js" => {mime="text/javascript"; b"window.promoted=true".to_vec()}
                        "/signed-in" => {
                            status.push_str("\r\nCache-Control: no-store");
                            if signed_in { b"cookie".to_vec() } else { b"guest".to_vec() }
                        }
                        "/scope/sw.js" => {
                            mime="application/javascript";
                            b"self.addEventListener('install', event => event.waitUntil(self.skipWaiting()));".to_vec()
                        }
                        "/write-state" | "/read-state" | "/write-saved" => {
                            let save = request.starts_with("GET /write-saved ");
                            let create = save || request.starts_with("GET /write-state ");
                            status.push_str("\r\nCache-Control: no-store");
                            if create {status.push_str("\r\nSet-Cookie: signed_in=1; HttpOnly; SameSite=Strict; Path=/");}
                            if save {status.push_str("; Max-Age=86400");}
                            partitions::page(create)
                        }
                        path if path.starts_with("/pace-") => {
                            let (kind, body) = pace::respond(path).unwrap_or_default();
                            mime = kind;
                            body
                        }
                        "/reader" => accessibility::PAGE.to_vec(),
                        "/long-reader" => format!("<!doctype html><title>Gazetteer</title><main>{}<button autofocus>Last entry</button></main>", "<p>Other towns</p>".repeat(480)).into_bytes(),
                        "/ime" => composition::EDITOR.to_vec(),
                        "/editor" => history::ENTRY.to_vec(),
                        "/bfcache-form" => history::BFCACHE_FORM.to_vec(),
                        "/bfcache-clean" => history::BFCACHE_CLEAN.to_vec(),
                        "/submit-test" => history::REDIRECT_FORM.to_vec(),
                        "/accept" if request.starts_with("POST ") => {
                            status=format!("303 See Other\r\nLocation: {remote}/private-next");
                            Vec::new()
                        }
                        "/private-next" if request.starts_with("GET ") => {
                            status="302 Found\r\nLocation: /private-receipt".into();
                            Vec::new()
                        }
                        "/private-receipt" if request.starts_with("GET ") => history::REDIRECT_RECEIPT.to_vec(),
                        "/follow" => {
                            status="302 Found\r\nLocation: /public-landing".into();
                            Vec::new()
                        }
                        "/public-landing" => b"<title>Public landing</title>".to_vec(),
                        "/private-review" => b"<title>Separate visit</title>".to_vec(),
                        "/private-form" if request.starts_with("POST ") => history::RECEIPT.to_vec(),
                        "/edit" => br#"<!doctype html>
                          <title>Unchanged</title><style>body{margin:0;background:#1470d0}
                          input{display:block;width:100px;height:40px;margin:0}</style>
                          <input type=checkbox id=box onchange="document.title=this.checked?'On':'Off'">
                          <script>box.dispatchEvent(new Event('input',{bubbles:true}))</script>"#.to_vec(),
                        "/select" => br#"<!doctype html>
                          <title>Pick</title><style>body{margin:0;background:#1470d0}
                          select{display:block;font:24px sans-serif;width:224px;height:40px}</style>
                          <select aria-label=Bird onchange="document.title='Chosen '+this.value">
                           <option>Puffin</option><option>Guillemot</option><option>Razorbill</option>
                           <option>Gannet</option><option>Fulmar</option>
                          </select>
                          <input aria-label=Note style="position:absolute;top:270px;left:8px;width:180px;height:40px"
                                 oninput="document.title='Typed '+this.value">"#.to_vec(),
                        "/underlay" => br#"<!doctype html>
                          <title>Before opening controls</title>
                          <script>
                            document.addEventListener("visibilitychange", () => {
                              if (document.hidden) location.replace("/second");
                            });
                          </script>"#.to_vec(),
                        "/tools-focus" => br#"<!doctype html><meta charset=utf-8>
                          <style>body{margin:0;background:#1470d0}</style>
                          <input autofocus oninput="document.title='Field '+this.value">
                          <script>
                            const report=()=>document.title="Viewport "+innerHeight;
                            report();addEventListener("resize",report);
                            let keys="";
                            onkeydown=e=>document.title="Page "+(keys+=e.key);
                          </script>"#.to_vec(),
                        "/tools" => br#"<!doctype html><meta charset=utf-8>
                          <style>body{margin:0;background:#1470d0}
                          #target{position:absolute;background:#d06a10;left:30px;top:50px;width:312px;height:135px}</style>
                          <div id=target></div>
                          <script>
                            const report=()=>document.title="Viewport "+innerHeight;
                            report();addEventListener("resize",report);
                          </script>"#.to_vec(),
                        "/picker" => br#"<!doctype html><meta charset=utf-8>
                          <title>Target visible</title>
                          <style>body{margin:0;background:#1470d0}
                          #target{position:absolute;background:#d06a10;left:30px;top:50px;width:312px;height:135px}</style>
                          <div id=target></div>
                          <script>
                            setInterval(() => {
                              const element = document.getElementById("target");
                              if (element && getComputedStyle(element).display === "none") {
                                document.title = "Target hidden";
                              }
                            }, 50);
                          </script>"#.to_vec(),
                        "/protection" => br#"<!doctype html><meta charset=utf-8>
                          <style>body{background:white}</style>
                          <title>Checking</title>
                          <div id=slot class=ad-slot>Test slot</div>
                          <script src="/ads/cbr.js"></script>
                          <script>
                            const observe = () => {
                              const request = window.promoted ? "allowed" : "blocked";
                              const visible = getComputedStyle(document.getElementById("slot")).display !== "none";
                              const label = request + (visible ? " visible" : " hidden");
                              if (document.title !== label) document.title = label;
                            };
                            setInterval(observe,20);
                          </script>"#.to_vec(),
                        "/ads/cbr.js" => {mime="text/javascript"; b"window.promoted=true".to_vec()}
                        "/busy" => br#"<!doctype html>
                          <title>Ready</title>
                          <body style="margin:0;background:#1470d0" onclick="
                            const until = performance.now() + 1350;
                            while (performance.now() < until) {}
                            document.title = 'Done';">Check</body>"#.to_vec(),
                        "/idle" => br#"<!doctype html>
                          <title>Waiting</title><body style="background:#1470d0">
                          <script>
                            setTimeout(() => {
                              document.body.style.background = '#b3ca81';
                              document.title = 'Updated';
                            }, 2000);
                          </script>"#.to_vec(),
                        "/corner" => br#"<!doctype html>
                          <title>Corner</title>
                          <style>body{margin:0;background:#1470d0}
                          button{position:fixed;right:2px;bottom:2px;width:7px;height:7px;border:0;padding:0;background:#b3ca81}</style>
                          <button onclick="document.title='edge '+Math.round(devicePixelRatio*100)"></button>"#.to_vec(),
                        "/zoom" => br#"<!doctype html>
                          <style>body{margin:0}button{position:absolute;top:70px;left:25px;height:28px;width:40px}</style>
                          <button onclick="document.title='click '+Math.round(devicePixelRatio*100)">test</button>
                          <script>
                            function resize() {
                              const ratio = Math.round(devicePixelRatio * 100);
                              document.body.style.background = 'rgb(20,112,' + ratio % 251 + ')';
                              // A second resize at the same density must not erase the
                              // click before Gecko dispatches its title-change event.
                              if (document.title !== 'click ' + ratio) document.title = 'zoom ' + ratio;
                            }
                            window.onresize = resize;
                            resize();
                          </script>"#.to_vec(),
                        "/screen"|"/screen?reset" => br#"<!doctype html>
                          <style>body{margin:0;background:#1470d0}
                          button{position:absolute;top:118px;left:25px;height:20px;width:40px}</style>
                          <button onclick="document.title='click '+devicePixelRatio+' '+innerWidth+' '+innerHeight">test</button>"#.to_vec(),
                        "/icon-reader" => {
                            status.push_str("\r\nSet-Cookie: signed_in=1; HttpOnly; SameSite=Lax; Path=/");
                            format!(r#"<!doctype html><link rel=icon href="/reader.png#test">
                              <script>{}
                              onload = async () => {{
                                try {{
                                  const value = await mellowIcon(() => true);
                                  const bytes = value ? atob(value) : "";
                                  document.title = bytes.length === 2304 && bytes.charCodeAt(3) === 255 ?
                                    "Raster" : "No icon";
                                }} catch (e) {{ document.title = e.name; }}
                              }};
                              </script>"#, include_str!("../../session/src/site-icon.js")).into_bytes()
                        }
                        "/reader.png" if signed_in => { status = "403 Forbidden".into(); Vec::new() }
                        "/icon.png" | "/reader.png" => {
                            mime="image/png";
                            mellow_probe::SAMPLE_ICON.to_vec()
                        }
                        "/across" => {
                            status=format!("302 Found\r\nLocation: {remote}/second");
                            Vec::new()
                        }
                        "/second" => b"<title>Cliffs</title><body style='background:#b3ca81'>Off the coast</body>".to_vec(),
                        "/save" if request.starts_with("POST ") => b"<title>Private form</title>".to_vec(),
                        "/uploads" => uploads::PAGE.as_bytes().to_vec(),
                        "/verify-upload" if request.starts_with("POST ") => uploads::verify(reader,length)?,
                        "/dialogs" => dialogs::PAGE.as_bytes().to_vec(),
                        "/permissions" => permissions::PAGE.as_bytes().to_vec(),
                        #[cfg(target_os = "linux")]
                        "/test-devices" => permissions::synthetic_devices(),
                        #[cfg(target_os = "linux")]
                        "/capture" => permissions::CAPTURE.as_bytes().to_vec(),
                        "/files" => {
                            status.push_str("\r\nSet-Cookie: signed_in=1; HttpOnly; SameSite=Lax; Path=/");
                            downloads::PAGE.as_bytes().to_vec()
                        }
                        "/get-ticket" => {
                            status="302 Found\r\nLocation: /file-ticket".into();
                            vec![]
                        }
                        "/file-ticket" => {
                            status.push_str("\r\nContent-Disposition: attachment; filename=\"water.txt\"\r\nCache-Control: no-store");
                            mime="text/plain";
                            if signed_in { b"ticket from the current session".to_vec() } else { b"guest ticket".to_vec() }
                        }
                        "/stream-page" => {
                            // The address and title have committed but the network load is
                            // deliberately unfinished. Stop as soon as the browser leaves.
                            write!(stream, "HTTP/1.1 {status}\r\nConnection: close\r\nContent-Type: text/html\r\nContent-Length: 65536\r\n\r\n<!doctype html><title>Streaming</title><body>")?;
                            stream.write_all(&[b'x';4096])?;
                            stream.set_read_timeout(Some(Duration::from_secs(10)))?;
                            let mut end = String::new();
                            let _ = BufReader::new(&stream).read_line(&mut end);
                            return Ok(());
                        }
                        "/oversize-file" | "/incomplete-file" | "/streamed-file" => {
                            let stream_to_end = request.contains("/streamed-file ");
                            status.push_str("\r\nContent-Disposition: attachment; filename=\"notes.exe\"");
                            if !stream_to_end {
                                let length = if request.contains("/oversize-file ") { 536870913 } else { 262144 };
                                status.push_str(&format!("\r\nContent-Length: {length}"));
                            }
                            write!(stream, "HTTP/1.1 {status}\r\nConnection: close\r\nContent-Type: application/octet-stream\r\n\r\n")?;
                            stream.write_all(&[b'z'; 65536])?;
                            thread::sleep(Duration::from_millis(650));
                            return Ok(());
                        }
                        "/long-transfer" => {
                            status.push_str("\r\nContent-Disposition: attachment; filename=\"data.txt\"");
                            write!(stream, "HTTP/1.1 {status}\r\nConnection: close\r\nContent-Type: application/octet-stream\r\nContent-Length: 1048576\r\n\r\n")?;
                            // Keep the transfer incomplete until the browser cancels it.
                            // The test process can be descheduled between progress events.
                            for _ in 0..8 {
                                stream.write_all(&[b'x';65536])?;
                                thread::sleep(Duration::from_millis(70));
                            }
                            stream.set_read_timeout(Some(Duration::from_secs(10)))?;
                            let _ = std::io::Read::read(&mut stream, &mut [0]);
                            return Ok(());
                        }
                        "/download" => {mime="application/octet-stream"; b"file".to_vec()}
                        "/attachment" => {
                            status.push_str("\r\nContent-Disposition: attachment; filename=sample.html");
                            b"<title>Attachment</title>".to_vec()
                        }
                        "/relay-download" => {
                            status="302 Found\r\nLocation: /download".into();
                            Vec::new()
                        }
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

#[test]
fn slow_request_headers() -> Result<()> {
    use std::{io::Read, net::TcpStream};
    let site = Site::new(String::new())?;
    let mut socket = TcpStream::connect(site.origin.trim_start_matches("http://"))?;
    socket.set_read_timeout(Some(Duration::from_secs(3)))?;
    // Chromium can connect before the user commits a navigation.
    thread::sleep(Duration::from_millis(100));
    socket.write_all(b"GET /picker HTTP/1.1\r\n")?;
    thread::sleep(Duration::from_millis(100));
    socket.write_all(b"Host: localhost\r\n\r\n")?;
    let mut body = String::new();
    socket.read_to_string(&mut body)?;
    assert!(body.starts_with("HTTP/1.1 200 OK"));
    assert!(body.contains("Target visible"));
    Ok(())
}

struct Tab {
    host: Box<dyn Host>,
    seen: Vec<E>,
    preparing: Option<Instant>,
}
impl Tab {
    fn new(host: Box<dyn Host>) -> Self {
        let preparing = (host.engine().is_some() && !host.unfiltered_once()).then(Instant::now);
        Self {
            host,
            seen: vec![],
            preparing,
        }
    }

    fn events(&mut self) -> Vec<E> {
        let events = self.host.events();
        if self.preparing.is_some()
            && self
                .seen
                .iter()
                .chain(&events)
                .any(|e| matches!(e, E::RulesApplied(_)))
        {
            self.preparing = None;
        }
        events
    }
    fn open(url: &str) -> Result<Self> {
        Self::at(url, Size::new(720, 460))
    }
    fn gecko(url: &str) -> Result<Self> {
        Self::gecko_at(url, Size::new(720, 460))
    }

    fn gecko_at(url: &str, size: Size) -> Result<Self> {
        support::seed();
        let path = env::var("MELLOW_GECKO")?;
        Ok(Self::new(mellow_host::browse_gecko(
            path.into(),
            url.into(),
            size,
        )?))
    }

    fn at(url: &str, size: Size) -> Result<Self> {
        support::seed();
        Ok(Self::new(browse(
            env::var("MELLOW_CEF_OSR")?.into(),
            url.into(),
            size,
            true,
        )?))
    }
    #[track_caller]
    fn wait(&mut self, condition: impl Fn(&E) -> bool) -> Result<()> {
        let mut start = Instant::now();
        let mut starting = cfg!(windows) && self.preparing.is_none() && self.seen.is_empty();
        loop {
            let preparing = self.preparing.is_some();
            let events = self.events();
            self.seen.extend(events);
            if preparing && self.preparing.is_none() {
                start = Instant::now();
            }
            if starting && !self.seen.is_empty() {
                starting = false;
                eprintln!("First event after {} ms", start.elapsed().as_millis());
                start = Instant::now();
            }
            if let Some(i) = self.seen.iter().position(&condition) {
                self.seen.remove(i);
                return Ok(());
            }
            if let Some(reason) = self.host.error() {
                bail!("{reason}")
            };
            ensure!(
                self.preparing.map_or_else(
                    || start.elapsed() < Duration::from_secs(if starting { 12 } else { 8 }),
                    |launch| launch.elapsed() < Duration::from_secs(60),
                ),
                "Timed out waiting for a matching event at {}. Opening status {:?}. Unmatched events {:#?}",
                std::panic::Location::caller(),
                self.host.opening_status(),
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
        self.wait(|e| matches!(e,E::Address{url,share,..} if url==value && *share==shared))
    }
    #[track_caller]
    fn painted(&mut self, corner: [u8; 4]) -> Result<()> {
        self.paint(|f| f.pixels.ends_with(&corner)).map(drop)
    }
    #[track_caller]
    fn paint(&mut self, check: impl Fn(&mellow_host::Frame) -> bool) -> Result<mellow_host::Frame> {
        let start = Instant::now();
        loop {
            if let Some(f) = self.host.take_frame()
                && check(&f)
            {
                return Ok(f);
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
    fn key(&self, code: u16) {
        self.type_key(code, 0, "");
    }

    fn type_key(&self, code: u16, modifiers: u32, text: &str) {
        for down in [true, false] {
            self.host.web(A::Key {
                code,
                modifiers,
                text: text.into(),
                down,
            });
        }
    }

    fn press(&mut self, y: f64, button: Button) {
        self.click_at(30., y, button)
    }
    fn click_at(&mut self, x: f64, y: f64, button: Button) {
        self.host.send(Input::Motion(x, y));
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
    tab.wait(|e| matches!(e,E::Version(v) if v=="158.0.8127.108"))?;
    for i in 0..10000 {
        tab.host.send(Input::Motion((i % 700) as f64, 340.));
    }
    tab.address(&root, true)?;
    tab.title("Seabirds")?;
    tab.wait(|e| {
        matches!(
            e,
            E::Filtering {
                enabled: true,
                blocked: 1..,
                ..
            }
        )
    })?;
    tab.wait(|e| matches!(e, E::Loading { running: false, .. }))?;
    tab.wait(|e| matches!(e,E::Icon{url,..} if url==&root))?;
    let blue = [208, 112, 20, 255];
    tab.painted(blue)?;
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
    tab.wait(|e| matches!(e, E::Edited))?;
    tab.host.web(A::Text("é🧩".into()));
    tab.title("Typed aé🧩")?;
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
#[ignore = "Run via scripts/desktop-lab.sh with the sandboxed CEF helper"]
fn browser_protection() -> Result<()> {
    let a = Site::new(String::new())?;
    // Generic cosmetic blocking is disabled on 127.0.0.1 by EasyList.
    let origin = a.origin.replace("127.0.0.1", "rules.localhost");
    let mut profile = SiteData::default();
    let mut tab = Tab::new(profile.chromium(
        env::var("MELLOW_CEF_OSR")?.into(),
        format!("{origin}/protection"),
        Size::new(720, 460),
        true,
    )?);
    tab.wait(|e| {
        matches!(
            e,
            E::Filtering {
                enabled: true,
                blocked: 1..,
                ..
            }
        )
    })?;
    tab.title("blocked hidden")?;
    for (enabled, title) in [(false, "allowed visible"), (true, "blocked hidden")] {
        let generation = profile.set_rules(Default::default(), Some(enabled))?;
        tab.wait(|e| matches!(e, E::RulesApplied(g) if *g == generation))?;
        tab.host.web(A::Reload { fresh: true });
        tab.title(title)?;
    }
    Ok(())
}

#[test]
#[ignore = "Run via scripts/desktop-lab.sh with the sandboxed CEF helper"]
fn browser_dropdown() -> Result<()> {
    check_dropdown(Tab::at)
}

fn check_dropdown(open: impl Fn(&str, Size) -> Result<Tab>) -> Result<()> {
    let a = Site::new(String::new())?;
    for scale in [1.0, 1.5] {
        let mut tab = open(
            &format!("{}/select", a.origin),
            Size::new(720, 460).scaled(scale),
        )?;
        tab.title("Pick")?;
        let menu = |frame: &mellow_host::Frame| {
            let at =
                ((frame.size.width() * (106. * scale) as u32 + (40. * scale) as u32) * 4) as usize;
            frame.pixels[at..at + 4] != [0xd0, 0x70, 0x14, 0xff]
        };
        tab.paint(|f| f.pixels.ends_with(&[0xd0, 0x70, 0x14, 0xff]) && !menu(f))?;
        tab.click(18.);
        tab.paint(menu)?;
        tab.click(106.);
        tab.wait(|e| matches!(e, E::Title{title,..} if title.starts_with("Chosen ")))?;
        tab.paint(|f| !menu(f))?;
    }
    Ok(())
}

#[test]
#[ignore = "Run via scripts/desktop-lab.sh with the sandboxed CEF helper"]
fn device_scale() -> Result<()> {
    let a = Site::new(String::new())?;
    let url = format!("{}/screen", a.origin);
    let mut tab = Tab::at(&url, Size::new(720, 460).scaled(1.5))?;
    for (width, height, scale) in [
        (720, 460, 1.5),
        (720, 460, 1.25),
        (721, 461, 1.25),
        (720, 460, 2.),
        (720, 460, 1.),
    ] {
        let size = Size::new(width, height).scaled(scale);
        tab.host.send(Input::Resize(size));
        let frame = tab.paint(|p| p.pixels.ends_with(&[0xd0, 0x70, 0x14, 0xff]))?;
        ensure!(
            size.accepts(frame.size),
            "Received {:?} for {size:?}",
            frame.size
        );
        tab.click(128.);
        // Blink reports the window extent after rounding its physical
        // backing store. At 125% a 721-DIP request can occupy 902 pixels.
        let css = |physical: u32| (physical as f32 / scale).round() as u32;
        let (w, h) = (css(frame.size.width()), css(frame.size.height()));
        ensure!(w.abs_diff(width) <= 1 && h.abs_diff(height) <= 1);
        tab.title(&format!("click {scale} {w} {h}"))?;
    }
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
#[test]
#[ignore = "Requires a Gecko build with the Mellow chrome module"]
fn gecko_navigation() -> Result<()> {
    let b = Site::new(String::new())?;
    let a = Site::new(b.origin.clone())?;
    let root = format!("{}/", a.origin);
    let next = format!("{}/second", b.origin);
    let mut tab = Tab::gecko(&root)?;
    tab.wait(|e| matches!(e,E::Version(v) if v=="162.0.2"))?;
    tab.address(&root, true)?;
    tab.title("Seabirds")?;
    let blue = [208, 112, 20, 255];
    tab.painted(blue)?;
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
    tab.wait(|e| matches!(e, E::Edited))?;
    tab.host.web(A::Text("é🧩".into()));
    tab.title("Typed aé🧩")?;
    tab.click(75.);
    tab.address(&next, true)?;
    tab.title("Cliffs")?;
    tab.painted([129, 202, 179, 255])?;
    tab.host.web(A::Back);
    tab.address(&root, true)?;
    tab.painted(blue)?;
    tab.click(170.);
    tab.address(&format!("{}/save", a.origin), false)?;
    tab.title("Private form")?;
    Ok(())
}
#[test]
#[ignore = "Requires a Gecko build with the Mellow chrome module"]
fn gecko_dropdown() -> Result<()> {
    let a = Site::new(String::new())?;
    let mut tab = Tab::gecko(&format!("{}/select", a.origin))?;
    tab.title("Pick")?;
    let menu = |frame: &mellow_host::Frame| {
        let at = ((frame.size.width() * 106 + 40) * 4) as usize;
        frame.pixels[at..at + 4] != [0xd0, 0x70, 0x14, 0xff]
    };
    tab.painted([0xd0, 0x70, 0x14, 0xff])?;
    tab.click(18.);
    tab.paint(menu)?;
    tab.click(106.);
    tab.title("Chosen Guillemot")?;
    tab.paint(|f| !menu(f))?;
    tab.host
        .send(Input::Resize(Size::new(720, 460).scaled(1.5)));
    tab.painted([0xd0, 0x70, 0x14, 0xff])?;
    for (code, expected) in [(27, None), (40, Some("Razorbill")), (35, Some("Fulmar"))] {
        tab.click(18.);
        let overlay = |f: &mellow_host::Frame| {
            let at = ((f.size.width() * 159 + 60) * 4) as usize;
            f.pixels[at..at + 4] != [0xd0, 0x70, 0x14, 0xff]
        };
        tab.paint(overlay)?;
        tab.key(code);
        if let Some(choice) = expected {
            tab.key(13);
            tab.title(&format!("Chosen {choice}"))?;
        }
        tab.paint(|f| !overlay(f))?;
    }
    Ok(())
}

#[test]
#[ignore = "Requires the CEF helper"]
fn browser_pulse() -> Result<()> {
    check_pulse(Tab::open)
}

#[test]
#[ignore = "Requires a Gecko build with the Mellow chrome module"]
fn gecko_pulse() -> Result<()> {
    check_pulse(Tab::gecko)
}

fn check_pulse(open: impl FnOnce(&str) -> Result<Tab>) -> Result<()> {
    use std::num::NonZeroU32;
    let a = Site::new(String::new())?;
    let mut tab = open(&format!("{}/busy", a.origin))?;
    tab.title("Ready")?;
    tab.painted([0xd0, 0x70, 0x14, 0xff])?;
    let first = NonZeroU32::MAX;
    let page = NonZeroU32::new(1).unwrap();
    let helper = NonZeroU32::new(2).unwrap();
    tab.host.pulse(first, true);
    tab.wait(|e| *e == E::Pulse(first))?;
    tab.click(10.);
    thread::sleep(Duration::from_millis(100));
    // The simulated long task blocks the document, not the browser process.
    tab.host.pulse(page, true);
    thread::sleep(Duration::from_millis(20));
    tab.host.pulse(helper, false);
    tab.wait(|e| *e == E::Pulse(helper))?;
    ensure!(!tab.seen.contains(&E::Pulse(page)));
    tab.wait(|e| *e == E::Pulse(page))?;
    tab.title("Done")?;
    tab.host.freeze(true);
    tab.host.pulse(first, true);
    tab.host.freeze(false);
    tab.host.pulse(page, true);
    tab.wait(|e| *e == E::Pulse(page))?;
    ensure!(!tab.seen.contains(&E::Pulse(first)));
    Ok(())
}

#[test]
#[ignore = "Requires a Gecko build with the Mellow chrome module"]
fn gecko_idle() -> Result<()> {
    let a = Site::new(String::new())?;
    let mut tab = Tab::gecko(&format!("{}/idle", a.origin))?;
    tab.title("Waiting")?;
    tab.painted([0xd0, 0x70, 0x14, 0xff])?;
    thread::sleep(Duration::from_millis(650));
    let _ = tab.host.take_frame();
    let start = Instant::now();
    let mut duplicate_frames = 0;
    while start.elapsed() < Duration::from_millis(900) {
        if tab.host.take_frame().is_some() {
            duplicate_frames += 1;
        }
        thread::sleep(Duration::from_millis(12));
    }
    tab.title("Updated")?;
    let update = Instant::now();
    tab.painted([0x81, 0xca, 0xb3, 0xff])?;
    ensure!(
        update.elapsed() < Duration::from_millis(550),
        "Late paint after a content mutation"
    );
    ensure!(
        duplicate_frames == 0,
        "Sent {duplicate_frames} identical frames while idle"
    );
    tab.host.freeze(true);
    thread::sleep(Duration::from_millis(175));
    ensure!(tab.host.take_frame().is_none());
    tab.host.freeze(false);
    tab.painted([0x81, 0xca, 0xb3, 0xff])?;
    Ok(())
}

#[test]
#[ignore = "Requires a Gecko build with the Mellow chrome module"]
fn gecko_zoom() -> Result<()> {
    let a = Site::new(String::new())?;
    let url = format!("{}/zoom", a.origin);
    check_gecko_zoom(Tab::gecko(&url)?, &url)
}

fn check_gecko_zoom(mut tab: Tab, url: &str) -> Result<()> {
    tab.address(url, true)?;
    tab.painted([100, 112, 20, 255])?;
    for (width, height, density) in [
        (720, 460, 1.0f32),
        (721, 461, 1.25),
        (693, 451, 1.75),
        (800, 520, 2.0),
    ] {
        let size = Size::new(width, height).scaled(density);
        tab.host.send(Input::Resize(size));
        for zoom in [125, 110, 90, 175, 50, 200, 25, 300, 400, 100] {
            tab.host.web(A::Zoom(zoom));
            // A device pixel has an integer number of Gecko app units.
            let units = (60. / density).round();
            let ratio = (6000. / (units / (zoom as f32 / 100.)).round()).round() as u16;
            let f = tab.paint(|f| f.pixels.ends_with(&[(ratio % 251) as u8, 112, 20, 255]))?;
            ensure!(size.accepts(f.size));
            tab.click_at(
                42. * zoom as f64 / 100.,
                84. * zoom as f64 / 100.,
                Button::Left,
            );
            tab.title(&format!("click {ratio}"))?;
        }
    }
    Ok(())
}

#[test]
#[ignore = "Requires a Gecko build with the Mellow chrome module"]
fn gecko_narrow() -> Result<()> {
    let a = Site::new(String::new())?;
    let url = format!("{}/screen", a.origin);
    let mut tab = Tab::gecko_at(&url, Size::new(302, 614))?;
    tab.address(&url, true)?;
    for (width, height) in [(302, 614), (464, 660), (160, 192), (812, 534), (385, 618)] {
        let size = Size::new(width, height);
        tab.host.send(Input::Resize(size));
        tab.painted([0xd0, 0x70, 0x14, 0xff])?;
        tab.click(128.);
        tab.title(&format!("click 1 {width} {height}"))?;
    }
    Ok(())
}

#[test]
#[ignore = "Requires a Gecko build with the Mellow chrome module"]
fn gecko_corner() -> Result<()> {
    let a = Site::new(String::new())?;
    let mut tab = Tab::gecko(&format!("{}/corner", a.origin))?;
    tab.title("Corner")?;
    for (width, height, density) in [
        (720, 460, 1.0_f32),
        (905, 531, 1.75),
        (967, 547, 1.3),
        (850, 513, 2.25),
        (816, 509, 1.1),
        (802, 535, 1.5),
    ] {
        let size = Size::new(width, height).scaled(density);
        tab.host.send(Input::Resize(size));
        let x = width as f64 - 5.;
        let y = height as f64 - 5.;
        tab.paint(|frame| {
            let at = (x * size.factor() as f64).round() as u32
                + (y * size.factor() as f64).round() as u32 * frame.size.width();
            frame.pixels.as_chunks::<4>().0[at as usize] == [0x81, 0xca, 0xb3, 0xff]
        })?;
        tab.click_at(x, y, Button::Left);
        let ratio = (6000. / (60. / size.factor()).round()).round() as u32;
        tab.title(&format!("edge {ratio}"))?;
    }
    Ok(())
}

#[test]
#[ignore = "Requires a Gecko build with the Mellow chrome module"]
fn gecko_scale() -> Result<()> {
    let a = Site::new(String::new())?;
    let url = format!("{}/screen", a.origin);
    let mut tab = Tab::gecko(&url)?;
    tab.address(&url, true)?;
    // At 125% a one-DIP change can leave the old child viewport just
    // 0.8 CSS pixels from the requested size. Race both directions.
    let neighbors = [(721, 461, 1.25), (720, 460, 1.25)];
    for (width, height, scale) in [(720, 460, 1.), (810, 500, 1.5)]
        .into_iter()
        .chain(neighbors.into_iter().cycle().take(24))
        .chain([(720, 460, 2.), (720, 460, 1.)])
    {
        let size = Size::new(width, height).scaled(scale);
        tab.host.send(Input::Resize(size));
        tab.painted([0xd0, 0x70, 0x14, 0xff])?;
        tab.click(128.);
        tab.title(&format!("click {scale} {width} {height}"))?;
    }
    Ok(())
}
#[test]
#[ignore = "Requires a Gecko build with the Mellow chrome module"]
fn gecko_restrictions() -> Result<()> {
    check_restrictions(Tab::gecko)
}

fn check_restrictions(open: fn(&str) -> Result<Tab>) -> Result<()> {
    let a = Site::new(String::new())?;
    let root = format!("{}/screen", a.origin);
    let mut tab = open(&root)?;
    tab.address(&root, true)?;
    tab.painted([0xd0, 0x70, 0x14, 0xff])?;
    for (i, route) in ["download", "attachment", "relay-download"]
        .into_iter()
        .enumerate()
    {
        tab.seen.clear();
        tab.host.web(A::Load(format!("{}/{route}", a.origin)));
        tab.wait(|e| matches!(e, E::Refused))?;
        tab.click(128.);
        tab.title("click 1 720 460")?;
        ensure!(
            !tab.seen
                .iter()
                .any(|e| matches!(e, E::Address { .. } | E::Open { .. }))
        );
        let next = if i % 2 == 0 {
            format!("{root}?reset")
        } else {
            root.clone()
        };
        tab.host.web(A::Load(next.clone()));
        tab.address(&next, true)?;
        tab.painted([0xd0, 0x70, 0x14, 0xff])?;
    }
    Ok(())
}
#[test]
#[ignore = "Requires a Gecko build with the Mellow chrome module"]
fn gecko_links() -> Result<()> {
    check_links(Tab::gecko)
}

fn check_links(open: fn(&str) -> Result<Tab>) -> Result<()> {
    let a = Site::new(String::new())?;
    let root = format!("{}/", a.origin);
    let mut tab = open(&root)?;
    tab.title("Seabirds")?;
    tab.painted([0xd0, 0x70, 0x14, 0xff])?;
    tab.host.send(Input::Motion(30., 70.));
    tab.wait(|e| matches!(e,E::Hover(link) if link==&format!("{}/across",a.origin)))?;
    tab.press(70., Button::Right);
    tab.wait(|e| matches!(e,E::Context{link,..} if link==&format!("{}/across",a.origin)))?;
    tab.click(120.);
    tab.wait(
        |e| matches!(e,E::Open{url,background:false} if url==&format!("{}/another",a.origin)),
    )?;
    // The mouse grant was consumed. Activate that same focused anchor by keyboard.
    tab.key(13);
    tab.wait(
        |e| matches!(e,E::Open{url,background:false} if url==&format!("{}/another",a.origin)),
    )?;
    tab.press(75., Button::Middle);
    tab.wait(|e| matches!(e,E::Open{url,background:true} if url==&format!("{}/across",a.origin)))?;
    tab.click(225.);
    tab.wait(|e| matches!(e, E::Refused))?;
    tab.click(25.);
    tab.host.web(A::Text("seabirds".into()));
    tab.title("Typed seabirds")?;
    tab.host.web(A::Edit(mellow_host::Edit::SelectAll));
    tab.wait(|e| matches!(e,E::Selection(s) if s=="seabirds"))?;
    tab.host.web(A::Text("moss".into()));
    tab.title("Typed moss")?;
    Ok(())
}
#[test]
#[ignore = "Requires a Gecko build with the Mellow chrome module"]
fn gecko_find_burst() -> Result<()> {
    check_find_burst(Tab::gecko)
}

fn check_find_burst(open: fn(&str) -> Result<Tab>) -> Result<()> {
    let a = Site::new(String::new())?;
    let root = format!("{}/", a.origin);
    let mut tab = open(&root)?;
    tab.title("Seabirds")?;
    tab.painted([0xd0, 0x70, 0x14, 0xff])?;
    // Paste a search and hit Return before the first result comes back.
    // Every step must move from the preceding selection, including reverse.
    for (next, forward) in [(false, true), (true, true), (true, true), (true, false)] {
        tab.host.web(A::Find {
            text: "puffin".into(),
            forward,
            next,
        });
    }
    let mut replies = Vec::new();
    let start = Instant::now();
    while replies.len() < 4 && start.elapsed() < Duration::from_secs(8) {
        for event in tab.host.events() {
            if let E::Matches { index, total } = event {
                replies.push((index, total));
            }
        }
        thread::sleep(Duration::from_millis(8));
    }
    assert_eq!(replies, [(1, 2), (2, 2), (1, 2), (2, 2)]);
    Ok(())
}
#[test]
#[ignore = "Requires a Gecko build with the Mellow chrome module"]
fn gecko_find() -> Result<()> {
    check_find(Tab::gecko)
}

fn check_find(open: fn(&str) -> Result<Tab>) -> Result<()> {
    let a = Site::new(String::new())?;
    let root = format!("{}/", a.origin);
    let mut tab = open(&root)?;
    tab.title("Seabirds")?;
    tab.painted([0xd0, 0x70, 0x14, 0xff])?;
    let mut again = false;
    for _ in 0..5 {
        for (forward, i) in [(true, 1), (true, 2), (false, 1), (false, 2)] {
            tab.host.web(A::Find {
                text: "puffin".into(),
                forward,
                next: again,
            });
            tab.wait(|e| matches!(e,E::Matches{total:2,index} if *index==i))?;
            again = true;
        }
    }
    tab.host.web(A::Find {
        text: "".into(),
        forward: true,
        next: false,
    });
    tab.seen.extend(tab.host.events());
    let extra: Vec<_> = tab
        .seen
        .iter()
        .filter(|e| matches!(e, E::Matches { .. }))
        .collect();
    ensure!(extra.is_empty(), "Repeated match counts {extra:?}");
    tab.wait(|e| matches!(e,E::Icon{url,..} if url==&root))?;
    Ok(())
}
#[test]
#[ignore = "Run via scripts/desktop-lab.sh with the sandboxed CEF helper"]
fn browser_edits_without_typing() -> Result<()> {
    let a = Site::new(String::new())?;
    let mut tab = Tab::open(&format!("{}/edit", a.origin))?;
    tab.title("Unchanged")?;
    tab.painted([0xd0, 0x70, 0x14, 0xff])?;
    tab.seen.extend(tab.host.events());
    assert!(!tab.seen.iter().any(|e| matches!(e, E::Edited)));
    tab.click(18.);
    let start = Instant::now();
    while !tab.host.has_pending_edit() {
        ensure!(start.elapsed() < Duration::from_secs(8), "No trusted edit");
        thread::sleep(Duration::from_millis(8));
    }
    tab.title("On")?;
    tab.wait(|e| matches!(e, E::Edited))?;
    assert!(!tab.host.has_pending_edit());
    tab.click(18.);
    tab.title("Off")?;
    tab.seen.extend(tab.host.events());
    assert!(!tab.seen.iter().any(|e| matches!(e, E::Edited)));
    Ok(())
}
#[test]
#[ignore = "Requires a private desktop and the windowed Chromium helper"]
fn browser_native_tools() -> Result<()> {
    use mellow_host::{InspectorCommand as I, InspectorEvent as W};
    if env::var("MELLOW_TEST_NATIVE_INSPECTOR").as_deref() != Ok("1") {
        return Ok(());
    }
    let site = Site::new(String::new())?;
    let url = format!("{}/picker", site.origin);
    let mut tab = Tab::new(mellow_host::browse_inspectable(
        env::var("MELLOW_CEF_OSR")?.into(),
        url.clone(),
        Size::new(720, 460),
        true,
    )?);
    tab.title("Target visible")?;
    tab.address(&url, true)?;
    tab.painted([0xd0, 0x70, 0x14, 0xff])?;
    assert!(tab.host.can_inspect());
    let close = |id| move |ev: &E| matches!(ev,E::Inspector(n,W::Closed) if *n==id);
    for (id, at) in [(1, None), (2, Some((115, 112))), (3, None)] {
        assert!(tab.host.inspect(id, I::Open { at }));
        tab.wait(|ev| matches!(ev,E::Inspector(n,W::Ready) if *n==id))?;
        thread::sleep(Duration::from_millis(650));
        if id == 3 {
            // The blocker and native inspector share the debugger. A new
            // main document must resume while the inspector remains open.
            tab.host.web(A::Reload { fresh: true });
            tab.address(&url, true)?;
            tab.title("Target visible")?;
        }
        if id == 2 {
            tab.host.freeze(true);
            assert!(!tab.host.inspect(91, I::Open { at: None }));
        } else {
            assert!(tab.host.inspect(id, I::Close));
        }
        tab.wait(close(id))?;
        if id == 2 {
            tab.host.freeze(false);
        }
        assert!(
            tab.seen.iter().all(|e| match e {
                E::Title { url: origin, title } => origin == &url && title == "Target visible",
                E::Open { .. }
                | E::Failure { .. }
                | E::Address { .. }
                | E::Edited
                | E::Refused
                | E::Filtering { blocked: 1.., .. } => false,
                _ => true,
            }),
            "{:#?}",
            tab.seen
        );
    }
    tab.host.web(A::Load(format!("{}/edit", site.origin)));
    tab.title("Unchanged")?;
    let mut private = Tab::open(&url)?;
    private.title("Target visible")?;
    assert!(!private.host.can_inspect());
    assert!(!private.host.inspect(1, I::Open { at: None }));
    Ok(())
}

#[test]
#[ignore = "Requires the CEF helper"]
fn chromium_docked_tools() -> Result<()> {
    use mellow_host::{InspectorCommand as I, InspectorEvent as W};
    let site = Site::new(String::new())?;
    let url = format!("{}/tools-focus", site.origin);
    let mut tab = Tab::new(mellow_host::browse_inspectable(
        env::var("MELLOW_CEF_OSR")?.into(),
        url.clone(),
        Size::new(900, 660),
        true,
    )?);
    tab.title("Viewport 660")?;
    tab.address(&url, true)?;
    let base = [0xd0, 0x70, 0x14, 0xff];
    tab.painted(base)?;
    assert!(tab.host.can_inspect());
    let ready = |id| move |ev: &E| matches!(ev,E::Inspector(n,W::Ready) if *n==id);
    let closed = |id| move |ev: &E| matches!(ev,E::Inspector(n,W::Closed) if *n==id);
    // The page above, and below it rows that the tools drew. The page has
    // one color there, and so has the dock before the tools have drawn.
    let docked = |top: usize| {
        move |f: &mellow_host::Frame| {
            let rows = f.pixels.as_chunks::<{ 900 * 4 }>().0;
            let below = rows.iter().skip(top + 2);
            let colors: std::collections::BTreeSet<&[u8; 4]> =
                below.flat_map(|row| row.as_chunks::<4>().0).collect();
            f.size == Size::new(900, 660)
                && rows[top - 2].ends_with(&base)
                && !f.pixels.ends_with(&base)
                && colors.len() > 12
        }
    };
    assert!(tab.host.inspect(1, I::Open { at: Some((91, 82)) }));
    tab.wait(ready(1))?;
    // The tools take their rows from the page, in the same frame.
    tab.title("Viewport 396")?;
    // The frontend draws the names of the page's elements in purple, once
    // it has read the document over its own session.
    let names = |f: &mellow_host::Frame| {
        let rows = f.pixels.as_chunks::<{ 900 * 4 }>().0.iter().skip(420);
        let tree = rows.flat_map(|row| row[..300 * 4].as_chunks::<4>().0);
        tree.filter(|[b, g, r, _]| *r > 110 && *g < 60 && *b > 100)
            .count()
    };
    tab.paint(|f| docked(396)(f) && names(f) > 40)?;
    // The second tab of the tools is their console.
    tab.click_at(173., 410., Button::Left);
    tab.wait(|ev| matches!(ev, E::Inspector(1, W::Focused(true))))?;
    tab.paint(|f| names(f) == 0)?;
    // The keyboard belongs to the tools now, and the clipboard to neither.
    // What the console runs reaches the page, and only through the tools.
    tab.click_at(300., 600., Button::Left);
    tab.host.web(A::Paste("never forward this query".into()));
    for c in "document.title=7".chars() {
        let code = match c {
            '.' => 190,
            '=' => 187,
            c => c.to_ascii_uppercase() as u16,
        };
        tab.type_key(code, 0, &c.to_string());
    }
    tab.type_key(13, 0, "\r");
    tab.title("7")?;
    tab.host.send(Input::Motion(470., 396.));
    tab.wait(|e| matches!(e, E::Cursor(mellow_host::Pointer::Vertical)))?;
    for down in [true, false] {
        tab.host.web(A::Click {
            button: Button::Left,
            down,
            count: 1,
            modifiers: 0,
        });
        if down {
            tab.host.send(Input::Motion(470., 450.));
        }
    }
    tab.title("Viewport 450")?;
    tab.paint(docked(450))?;
    tab.host
        .send(Input::Resize(Size::new(900, 660).scaled(1.5)));
    tab.paint(|f| f.size == Size::new(1350, 990) && !f.pixels.ends_with(&base))?;
    tab.host.send(Input::Resize(Size::new(900, 660)));
    tab.paint(docked(450))?;
    assert!(
        tab.seen.iter().all(|e| match e {
            E::Title { url: u, title } => u == &url && title.starts_with("Viewport "),
            E::Address { .. }
            | E::Failure { .. }
            | E::Refused
            | E::Edited
            | E::Open { .. }
            | E::Inspector(..) => false,
            _ => true,
        }),
        "{:#?}",
        tab.seen
    );
    // A click on the page gives it the keyboard back.
    tab.click_at(600., 300., Button::Left);
    tab.wait(|ev| matches!(ev, E::Inspector(1, W::Focused(false))))?;
    tab.type_key(b'S' as u16, 0, "s");
    tab.title("Page s")?;
    // Close with the frontend’s own toolbar button.
    tab.click_at(881., 463., Button::Left);
    tab.wait(closed(1))?;
    tab.painted(base)?;
    // They come back at the height they were dragged to.
    assert!(tab.host.inspect(2, I::Open { at: None }));
    tab.wait(ready(2))?;
    tab.paint(docked(450))?;
    // Old close messages cannot dismiss the new tools.
    tab.host.inspect(1, I::Close);
    tab.host.freeze(true);
    tab.wait(closed(2))?;
    tab.host.freeze(false);
    tab.painted(base)?;
    // A view too low for both keeps its page.
    assert!(tab.host.inspect(3, I::Open { at: None }));
    tab.wait(ready(3))?;
    tab.paint(docked(450))?;
    tab.host.send(Input::Resize(Size::new(900, 200)));
    tab.wait(closed(3))?;
    tab.paint(|f| f.size == Size::new(900, 200) && f.pixels.ends_with(&base))?;
    assert!(tab.host.inspect(4, I::Open { at: None }));
    tab.wait(|ev| matches!(ev, E::Inspector(4, W::Unavailable)))?;
    assert!(
        tab.seen.iter().all(|e| !matches!(
            e,
            E::Address { .. } | E::Failure { .. } | E::Refused | E::Edited | E::Open { .. }
        )),
        "{:#?}",
        tab.seen
    );
    let mut private = Tab::open(&url)?;
    private.title("Viewport 460")?;
    assert!(!private.host.can_inspect());
    assert!(!private.host.inspect(1, I::Open { at: None }));
    Ok(())
}

#[test]
#[ignore = "Requires a Gecko build with the Mellow chrome module"]
fn gecko_tools() -> Result<()> {
    use mellow_host::{InspectorCommand as I, InspectorEvent as W};
    let site = Site::new(String::new())?;
    let url = format!("{}/tools", site.origin);
    let mut tab = Tab::new(mellow_host::browse_gecko_inspectable(
        env::var("MELLOW_GECKO")?.into(),
        url.clone(),
        Size::new(900, 660),
    )?);
    tab.title("Viewport 660")?;
    tab.address(&url, true)?;
    let base = [0xd0, 0x70, 0x14, 0xff];
    tab.painted(base)?;
    assert!(tab.host.can_inspect());
    let ready = |id| move |ev: &E| matches!(ev,E::Inspector(n,W::Ready) if *n==id);
    let closed = |id| move |ev: &E| matches!(ev,E::Inspector(n,W::Closed) if *n==id);
    assert!(tab.host.inspect(1, I::Open { at: Some((91, 82)) }));
    tab.wait(ready(1))?;
    tab.title("Viewport 363")?;
    // The pinned Mozilla toolbox highlights the selected DOM node in
    // blue in the tree. Opening the console removes the tree entirely.
    let tree = |f: &mellow_host::Frame| {
        f.pixels
            .as_chunks::<{ 900 * 4 }>()
            .0
            .iter()
            .skip(424)
            .take(154)
            .flat_map(|row| row[..200 * 4].as_chunks::<4>().0)
            .filter(|[b, g, r, _]| *b > 205 && *g > 80 && *g < 145 && *r < 16)
            .count()
    };
    tab.paint(|f| tree(f) > 1200)?;
    tab.click_at(49., 407., Button::Left);
    tab.wait(|ev| matches!(ev, E::Inspector(1, W::Focused(true))))?;
    // A clear button appears beside the typed Inspector search query.
    let has_query = |f: &mellow_host::Frame| {
        f.pixels
            .as_chunks::<{ 900 * 4 }>()
            .0
            .iter()
            .skip(399)
            .take(17)
            .flat_map(|row| row[88 * 4..106 * 4].as_chunks::<4>().0)
            .filter(|[b, g, r, _]| *b < 119 && *g < 119 && *r < 119)
            .count()
            > 38
    };
    tab.host.web(A::Paste("never forward this query".into()));
    thread::sleep(Duration::from_millis(220));
    if let Some(frame) = tab.host.take_frame() {
        assert!(!has_query(&frame));
    }
    for c in "seabirds".chars() {
        for down in [true, false] {
            tab.host.web(A::Key {
                code: c.to_ascii_uppercase() as u16,
                text: c.to_string(),
                down,
                modifiers: 0,
            });
        }
    }
    tab.paint(has_query)?;
    tab.click_at(156., 380., Button::Left);
    tab.paint(|f| tree(f) == 0 && !f.pixels.ends_with(&base))?;
    tab.host.send(Input::Motion(470., 363.));
    tab.wait(|e| matches!(e, E::Cursor(mellow_host::Pointer::Vertical)))?;
    for down in [true, false] {
        tab.host.web(A::Click {
            button: Button::Left,
            down,
            count: 1,
            modifiers: 0,
        });
        if down {
            tab.host.send(Input::Motion(470., 410.));
        }
    }
    tab.title("Viewport 410")?;
    assert!(tab.host.inspect(1, I::Close));
    tab.wait(closed(1))?;
    tab.title("Viewport 660")?;
    tab.painted(base)?;
    assert!(tab.host.inspect(2, I::Open { at: None }));
    tab.wait(ready(2))?;
    tab.title("Viewport 363")?;
    tab.host
        .send(Input::Resize(Size::new(900, 660).scaled(1.5)));
    tab.paint(|f| f.size == Size::new(1350, 990) && !f.pixels.ends_with(&base))?;
    tab.host.send(Input::Resize(Size::new(900, 660)));
    tab.paint(|f| f.size == Size::new(900, 660) && tree(f) > 1200)?;
    // Old close messages cannot dismiss the new toolbox.
    tab.host.inspect(1, I::Close);
    tab.host.freeze(true);
    tab.wait(closed(2))?;
    tab.host.freeze(false);
    tab.title("Viewport 660")?;
    tab.painted(base)?;
    assert!(
        tab.seen.iter().all(|e| match e {
            E::Title { url: u, title } => u == &url && title.starts_with("Viewport "),
            E::Address { .. }
            | E::Failure { .. }
            | E::Refused
            | E::Edited
            | E::Open { .. }
            | E::Inspector(..) => false,
            _ => true,
        }),
        "{:#?}",
        tab.seen
    );
    tab.host.web(A::Load(format!("{}/edit", site.origin)));
    tab.title("Unchanged")?;
    Ok(())
}

#[test]
#[ignore = "Requires the CEF helper"]
fn browser_video_fullscreen() -> Result<()> {
    check_fullscreen(|p, url, size| p.chromium(env::var("MELLOW_CEF_OSR")?.into(), url, size, true))
}

#[test]
#[ignore = "Requires a Gecko build with the Mellow chrome module"]
fn gecko_video_fullscreen() -> Result<()> {
    check_fullscreen(|p, url, size| p.gecko(env::var("MELLOW_GECKO")?.into(), url, size))
}

fn check_fullscreen(
    open: impl FnOnce(&mut mellow_host::SiteData, String, Size) -> Result<Box<dyn Host>>,
) -> Result<()> {
    let a = Site::new(String::new())?;
    let url = format!("{}/cinema", a.origin);
    let bounds = Size::new(720, 460);
    let mut profile = mellow_host::SiteData::default();
    let host = open(&mut profile, url, bounds)?;
    let mut tab = Tab::new(host);
    tab.title("Player")?;
    tab.painted([0xd0, 0x70, 0x14, 0xff])?;
    for shell in [true, false] {
        tab.click(45.);
        tab.wait(|e| matches!(e, E::Fullscreen(true)))?;
        tab.title("Full screen")?;
        tab.host.send(Input::Resize(Size::new(970, 630)));
        tab.paint(|f| f.size.width() == 970)?;
        if shell {
            tab.host.web(A::ExitFullscreen);
        } else {
            tab.click(45.);
        }
        tab.wait(|e| matches!(e, E::Fullscreen(false)))?;
        tab.title("Windowed")?;
        tab.host.send(Input::Resize(bounds));
        tab.paint(|f| f.size.width() == 720 && f.pixels.ends_with(&[0xd0, 0x70, 0x14, 0xff]))?;
    }
    Ok(())
}

#[test]
#[ignore = "Requires a Gecko build with the Mellow chrome module"]
fn gecko_wheel() -> Result<()> {
    check_wheel(|p, url, size| p.gecko(env::var("MELLOW_GECKO")?.into(), url, size))
}
#[test]
#[ignore = "requires the Chromium helper"]
fn browser_wheel() -> Result<()> {
    check_wheel(|p, url, size| p.chromium(env::var("MELLOW_CEF_OSR")?.into(), url, size, true))
}

fn check_wheel(
    open: impl FnOnce(&mut mellow_host::SiteData, String, Size) -> Result<Box<dyn Host>>,
) -> Result<()> {
    let a = Site::new(String::new())?;
    let url = format!("{}/wheel", a.origin);
    let mut profile = mellow_host::SiteData::default();
    let host = open(&mut profile, url, Size::new(720, 460).scaled(1.5))?;
    let mut tab = Tab::new(host);
    tab.title("Trail")?;
    // WebKit can anti-alias the viewport's outside pixel at fractional scale.
    tab.paint(|f| f.pixels[128..132] == [0xd0, 0x70, 0x14, 0xff])?;
    for (x, dx, dy, title) in [
        (200., 0., 120., "Down"),
        (200., 0., -180., "Top"),
        (630., 0., 120., "Nested"),
        (630., 0., -180., "Reset"),
        (630., 120., 0., "Over"),
    ] {
        // A wheel transaction stays with its original target across notches.
        // Leave the document's transaction before targeting the nested panel.
        if title == "Nested" {
            thread::sleep(Duration::from_millis(1700));
        }
        tab.host.send(Input::Motion(x, 100.));
        thread::sleep(Duration::from_millis(70));
        tab.host.send(Input::Scroll(dx, dy));
        tab.title(title)?;
    }
    tab.host.web(A::Focus(true));
    tab.click_at(100., 250., Button::Left);
    tab.title("Field")?;
    tab.host.web(A::Text("Café".into()));
    tab.title("Typed")?;
    tab.paint(|f| f.pixels[128..132] == [0x6c, 0xab, 0x13, 0xff])?;
    Ok(())
}

#[test]
fn bare_test_binary_finds_the_shipped_rules() -> Result<()> {
    const CHILD: &str = "MELLOW_BARE_WEB_TEST";
    if env::var_os(CHILD).is_some() {
        support::seed();
        let (dir, library) = mellow_host::rules_paths(mellow_blocking::Target {
            flavor: mellow_blocking::Flavor::Chromium,
            mobile: false,
        })?;
        ensure!(
            library.is_file()
                && std::fs::read_dir(dir)?
                    .flatten()
                    .any(|e| e.path().extension().is_some_and(|s| s == "rules"))
        );
        return Ok(());
    }
    let dir = tempfile::tempdir()?;
    let binary = dir.path().join(format!("web{}", env::consts::EXE_SUFFIX));
    std::fs::copy(env::current_exe()?, &binary)?;
    let status = std::process::Command::new(binary)
        .env(CHILD, "1")
        .args(["--exact", "bare_test_binary_finds_the_shipped_rules"])
        .status()?;
    ensure!(status.success());
    Ok(())
}
