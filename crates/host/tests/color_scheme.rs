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
        // A Windows helper can need 12 seconds to start. See web.rs.
        let starting = cfg!(windows) && self.title.is_empty();
        let end = Instant::now() + Duration::from_secs(if starting { 21 } else { 9 });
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

/// Watch every frame from launch. The window shows each of them.
fn starts_dark(open: impl Fn(&mut SiteData, String, Size) -> Result<Box<dyn Host>>) -> Result<()> {
    let _turn = alone();
    let site = site()?;
    set_color_scheme(Dark);
    let mut space = SiteData::default();
    for name in ["first", "second"] {
        let started = Instant::now();
        let mut page = Page::new(
            name,
            open(&mut space, format!("{site}/{name}"), Size::new(480, 320))?,
        );
        let mut shades = Vec::new();
        let mut reported = None;
        // The first dark frame can be an empty window. Keep watching for a
        // while after the page's own script has run.
        while reported.is_none_or(|at: Instant| at.elapsed() < Duration::from_millis(800)) {
            page.poll()?;
            if reported.is_none() && page.title == "dark 0" {
                reported = Some(Instant::now());
            }
            if let Some(frame) = page.host.take_frame() {
                shades.push((started.elapsed().as_millis(), frame.pixels[0]));
            }
            ensure!(
                started.elapsed() < Duration::from_secs(25),
                "{name}: no dark page, the title is “{}”",
                page.title
            );
            thread::sleep(Duration::from_millis(1));
        }
        eprintln!("{name} {shades:02x?}");
        ensure!(
            page.title == "dark 0" && !shades.is_empty(),
            "{}",
            page.title
        );
        ensure!(
            shades.iter().all(|(_, shade)| *shade <= 0x48),
            "The {name} page flashed light: {shades:02x?}"
        );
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

/// A pane that follows the scheme has two observers on its DevTools messages.
/// Chromium aborts if one of them sends while it is being told something.
#[test]
#[ignore = "Set MELLOW_CEF_UBO to the patched helper"]
fn chromium_ubo_linked_pane() -> Result<()> {
    helper("MELLOW_CEF_UBO")?;
    follow_tabs(
        |space, url, size| space.compare("Chromium", url, size),
        SiteData::default,
    )
}

#[test]
#[ignore = "requires Chromium and Gecko"]
fn linked_panes() -> Result<()> {
    for engine in ["Chromium", "Gecko"] {
        follow_tabs(
            |space, url, size| space.compare(engine, url, size),
            SiteData::default,
        )?;
    }
    Ok(())
}

#[test]
#[ignore = "Set MELLOW_CEF_OSR to the built helper"]
fn chromium_protected_tabs() -> Result<()> {
    let chromium = mellow_host::chromium()
        .ok_or_else(|| anyhow::anyhow!("Set MELLOW_CEF_UBO or MELLOW_CEF_OSR."))?;
    let dir = tempfile::tempdir()?;
    let store = mellow_sites::Store::reserve(dir.path(), mellow_model::Id::new_v4())?;
    follow_tabs(
        |space, url, size| space.open_chromium(&chromium, url, size),
        || SiteData::restricted(Some(store.clone())),
    )
}

#[test]
#[ignore = "Set MELLOW_CEF_UBO to the patched helper"]
fn chromium_ubo_pane() -> Result<()> {
    helper("MELLOW_CEF_UBO")?;
    follow_single(&mut |url, size| mellow_host::compare_chromium(url, size, false))
}

#[test]
#[ignore = "Set MELLOW_CEF_UBO to the patched helper"]
fn chromium_ubo_tabs() -> Result<()> {
    follow_tabs(
        |space, url, size| space.chromium_ubo(helper("MELLOW_CEF_UBO")?, url, size),
        SiteData::default,
    )
}

#[test]
#[ignore = "Set MELLOW_CEF_UBO to the patched helper"]
fn chromium_ubo_protected_tabs() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let store = mellow_sites::Store::reserve(dir.path(), mellow_model::Id::new_v4())?;
    // With saved site data uBlock Origin runs. Without, the page stays in
    // memory and uses the built-in blocker.
    for saved in [Some(store), None] {
        follow_tabs(
            |space, url, size| {
                let host = space.chromium_ubo(helper("MELLOW_CEF_UBO")?, url, size)?;
                assert_eq!(host.has_ublock(), saved.is_some());
                Ok(host)
            },
            || SiteData::restricted(saved.clone()),
        )?;
    }
    Ok(())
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

#[test]
#[ignore = "Set MELLOW_CEF_UBO to the patched helper"]
fn chromium_ubo_starts_dark() -> Result<()> {
    starts_dark(|space, url, size| space.chromium_ubo(helper("MELLOW_CEF_UBO")?, url, size))
}

#[test]
#[ignore = "Set MELLOW_CEF_OSR to the built helper"]
fn chromium_starts_dark() -> Result<()> {
    starts_dark(|space, url, size| space.chromium(helper("MELLOW_CEF_OSR")?, url, size, true))
}

#[test]
#[ignore = "Set MELLOW_GECKO to the built helper"]
fn gecko_starts_dark() -> Result<()> {
    starts_dark(|space, url, size| space.gecko(helper("MELLOW_GECKO")?, url, size))
}

#[test]
#[cfg(target_os = "linux")]
#[ignore = "Set MELLOW_WEBKIT to the built helper"]
fn webkit_starts_dark() -> Result<()> {
    starts_dark(|space, url, size| space.webkit(helper("MELLOW_WEBKIT")?, url, size, true))
}

#[test]
#[cfg(all(feature = "windows-ladybird", any(windows, target_os = "linux")))]
#[ignore = "Set MELLOW_LADYBIRD_BROWSER to the built helper"]
fn ladybird_starts_dark() -> Result<()> {
    starts_dark(|space, url, size| space.ladybird(helper("MELLOW_LADYBIRD_BROWSER")?, url, size))
}

// The developer tools attach a second client to the page, with media
// settings of its own. They need a real display.
#[test]
#[cfg(target_os = "linux")]
#[ignore = "Set MELLOW_CEF_OSR and run on a private Wayland display"]
fn chromium_tools_keep_the_live_value() -> Result<()> {
    use mellow_host::{InspectorCommand, InspectorEvent};
    let _turn = alone();
    let site = site()?;
    set_color_scheme(Light);
    let mut space = SiteData::default();
    let host = space.chromium(
        helper("MELLOW_CEF_OSR")?,
        format!("{site}/tools"),
        Size::new(480, 320),
        true,
    )?;
    ensure!(
        host.can_inspect(),
        "Set WAYLAND_DISPLAY to a private display."
    );
    let mut page = Page::new("tools", host);
    page.check(Light, 0)?;
    set_color_scheme(Dark);
    page.check(Dark, 1)?;
    ensure!(page.host.inspect(1, InspectorCommand::Open { at: None }));
    let end = Instant::now() + Duration::from_secs(9);
    let mut events = Vec::new();
    while !events
        .iter()
        .any(|e| matches!(e, WebEvent::Inspector(1, InspectorEvent::Ready)))
    {
        ensure!(Instant::now() < end, "No developer tools. {events:?}");
        for event in page.host.events() {
            if let WebEvent::Title { title, .. } = &event {
                page.title.clone_from(title);
            }
            events.push(event);
        }
        thread::sleep(Duration::from_millis(10));
    }
    // The frontend clears media settings a little after its window opens,
    // and again when it closes. The page may notice, but must recover.
    for close in [false, true] {
        if close {
            ensure!(page.host.inspect(1, InspectorCommand::Close));
        }
        thread::sleep(Duration::from_secs(3));
        page.poll()?;
        ensure!(
            page.title.starts_with("dark "),
            "The tools left the page at {}",
            page.title
        );
        page.host.freeze(true);
        page.host.freeze(false);
        page.wait_canvas(Dark)?;
    }
    Ok(())
}
