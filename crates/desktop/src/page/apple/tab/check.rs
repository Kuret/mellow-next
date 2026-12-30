//! Exercise the real WebKit tab adapter without a personal browser profile.
//! Accept no URL, store ID or profile path. Only fresh stores that this
//! process allocated and verified absent may be erased.
use super::{
    Bounds, Host, MainThreadMarker, NonZeroU32, Pane, Pixels, RcBlock, Storage, Tab, WebAction,
    WebEvent,
};
use crate::engine_check::storage::Visit;
use anyhow::{Context, Result, ensure};
use gpui::{px, size};
use mellow_model::Id;
use mellow_probe::Probe;
use mellow_sites::Store;
use objc2::rc::autoreleasepool;
use objc2_app_kit::NSApplication;
use objc2_foundation::{NSArray, NSDate, NSRunLoop, NSString, NSUUID};
use objc2_web_kit::WKWebsiteDataStore;
use std::{
    cell::Cell,
    process::ExitCode,
    ptr::NonNull,
    rc::Rc,
    time::{Duration, Instant},
};

const LIMIT: Duration = Duration::from_secs(40);

pub fn check_webkit_tabs() -> ExitCode {
    match autoreleasepool(|_| run()) {
        Ok(()) => {
            println!("WebKit · Tab checks passed. Removed both test stores.");
            ExitCode::SUCCESS
        }
        Err(reason) => {
            eprintln!("WebKit · {reason}");
            ExitCode::FAILURE
        }
    }
}

fn run() -> Result<()> {
    let mtm = MainThreadMarker::new().context("WebKit requires the main thread.")?;
    ensure!(
        super::super::available(),
        "Run this check from the Mac app on macOS 14 or later."
    );
    let _app = NSApplication::sharedApplication(mtm);
    let directory = tempfile::tempdir()?;
    let ordinary = Store::reserve(directory.path(), Id::new_v4())?;
    let isolated = Store::reserve(directory.path(), Id::new_v4())?;
    ensure!(
        ordinary.id() != isolated.id()
            && !present(mtm, ordinary.id())?
            && !present(mtm, isolated.id())?,
        "Couldn’t reserve new WebKit test stores."
    );
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()?;
    let site = runtime.block_on(Probe::start())?;
    eprintln!("WebKit · Checking tabs in ordinary and isolated Spaces…");
    let result = autoreleasepool(|_| exercise(&site, &ordinary, &isolated));
    let removed = [erase(mtm, isolated), erase(mtm, ordinary)];
    for cleanup in removed {
        cleanup?;
    }
    result
}

fn pump() {
    autoreleasepool(|_| {
        NSRunLoop::currentRunLoop().runUntilDate(&NSDate::dateWithTimeIntervalSinceNow(0.01));
    })
}

fn present(mtm: MainThreadMarker, id: Id) -> Result<bool> {
    let name = NSUUID::from_bytes(*id.as_bytes());
    let state = Rc::new(Cell::new(None));
    let out = state.clone();
    let done = RcBlock::new(move |known: NonNull<NSArray<NSUUID>>| {
        // SAFETY: WebKit lends the array only for this main-thread reply.
        out.set(Some(unsafe { known.as_ref() }.containsObject(&name)));
    });
    // SAFETY: Called on macOS 14+ with only owned callback state.
    unsafe { WKWebsiteDataStore::fetchAllDataStoreIdentifiers(&done, mtm) };
    let start = Instant::now();
    loop {
        if let Some(value) = state.get() {
            return Ok(value);
        }
        ensure!(
            start.elapsed() < LIMIT,
            "WebKit didn’t list its site data stores."
        );
        pump();
    }
}

fn erase(mtm: MainThreadMarker, store: Store) -> Result<()> {
    let id = store.id();
    let job = std::thread::spawn(move || store.erase_with_apple_webkit(crate::page::remove_named));
    while !job.is_finished() {
        pump();
    }
    job.join()
        .map_err(|_| anyhow::anyhow!("WebKit cleanup stopped."))??;
    ensure!(
        !present(mtm, id)?,
        "WebKit kept a test store after clearing site data."
    );
    Ok(())
}

fn exercise(site: &Probe, ordinary: &Store, isolated: &Store) -> Result<()> {
    let mut regular = Storage::saved(ordinary.clone());
    let mut private = Storage::restricted(Some(isolated.clone()));
    let mut fresh = Storage::restricted(None);
    let mut first = Windowless::new(site, &mut regular, 0)?;
    first.wait(site, Visit::Fresh)?;
    let mut second = Windowless::new(site, &mut private, 1)?;
    second.wait(site, Visit::Fresh)?;
    Windowless::new(site, &mut regular, 0)?.wait(site, Visit::Sibling)?;
    Windowless::new(site, &mut private, 1)?.wait(site, Visit::Sibling)?;
    Windowless::new(site, &mut fresh, 2)?.wait(site, Visit::Fresh)?;
    Windowless::new(site, &mut fresh, 2)?.wait(site, Visit::Sibling)?;
    drop(fresh.retire());
    Windowless::new(site, &mut Storage::restricted(None), 2)?.wait(site, Visit::Fresh)?;
    for store in [ordinary, isolated] {
        let called = Cell::new(false);
        let busy = store.erase_with_apple_webkit(|_| {
            called.set(true);
            anyhow::bail!("Cleanup ran while a WebKit tab still held the store.")
        });
        ensure!(
            busy.is_err() && !called.get(),
            "An open tab lost its site data lease."
        );
    }
    first.host.web(WebAction::Reload { fresh: true });
    first.wait(site, Visit::Reloaded)?;
    second.history()?;
    first.refuse_downgrade()?;
    Ok(())
}

struct Windowless {
    tab: Tab,
    host: Box<dyn Host>,
    bounds: Bounds<Pixels>,
    id: Id,
    url: String,
}

impl Windowless {
    fn new(site: &Probe, storage: &mut Storage, slot: u8) -> Result<Self> {
        let bounds = Bounds::new(Default::default(), size(px(720.), px(460.)));
        let (id, url) = site.saved_storage(slot);
        let ordinary = slot == 0;
        let (tab, host) = Tab::open(storage, &url, bounds, ordinary)?;
        // SAFETY: Read the active view's copy of its preferences on the main thread.
        let enabled = unsafe {
            tab.view
                .configuration()
                .preferences()
                .isElementFullscreenEnabled()
        };
        ensure!(
            enabled == ordinary,
            "The full-screen setting doesn’t match this Space."
        );
        // Only the pane receives a new GPUI frame. Its child should follow
        // both directions of a resize before the first navigation.
        let pane = Pane::new(&tab.view);
        let original = pane.frame().size;
        let mut smaller = original;
        smaller.width -= 65.;
        smaller.height -= 37.;
        for size in [smaller, original] {
            pane.setFrameSize(size);
            ensure!(
                tab.view.frame().size == size,
                "The WebKit page didn’t follow the pane size."
            );
        }
        tab.view.removeFromSuperview();
        ensure!(
            host.uses_saved_site_data() == storage.generation().is_some(),
            "This tab opened the wrong kind of site data store."
        );
        Ok(Self {
            tab,
            host,
            bounds,
            id,
            url,
        })
    }

    fn step(&mut self, start: Instant) -> Result<Vec<WebEvent>> {
        ensure!(
            start.elapsed() < LIMIT,
            "WebKit didn’t finish the tab check."
        );
        pump();
        autoreleasepool(|_| self.tab.advance(self.bounds));
        if let Some(reason) = self.host.error() {
            anyhow::bail!(reason)
        }
        Ok(self.host.events())
    }

    fn wait(&mut self, site: &Probe, kind: Visit) -> Result<()> {
        let reload = matches!(kind, Visit::Reloaded);
        let (mut version, mut filtered, mut committed, mut loaded, mut pong) =
            (reload, reload, false, false, false);
        let start = Instant::now();
        loop {
            for event in self.step(start)? {
                match event {
                    WebEvent::Version(_) => version = true,
                    WebEvent::Protection { enabled: true, .. } => filtered = true,
                    WebEvent::Address {
                        url,
                        share: true,
                        same_document: false,
                    } if url == self.url => {
                        ensure!(filtered, "A WebKit tab loaded before its blocking rules.");
                        committed = true;
                    }
                    WebEvent::Loading { running: false, .. } if committed => {
                        loaded = true;
                        self.host.pulse(NonZeroU32::MIN, true);
                    }
                    WebEvent::Pulse(NonZeroU32::MIN) if loaded => pong = true,
                    WebEvent::Address { .. }
                    | WebEvent::Refused
                    | WebEvent::Edited
                    | WebEvent::Failure { .. } => {
                        anyhow::bail!("Unexpected event from the WebKit test page.")
                    }
                    _ => {}
                }
            }
            let counters = site.counters(self.id).context("Test page unavailable.")?;
            if kind.observed(counters).map_err(anyhow::Error::msg)?
                && version
                && loaded
                && pong
                && self.tab.painted()
            {
                return Ok(());
            }
        }
    }

    fn history(&mut self) -> Result<()> {
        // SAFETY: Only our own synthetic page can receive this fixed test
        // script. A script-generated input event must not mark a real edit.
        unsafe {
            self.tab.view.evaluateJavaScript_completionHandler(
                &NSString::from_str("document.dispatchEvent(new Event('input')); history.pushState({}, '', '#test'); document.title = 'Local tab check';"),
                None,
            );
        }
        let start = Instant::now();
        let target = format!("{}#test", self.url);
        let mut history = false;
        loop {
            for event in self.step(start)? {
                match event {
                    WebEvent::Address {
                        url,
                        same_document: true,
                        share: true,
                    } if url == target => history = true,
                    WebEvent::Title { url, title }
                        if history && url == target && title == "Local tab check" =>
                    {
                        return Ok(());
                    }
                    WebEvent::Edited | WebEvent::Address { .. } | WebEvent::Failure { .. } => {
                        anyhow::bail!("WebKit mishandled an in-page address change.")
                    }
                    _ => {}
                }
            }
        }
    }

    fn refuse_downgrade(&mut self) -> Result<()> {
        self.host
            .web(WebAction::Load("http://example.invalid/".into()));
        let events = self.step(Instant::now())?;
        ensure!(
            events.iter().any(|e| matches!(e, WebEvent::Refused)),
            "WebKit accepted an insecure address."
        );
        Ok(())
    }
}
