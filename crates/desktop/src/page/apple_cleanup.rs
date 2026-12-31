//! A build without experimental tabs must still be able to finish an
//! earlier Clear site data operation. Never open a named store to inspect it.
use anyhow::{Context, Result, ensure};
use block2::RcBlock;
use mellow_model::Id;
use objc2_foundation::{
    MainThreadMarker, NSArray, NSBundle, NSError, NSOperationQueue, NSProcessInfo, NSUUID,
};
use objc2_web_kit::WKWebsiteDataStore;
use std::{
    ptr::NonNull,
    sync::{
        Once,
        mpsc::{SyncSender, sync_channel},
    },
    time::{Duration, Instant},
};

pub(super) fn available() -> bool {
    NSProcessInfo::processInfo()
        .operatingSystemVersion()
        .majorVersion
        >= 14
        && NSBundle::mainBundle()
            .bundleIdentifier()
            .is_some_and(|id| id.to_string() == "app.mellownext")
}

/// Listing stores can be the first WebKit call after a restart. On macOS
/// 27.2 that call dispatches its reply to an uninitialized WebKit run loop.
/// Initialize WebKit on the main thread without touching any saved data.
pub(super) fn list_stores(
    mtm: MainThreadMarker,
    done: &block2::DynBlock<dyn Fn(NonNull<NSArray<NSUUID>>)>,
) {
    static START: Once = Once::new();
    START.call_once(|| {
        // SAFETY: A memory-only store is valid on the app's main thread.
        drop(unsafe { WKWebsiteDataStore::nonPersistentDataStore(mtm) });
    });
    // SAFETY: The caller runs on macOS 14+ and WebKit copies the block.
    unsafe { WKWebsiteDataStore::fetchAllDataStoreIdentifiers(done, mtm) };
}

/// The caller holds the exclusive filesystem lease on a worker thread.
/// Keep a failed generation in the encrypted cleanup queue. WebKit may
/// take a short time to release the last view and its network process.
pub fn remove_named(id: Id) -> Result<()> {
    ensure!(
        !id.is_nil() && MainThreadMarker::new().is_none(),
        "WebKit cleanup requires a background task."
    );
    let until = Instant::now() + Duration::from_secs(8);
    loop {
        let (send, receive) = sync_channel(1);
        let task = RcBlock::new(move || {
            if let Some(mtm) = MainThreadMarker::new()
                && available()
                && Instant::now() < until
            {
                remove(mtm, id, until, send.clone());
            } else {
                let _ = send.try_send(false);
            }
        });
        // SAFETY: The queue copies the block. The callback owns its
        // sender and does not borrow anything from the worker stack.
        unsafe {
            NSOperationQueue::mainQueue().addOperationWithBlock(&task);
        }
        if receive
            .recv_timeout(until.saturating_duration_since(Instant::now()))
            .context("WebKit didn’t respond to the site data request.")?
        {
            return Ok(());
        }
        ensure!(
            Instant::now() < until,
            "WebKit couldn’t clear the saved site data."
        );
        std::thread::sleep(Duration::from_millis(150));
    }
}

fn remove(mtm: MainThreadMarker, id: Id, until: Instant, output: SyncSender<bool>) {
    let name = NSUUID::from_bytes(*id.as_bytes());
    let list = RcBlock::new(move |known: NonNull<NSArray<NSUUID>>| {
        // SAFETY: The array is borrowed from WebKit solely for this callback.
        if !unsafe { known.as_ref() }.containsObject(&name) {
            let _ = output.try_send(true);
            return;
        }
        if Instant::now() >= until {
            return;
        }
        let sender = output.clone();
        let done = RcBlock::new(move |error: *mut NSError| {
            let _ = sender.try_send(error.is_null());
        });
        // SAFETY: No store is created on the cleanup path. The UUID belongs
        // to the retired generation whose owner and exclusive lease matched.
        unsafe {
            WKWebsiteDataStore::removeDataStoreForIdentifier_completionHandler(&name, &done, mtm);
        }
    });
    list_stores(mtm, &list);
}
