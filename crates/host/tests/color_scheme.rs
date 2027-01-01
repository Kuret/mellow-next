//! Pages follow the light or dark preference that the shell reports. Every
//! test starts real engines with disposable profiles and local pages.
use anyhow::{Result, bail, ensure};
use mellow_host::{
    ColorScheme::{self, Dark, Light},
    Host, SiteData, Size, WebAction, WebEvent, set_color_scheme,
};
use std::{
    env,
    io::{BufRead, BufReader, Write},
    net::TcpListener,
    path::PathBuf,
    sync::{Mutex, MutexGuard},
    thread,
    time::{Duration, Instant},
};

// The title counts change events in this one document, so a reload can
// never pass for a live update. The page paints only its default canvas.
const ADAPTIVE: &str = r#"<!doctype html><title>Loading</title>
<style>:root { color-scheme: light dark }</style><script>
  const dark = matchMedia("(prefers-color-scheme: dark)");
  let changes = 0;
  const show = () => { document.title = (dark.matches ? "dark " : "light ") + changes };
  dark.addEventListener("change", () => { changes++; show() });
  show();
</script>"#;

// The frame reports from another site, which can mean another renderer.
const FRAMED: &str = r#"<!doctype html><title>Loading</title><iframe></iframe><script>
  addEventListener("message", event => { document.title = "frame " + event.data });
  document.querySelector("iframe").src = location.href
    .replace("127.0.0.1", "localhost").replace("framed", "inner");
</script>"#;

const INNER: &str = r#"<!doctype html><script>
  const dark = matchMedia("(prefers-color-scheme: dark)");
  const show = () => parent.postMessage(dark.matches ? "dark" : "light", "*");
  dark.addEventListener("change", show);
  show();
</script>"#;

// No dark styles. An engine must not invent them.
const PLAIN: &str = "<!doctype html><title>Plain</title><p>Trail</p>";

fn site() -> Result<String> {
    let listener = TcpListener::bind(("127.0.0.1", 0))?;
    let origin = format!("http://{}", listener.local_addr()?);
    thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            thread::spawn(move || -> std::io::Result<()> {
                stream.set_read_timeout(Some(Duration::from_secs(2)))?;
                let mut reader = BufReader::new(&stream);
                let mut request = String::new();
                reader.read_line(&mut request)?;
                let mut header = String::new();
                while reader.read_line(&mut header)? > 2 {
                    header.clear();
                }
                let body = match request.split(' ').nth(1) {
                    Some("/plain") => PLAIN,
                    Some("/framed") => FRAMED,
                    Some("/inner") => INNER,
                    _ => ADAPTIVE,
                };
                write!(
                    &stream,
                    "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                )
            });
        }
    });
    Ok(origin)
}

/// The preference belongs to the whole process.
fn alone() -> MutexGuard<'static, ()> {
    static TURN: Mutex<()> = Mutex::new(());
    TURN.lock().unwrap_or_else(|e| e.into_inner())
}

struct Page {
    name: &'static str,
    host: Box<dyn Host>,
    title: String,
}

impl Page {
    fn new(name: &'static str, host: Box<dyn Host>) -> Self {
        Self {
            name,
            host,
            title: String::new(),
        }
    }

    fn poll(&mut self) -> Result<()> {
        for event in self.host.events() {
            if let WebEvent::Title { title, .. } = event {
                self.title = title;
            }
        }
        if let Some(error) = self.host.error() {
            bail!("{}: {error}", self.name);
        }
        Ok(())
    }

    fn wait_title(&mut self, expected: &str) -> Result<()> {
        let end = Instant::now() + Duration::from_secs(9);
        while self.title != expected {
            self.poll()?;
            ensure!(
                Instant::now() < end,
                "{}: expected “{expected}”, the page says “{}”",
                self.name,
                self.title
            );
            thread::sleep(Duration::from_millis(10));
        }
        Ok(())
    }

    /// Every engine picks its own shade for the default canvas.
    fn wait_canvas(&mut self, scheme: ColorScheme) -> Result<()> {
        let end = Instant::now() + Duration::from_secs(9);
        let mut last = None;
        loop {
            self.poll()?;
            if let Some(frame) = self.host.take_frame() {
                let [b, g, r, _] = *frame.pixels.last_chunk::<4>().unwrap();
                last = Some([r, g, b]);
                if match scheme {
                    Light => [r, g, b].iter().all(|c| *c >= 0xf0),
                    Dark => [r, g, b].iter().all(|c| *c <= 0x48),
                } {
                    return Ok(());
                }
            }
            ensure!(
                Instant::now() < end,
                "{}: expected a {scheme:?} canvas, last painted {last:02x?}",
                self.name
            );
            thread::sleep(Duration::from_millis(10));
        }
    }

    fn check(&mut self, scheme: ColorScheme, changes: u32) -> Result<()> {
        self.wait_title(&format!("{} {changes}", scheme.name()))?;
        self.wait_canvas(scheme)
    }
}

fn other(scheme: ColorScheme) -> ColorScheme {
    if scheme == Light { Dark } else { Light }
}

type Open<'a> = &'a mut dyn FnMut(String, Size) -> Result<Box<dyn Host>>;

/// A linked comparison pane or a Preview has a helper of its own.
fn follow_single(open: Open) -> Result<()> {
    let _turn = alone();
    let site = site()?;
    for first in [Light, Dark] {
        set_color_scheme(first);
        let mut page = Page::new("pane", open(format!("{site}/pane"), Size::new(480, 320))?);
        page.check(first, 0)?;
        set_color_scheme(other(first));
        page.check(other(first), 1)?;
        set_color_scheme(first);
        page.check(first, 2)?;
    }
    Ok(())
}

/// Tabs in one Space share a helper. `make` returns a fresh Space.
fn follow_tabs(
    open: impl Fn(&mut SiteData, String, Size) -> Result<Box<dyn Host>>,
    make: impl Fn() -> SiteData,
) -> Result<()> {
    let _turn = alone();
    let site = site()?;
    let size = Size::new(480, 320);
    for first in [Light, Dark] {
        let next = other(first);
        set_color_scheme(first);
        let mut space = make();
        let mut tab = |name, path| {
            Ok::<_, anyhow::Error>(Page::new(
                name,
                open(&mut space, format!("{site}/{path}"), size)?,
            ))
        };
        let mut front = tab("front", "front")?;
        front.check(first, 0)?;
        let mut background = tab("background", "background")?;
        background.check(first, 0)?;
        background.host.freeze(true);
        let mut plain = tab("plain", "plain")?;
        plain.wait_title("Plain")?;
        plain.wait_canvas(Light)?;
        let mut framed = tab("framed", "framed")?;
        framed.wait_title(&format!("frame {}", first.name()))?;

        set_color_scheme(next);
        front.check(next, 1)?;
        // A hidden document may wait for its first frame to run listeners.
        background.host.freeze(false);
        background.host.web(WebAction::Focus(true));
        background.check(next, 1)?;
        let mut late = tab("late", "late")?;
        late.check(next, 0)?;
        framed.wait_title(&format!("frame {}", next.name()))?;
        // A document on another site starts with the value set while this
        // helper was running, in the page itself and in a remote frame.
        front.host.web(WebAction::Load(
            format!("{site}/moved").replace("127.0.0.1", "localhost"),
        ));
        front.check(next, 0)?;
        late.host.web(WebAction::Load(format!("{site}/framed")));
        late.wait_title(&format!("frame {}", next.name()))?;
        // Repaint the page that has no dark styles before looking again.
        plain.host.freeze(true);
        plain.host.freeze(false);
        plain.wait_canvas(Light)?;
    }
    Ok(())
}

fn helper(name: &str) -> Result<PathBuf> {
    env::var_os(name)
        .map(PathBuf::from)
        .ok_or_else(|| anyhow::anyhow!("Set {name} to the built helper."))
}

#[test]
#[ignore = "Set MELLOW_CEF_OSR to the built helper"]
fn chromium_pane() -> Result<()> {
    follow_single(&mut |url, size| mellow_host::browse(helper("MELLOW_CEF_OSR")?, url, size, true))
}

#[test]
#[ignore = "Set MELLOW_CEF_OSR to the built helper"]
fn chromium_tabs() -> Result<()> {
    follow_tabs(
        |space, url, size| space.chromium(helper("MELLOW_CEF_OSR")?, url, size, true),
        SiteData::default,
    )
}

#[test]
#[ignore = "Set MELLOW_CEF_OSR to the built helper"]
fn chromium_protected_tabs() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let store = mellow_sites::Store::reserve(dir.path(), mellow_model::Id::new_v4())?;
    follow_tabs(
        |space, url, size| space.chromium(helper("MELLOW_CEF_OSR")?, url, size, true),
        || SiteData::restricted(Some(store.clone())),
    )
}

#[test]
#[cfg(any(target_os = "linux", all(windows, feature = "windows-ubo")))]
#[ignore = "Set MELLOW_CEF_UBO to the patched helper"]
fn chromium_ubo_pane() -> Result<()> {
    helper("MELLOW_CEF_UBO")?;
    follow_single(&mut mellow_host::compare_chromium_ubo)
}

#[test]
#[cfg(any(target_os = "linux", all(windows, feature = "windows-ubo")))]
#[ignore = "Set MELLOW_CEF_UBO to the patched helper"]
fn chromium_ubo_tabs() -> Result<()> {
    follow_tabs(
        |space, url, size| space.chromium_ubo(helper("MELLOW_CEF_UBO")?, url, size),
        SiteData::default,
    )
}

// Run these again with MELLOW_GECKO_WAYLAND=0 for the headless path that
// Windows uses, and with MELLOW_GECKO_COMPOSITOR=1 for the compositor build.
#[test]
#[ignore = "Set MELLOW_GECKO to the built helper"]
fn gecko_pane() -> Result<()> {
    follow_single(&mut |url, size| mellow_host::browse_gecko(helper("MELLOW_GECKO")?, url, size))
}

#[test]
#[ignore = "Set MELLOW_GECKO to the built helper"]
fn gecko_tabs() -> Result<()> {
    follow_tabs(
        |space, url, size| space.gecko(helper("MELLOW_GECKO")?, url, size),
        SiteData::default,
    )
}

#[test]
#[ignore = "Set MELLOW_GECKO to the built helper"]
fn gecko_protected_tabs() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let store = mellow_sites::Store::reserve(dir.path(), mellow_model::Id::new_v4())?;
    // The second round reopens this profile with the opposite preference.
    follow_tabs(
        |space, url, size| space.gecko(helper("MELLOW_GECKO")?, url, size),
        || SiteData::restricted(Some(store.clone())),
    )
}

#[test]
#[cfg(target_os = "linux")]
#[ignore = "Set MELLOW_WEBKIT to the built helper"]
fn webkit_pane() -> Result<()> {
    follow_single(&mut |url, size| mellow_host::browse_webkit(helper("MELLOW_WEBKIT")?, url, size))
}

#[test]
#[cfg(target_os = "linux")]
#[ignore = "Set MELLOW_WEBKIT to the built helper"]
fn webkit_tabs() -> Result<()> {
    follow_tabs(
        |space, url, size| space.webkit(helper("MELLOW_WEBKIT")?, url, size, true),
        SiteData::default,
    )
}

#[test]
#[cfg(all(feature = "windows-ladybird", any(windows, target_os = "linux")))]
#[ignore = "Set MELLOW_LADYBIRD_BROWSER to the built helper"]
fn ladybird_pane() -> Result<()> {
    follow_single(&mut |url, size| {
        mellow_host::browse_ladybird(&helper("MELLOW_LADYBIRD_BROWSER")?, &url, size)
    })
}

#[test]
#[cfg(all(feature = "windows-ladybird", any(windows, target_os = "linux")))]
#[ignore = "Set MELLOW_LADYBIRD_BROWSER to the built helper"]
fn ladybird_tabs() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let store = mellow_sites::Store::reserve(dir.path(), mellow_model::Id::new_v4())?;
    follow_tabs(
        |space, url, size| space.ladybird(helper("MELLOW_LADYBIRD_BROWSER")?, url, size),
        || SiteData::saved(store.clone()),
    )
}
