//! One native WebKit store per desktop partition. All Apple objects stay on
//! the AppKit thread, including the last reference after a Space is locked.
mod tab;
pub(super) use super::apple_cleanup::available;
use super::webkit::cookies::Watch;
use anyhow::{Result, ensure};
use mellow_host::SiteData;
use mellow_sites::{Lease, Store};
use objc2::rc::Retained;
use objc2_foundation::{MainThreadMarker, NSUUID};
use objc2_web_kit::WKWebsiteDataStore;
use std::{
    ops::{Deref, DerefMut},
    rc::Rc,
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
    _watch: Option<Watch>,
    pub data: Retained<WKWebsiteDataStore>,
    _lease: Option<Lease>,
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

    /// See [`SiteData::for_comparison`].
    pub fn for_comparison(&mut self, protected: bool) -> Option<&mut Self> {
        (!protected && !self.helpers.is_restricted()).then_some(self)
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
                "WebKit couldn’t open this Space’s site data."
            );
            Partition {
                _watch: Some(Watch::new(mtm, &data)),
                data,
                _lease: Some(lease),
            }
        } else {
            // SAFETY: The never-persistent store is new for each owner.
            let data = unsafe { WKWebsiteDataStore::nonPersistentDataStore(mtm) };
            ensure!(
                unsafe { !data.isPersistent() && data.identifier().is_none() },
                "WebKit couldn’t open temporary site data."
            );
            Partition {
                _watch: None,
                data,
                _lease: None,
            }
        };
        let shared = Rc::new(partition);
        self.native = Some(shared.clone());
        Ok(shared)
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
