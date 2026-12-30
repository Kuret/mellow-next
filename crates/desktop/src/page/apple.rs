//! One native WebKit store per desktop partition. All Apple objects stay on
//! the AppKit thread, including the last reference after a Space is locked.
mod tab;
use anyhow::{Context, Result, ensure};
use block2::RcBlock;
use mellow_host::SiteData;
use mellow_model::Id;
use mellow_sites::{Lease, Store};
use objc2::rc::Retained;
use objc2_foundation::{
    MainThreadMarker, NSArray, NSBundle, NSError, NSOperationQueue, NSProcessInfo, NSUUID,
};
use objc2_web_kit::WKWebsiteDataStore;
use std::{
    ops::{Deref, DerefMut},
    ptr::NonNull,
    rc::Rc,
    sync::mpsc::{SyncSender, sync_channel},
    time::{Duration, Instant},
};
pub(super) use tab::Tab;
pub use tab::check_webkit_tabs;

#[derive(Default)]
pub struct Storage {
    helpers: SiteData,
    saved: Option<Store>,
    native: Option<Rc<Partition>>,
}

pub struct Partition {
    pub data: Retained<WKWebsiteDataStore>,
    _lease: Option<Lease>,
}

pub(super) fn available() -> bool {
    NSProcessInfo::processInfo()
        .operatingSystemVersion()
        .majorVersion
        >= 14
        && NSBundle::mainBundle()
            .bundleIdentifier()
            .is_some_and(|id| id.to_string() == "app.mellownext")
}

impl Storage {
    pub fn saved(saved: Store) -> Self {
        Self {
            helpers: SiteData::saved(saved.clone()),
            saved: Some(saved),
            native: None,
        }
    }

    pub fn restricted(saved: Option<Store>) -> Self {
        Self {
            helpers: SiteData::restricted(saved.clone()),
            saved,
            native: None,
        }
    }

    pub fn in_use(&self) -> bool {
        self.native.is_some() || self.helpers.in_use()
    }

    pub fn retire(&mut self) -> SiteData {
        self.native = None;
        self.saved = None;
        self.helpers.retire()
    }

    pub fn webkit(&mut self, mtm: MainThreadMarker) -> Result<Rc<Partition>> {
        ensure!(
            available(),
            "WebKit tabs require the Mellow Next app on macOS 14 or later."
        );
        if let Some(partition) = &self.native {
            return Ok(partition.clone());
        }
        let partition = if let Some(store) = &self.saved {
            let lease = store.claim_apple_webkit()?;
            let name = NSUUID::from_bytes(*store.id().as_bytes());
            // SAFETY: macOS 14+, main thread, one checked local generation.
            let data = unsafe { WKWebsiteDataStore::dataStoreForIdentifier(&name, mtm) };
            ensure!(
                unsafe { data.isPersistent() && data.identifier().as_ref() == Some(&name) },
                "WebKit could not open this Space’s site data."
            );
            Partition {
                data,
                _lease: Some(lease),
            }
        } else {
            // SAFETY: The never-persistent store is new for each owner.
            let data = unsafe { WKWebsiteDataStore::nonPersistentDataStore(mtm) };
            ensure!(
                unsafe { !data.isPersistent() && data.identifier().is_none() },
                "WebKit could not open temporary site data."
            );
            Partition { data, _lease: None }
        };
        let shared = Rc::new(partition);
        self.native = Some(shared.clone());
        Ok(shared)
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
    // SAFETY: Called on the main queue on macOS 14 or newer.
    unsafe {
        WKWebsiteDataStore::fetchAllDataStoreIdentifiers(&list, mtm);
    }
}

impl Deref for Storage {
    type Target = SiteData;
    fn deref(&self) -> &Self::Target {
        &self.helpers
    }
}
impl DerefMut for Storage {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.helpers
    }
}
