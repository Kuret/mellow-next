//! A build without experimental tabs must still be able to finish an
//! earlier Clear site data operation. Only open a listed, retired store.
use anyhow::{Context, Result, ensure};
use block2::RcBlock;
use mellow_model::Id;
use objc2_foundation::{
    MainThreadMarker, NSArray, NSBundle, NSDate, NSError, NSOperationQueue, NSProcessInfo, NSUUID,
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

enum Removal {
    Purged,
    InUse,
    Removed,
    Unavailable,
}

/// The caller holds the exclusive filesystem lease on a worker thread.
/// Keep a failed generation in the encrypted cleanup queue. WebKit may
/// take a short time to release the last view and its network process.
pub fn remove_named(id: Id) -> Result<()> {
    ensure!(
        !id.is_nil() && MainThreadMarker::new().is_none(),
        "WebKit cleanup requires a background task."
    );
    // A network process can hold a recently closed store for ten seconds.
    let until = Instant::now() + Duration::from_secs(30);
    let mut purge = true;
    loop {
        let (send, receive) = sync_channel(1);
        let task = RcBlock::new(move || {
            if let Some(mtm) = MainThreadMarker::new()
                && available()
                && Instant::now() < until
            {
                remove(mtm, id, purge, until, send.clone());
            } else {
                let _ = send.try_send(Removal::Unavailable);
            }
        });
        // SAFETY: The queue copies the block. The callback owns its
        // sender and does not borrow anything from the worker stack.
        unsafe {
            NSOperationQueue::mainQueue().addOperationWithBlock(&task);
        }
        match receive
            .recv_timeout(until.saturating_duration_since(Instant::now()))
            .context("WebKit didn’t respond to the site data request.")?
        {
            Removal::Removed => return Ok(()),
            Removal::Purged => purge = false,
            Removal::InUse if Instant::now() < until => {
                std::thread::sleep(Duration::from_millis(300));
            }
            _ => anyhow::bail!("WebKit couldn’t clear the saved site data."),
        }
    }
}

fn remove(mtm: MainThreadMarker, id: Id, purge: bool, until: Instant, output: SyncSender<Removal>) {
    let name = NSUUID::from_bytes(*id.as_bytes());
    let list = RcBlock::new(move |known: NonNull<NSArray<NSUUID>>| {
        // SAFETY: The array is borrowed from WebKit solely for this callback.
        if !unsafe { known.as_ref() }.containsObject(&name) {
            let _ = output.try_send(Removal::Removed);
            return;
        }
        if Instant::now() >= until {
            return;
        }
        let sender = output.clone();
        if purge {
            // On macOS 27 removing the UUID alone can leave a persistent
            // cookie. Erase this generation first, then release the store.
            // Reopening it on retries would restart WebKit's in-use delay.
            let done = RcBlock::new(move || {
                let _ = sender.try_send(Removal::Purged);
            });
            // SAFETY: The identifier exists, belongs to this retired
            // generation and is protected by the caller's exclusive lease.
            unsafe {
                let store = WKWebsiteDataStore::dataStoreForIdentifier(&name, mtm);
                if !store.isPersistent() || store.identifier().as_ref() != Some(&name) {
                    let _ = output.try_send(Removal::Unavailable);
                    return;
                }
                let types = WKWebsiteDataStore::allWebsiteDataTypes(mtm);
                store.removeDataOfTypes_modifiedSince_completionHandler(
                    &types,
                    &NSDate::distantPast(),
                    &done,
                );
            }
            return;
        }
        let done = RcBlock::new(move |error: *mut NSError| {
            let _ = sender.try_send(if error.is_null() {
                Removal::Removed
            } else {
                Removal::InUse
            });
        });
        // SAFETY: The store has been released. Its UUID belongs
        // to the retired generation whose owner and exclusive lease matched.
        unsafe {
            WKWebsiteDataStore::removeDataStoreForIdentifier_completionHandler(&name, &done, mtm);
        }
    });
    list_stores(mtm, &list);
}
