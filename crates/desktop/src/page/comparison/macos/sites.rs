//! Standalone WebKit diagnostics on macOS 14+. This branch cannot open a
//! browser profile or accept a URL. Only the parent erases stores, using the
//! fresh names it chose and checked before it started the worker.
use super::{
    MainThreadMarker, NSProcessInfo, NSRect, RcBlock, Retained, WKWebView, WKWebViewConfiguration,
    WKWebsiteDataStore, navigation::Network,
};
use crate::engine_check::{restart::Check, storage::Visit};
use crate::page::webkit::cookies::{Watch, finish_cookie_writes};
use mellow_probe::Probe;
use objc2::{MainThreadOnly, rc::autoreleasepool};
use objc2_app_kit::NSApplication;
use objc2_foundation::{NSArray, NSDate, NSRunLoop, NSUUID};
use std::{
    cell::Cell,
    process::{Command, ExitCode},
    ptr::NonNull,
    rc::Rc,
    time::{Duration, Instant},
};

type Result<T> = std::result::Result<T, &'static str>;
type Store = Retained<WKWebsiteDataStore>;
const TIMEOUT: Duration = Duration::from_secs(35);

pub fn check_webkit_sites() -> ExitCode {
    match autoreleasepool(|_| run()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(reason) => {
            eprintln!("WebKit · {reason}");
            ExitCode::FAILURE
        }
    }
}

fn run() -> Result<()> {
    let mtm = MainThreadMarker::new().ok_or("WebKit requires the main thread.")?;
    if NSProcessInfo::processInfo()
        .operatingSystemVersion()
        .majorVersion
        < 14
    {
        return Err("WebKit site data checks require macOS 14 or later.");
    }
    let _app = NSApplication::sharedApplication(mtm);
    if let Some(worker) = Check::worker()? {
        let stores = Stores::unused(worker, mtm)?;
        return worker_run(&stores, worker.port);
    }

    let check = Check::fresh().map_err(|_| "Couldn’t reserve a local port.")?;
    let stores = Stores::unused(check, mtm)?;
    let mut command = Command::new(
        std::env::current_exe().map_err(|_| "Can’t find the Mellow Next executable.")?,
    );
    command.arg("--check-webkit-sites");
    eprintln!("WebKit · Checking ordinary and isolated Spaces, new tabs, reloads and Preview…");
    let result = check
        .launch(command, Duration::from_secs(180), pump)
        .map_err(|_| "WebKit failed the first round of site data checks.")
        .and_then(|_| {
            eprintln!("WebKit · Reopening the stores after a restart…");
            autoreleasepool(|_| reopen(&stores, check.port))
        });
    // Attempt cleanup after any failure, including a crashed first process.
    // Wait until every view, store and autoreleased reference has gone.
    let cleanup = stores.cleanup();
    if cleanup.is_err()
        && let Err(failure) = result
    {
        eprintln!("WebKit · {failure}");
    }
    cleanup?;
    result?;
    println!("WebKit · Site data checks passed. Removed all three test stores.");
    Ok(())
}

fn pump() {
    autoreleasepool(|_| {
        NSRunLoop::currentRunLoop().runUntilDate(&NSDate::dateWithTimeIntervalSinceNow(0.01));
    })
}

fn reply<T: Copy>(answer: &Cell<Option<T>>) -> Result<T> {
    let start = Instant::now();
    loop {
        if let Some(value) = answer.get() {
            return Ok(value);
        }
        if start.elapsed() >= TIMEOUT {
            return Err("WebKit didn’t respond to the site data request.");
        }
        pump();
    }
}

struct Stores {
    mtm: MainThreadMarker,
    names: [Retained<NSUUID>; 3],
}

impl Stores {
    fn unused(check: Check, mtm: MainThreadMarker) -> Result<Self> {
        let stores = Self {
            mtm,
            names: check.names().map(|id| NSUUID::from_bytes(*id.as_bytes())),
        };
        stores.expect([false; 3])?;
        Ok(stores)
    }

    fn present(&self) -> Result<[bool; 3]> {
        let answer = Rc::new(Cell::new(None));
        let send = answer.clone();
        let names = self.names.clone();
        let done = RcBlock::new(move |all: NonNull<NSArray<NSUUID>>| {
            // SAFETY: WebKit lends this array for the duration of its
            // main-thread completion handler. Only retain membership bits.
            let all = unsafe { all.as_ref() };
            send.set(Some(names.each_ref().map(|id| all.containsObject(id))));
        });
        crate::page::apple_cleanup::list_stores(self.mtm, &done);
        reply(&answer)
    }

    fn expect(&self, expected: [bool; 3]) -> Result<()> {
        if self.present()? != expected {
            return Err("WebKit returned an unexpected set of test stores.");
        }
        Ok(())
    }

    fn open(&self, index: usize) -> Result<Store> {
        let name = &self.names[index];
        // SAFETY: Only our nonzero, reserved test identifiers reach this call.
        unsafe {
            let store = WKWebsiteDataStore::dataStoreForIdentifier(name, self.mtm);
            if !store.isPersistent() || store.identifier().as_ref() != Some(name) {
                return Err("WebKit opened the wrong test store.");
            }
            Ok(store)
        }
    }

    fn remove(&self, index: usize) -> Result<()> {
        // Exercise the same purge and release sequence as Clear site data.
        // Only the parent's fresh, reserved test identifiers can reach here.
        let id = mellow_model::Id::from_bytes(self.names[index].as_bytes());
        let job = std::thread::spawn(move || crate::page::remove_named(id));
        while !job.is_finished() {
            pump();
        }
        job.join()
            .ok()
            .and_then(|result| result.ok())
            .ok_or("WebKit couldn’t remove a test store.")
    }

    fn cleanup(&self) -> Result<()> {
        let mut removed = Ok(());
        for (index, present) in self.present()?.into_iter().enumerate() {
            if present {
                removed = removed.and(self.remove(index));
            }
        }
        removed?;
        self.expect([false; 3])
    }
}
fn worker_run(stores: &Stores, port: u16) -> Result<()> {
    let (_runtime, site) = serve(port)?;
    autoreleasepool(|_| -> Result<()> {
        let saved = [stores.open(0)?, stores.open(1)?, stores.open(2)?];
        let _watches = saved.each_ref().map(|store| Watch::new(stores.mtm, store));
        for (i, store) in saved.iter().enumerate() {
            visit(stores.mtm, &site, store, i as u8, Visit::Fresh, i == 0)?;
        }
        // Opening and dismissing Preview twice must leave both a blank
        // new Preview and all three existing site sessions intact.
        for _ in 0..2 {
            autoreleasepool(|_| {
                // SAFETY: Create this Preview's store on the main thread.
                let store = unsafe { WKWebsiteDataStore::nonPersistentDataStore(stores.mtm) };
                if unsafe { store.isPersistent() || store.identifier().is_some() } {
                    return Err("WebKit gave Preview a saved store.");
                }
                visit(stores.mtm, &site, &store, 3, Visit::Fresh, false)
            })?;
        }
        for (i, store) in saved.iter().enumerate() {
            visit(stores.mtm, &site, store, i as u8, Visit::Sibling, false)?;
        }
        Ok(())
    })?;
    stores.expect([true; 3])?;
    if !finish_cookie_writes() {
        return Err("WebKit sent no cookie change notification.");
    }
    Ok(())
}

fn reopen(stores: &Stores, port: u16) -> Result<()> {
    let (_runtime, site) = serve(port)?;
    stores.expect([true; 3])?;
    let ordinary = stores.open(0)?;
    let other = stores.open(2)?;
    let open =
        |store: &WKWebsiteDataStore, slot, kind| visit(stores.mtm, &site, store, slot, kind, false);
    open(&ordinary, 0, Visit::Reopened)?;
    autoreleasepool(|_| open(&*stores.open(1)?, 1, Visit::Reopened))?;
    open(&other, 2, Visit::Reopened)?;
    eprintln!("WebKit · Clearing one isolated Space…");
    stores.remove(1)?;
    stores.expect([true, false, true])?;
    // Reuse the identifier. A different one would not detect failed erasure.
    open(&*stores.open(1)?, 1, Visit::Fresh)?;
    open(&other, 2, Visit::Sibling)?;
    open(&ordinary, 0, Visit::Sibling)?;
    stores.expect([true; 3])
}

fn serve(port: u16) -> Result<(tokio::runtime::Runtime, Probe)> {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .map_err(|_| "Couldn’t start the local test server.")?;
    let site = runtime
        .block_on(Probe::start_at(port))
        .map_err(|_| "Couldn’t open the local test port.")?;
    Ok((runtime, site))
}

fn visit(
    mtm: MainThreadMarker,
    site: &Probe,
    store: &WKWebsiteDataStore,
    slot: u8,
    kind: Visit,
    reload: bool,
) -> Result<()> {
    autoreleasepool(|_| {
        let (id, address) = site.saved_storage(slot);
        // SAFETY: Configure the selected test store before constructing the
        // main-thread view. The default store is never used for navigation.
        let config = unsafe {
            let config = WKWebViewConfiguration::new(mtm);
            config.setWebsiteDataStore(store);
            config
        };
        let mut network = Network::prepare(&config, &address, mtm)
            .ok_or("Couldn’t set up the WebKit test page.")?;
        let view = unsafe {
            let view = WKWebView::initWithFrame_configuration(
                WKWebView::alloc(mtm),
                NSRect::new(
                    objc2_foundation::NSPoint::ZERO,
                    objc2_foundation::NSSize::new(720., 460.),
                ),
                &config,
            );
            if !std::ptr::eq(&*view.configuration().websiteDataStore(), store) {
                return Err("The WebKit view used a different test store.");
            }
            view
        };
        network.bind(&view);
        let mut observe = |expected: Visit| {
            let start = Instant::now();
            loop {
                network
                    .advance(&view)
                    .map_err(|_| "WebKit couldn’t load the test page.")?;
                if network.refused() {
                    return Err("WebKit refused the test page.");
                }
                let counters = site.counters(id).ok_or("Test page unavailable.")?;
                // A failed read has already overwritten the test data. Report
                // the first observation without retrying or logging any values.
                let observed = expected.observed(counters).inspect_err(|_| {
                    eprintln!(
                        "WebKit · slot={slot} visit={expected:?} page={} control={} ready={} \
                         stored={} fresh={} restored={} reused_tab={} reused_session={} leaks={} {}",
                        counters.page,
                        counters.control,
                        counters.ready,
                        counters.stored,
                        counters.fresh,
                        counters.restored,
                        counters.reused_tab,
                        counters.reused_session,
                        counters.leaks,
                        counters.storage_details(),
                    );
                })?;
                if observed && network.ready() {
                    if network.committed(&view).as_deref() != Some(&address) {
                        return Err("The test page changed address.");
                    }
                    return Ok(());
                }
                if start.elapsed() >= TIMEOUT {
                    return Err(expected.timeout(counters, None));
                }
                pump();
            }
        };
        let result = observe(kind).and_then(|_| {
            if reload {
                // SAFETY: The first load completed in this same view.
                unsafe { view.reloadFromOrigin() }.ok_or("Couldn’t reload the test page.")?;
                observe(Visit::Reloaded)?;
            }
            Ok(())
        });
        network.close();
        // SAFETY: Disconnect before releasing the view and its delegate.
        unsafe {
            view.setNavigationDelegate(None);
            view.setUIDelegate(None);
            view.stopLoading();
        }
        result
    })
}
