//! One native WebKit store per desktop partition. All Apple objects stay on
//! the AppKit thread, including the last reference after a Space is locked.
mod tab;
pub(super) use super::apple_cleanup::available;
use super::webkit::{
    cookies::Watch,
    rules::{SpaceRules, clean_up},
};
use anyhow::{Result, ensure};
use mellow_host::SiteData;
use mellow_model::Id;
use mellow_sites::{Lease, Store};
use mellow_surface::Overlay;
use objc2::rc::Retained;
use objc2_foundation::{MainThreadMarker, NSUUID};
use objc2_web_kit::WKWebsiteDataStore;
use std::{
    collections::BTreeMap,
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
    /// Ordinary Spaces share this storage. Each keeps its own rules. None is
    /// the only Space of an isolated or protected storage.
    rules: BTreeMap<Option<Id>, Rc<SpaceRules>>,
    keyed: bool,
}

pub struct Partition {
    _watch: Option<Watch>,
    pub data: Retained<WKWebsiteDataStore>,
    _lease: Option<Lease>,
}

impl Storage {
    pub fn saved(saved: Store) -> Self {
        clean_up();
        Self {
            helpers: SiteData::saved(saved.clone()),
            saved: Some(saved),
            ..Self::default()
        }
    }

    pub fn restricted(saved: Option<Store>) -> Self {
        clean_up();
        Self {
            helpers: SiteData::restricted(saved.clone()),
            saved,
            ..Self::default()
        }
    }

    /// See [`SiteData::for_comparison`].
    pub fn for_comparison(&mut self, protected: bool) -> Option<&mut Self> {
        if protected || self.helpers.is_restricted() {
            // Like the other engines, its panes start with the default rules.
            SpaceRules::lend_default();
            return None;
        }
        match self.rules(None) {
            Ok(rules) => rules.lend(),
            Err(_) => SpaceRules::lend_nothing(),
        }
        Some(self)
    }

    /// See [`SiteData::keyed`]. Ordinary Spaces share this storage, and every
    /// tab has to name its Space.
    pub fn keyed(saved: Option<Store>) -> Self {
        clean_up();
        Self {
            helpers: SiteData::keyed(saved.clone()),
            saved,
            keyed: true,
            ..Self::default()
        }
    }

    /// See [`SiteData::set_rules`]. The rules stay in memory here too. Only
    /// WebKit's own compile needs a folder, which no other Space uses.
    pub fn set_rules(&mut self, overlay: Overlay, filtering: Option<bool>) -> Result<u64> {
        let generation = self.helpers.set_rules(overlay.clone(), filtering)?;
        self.keep(None, overlay, filtering, generation);
        Ok(generation)
    }

    /// See [`SiteData::set_rules_for`]. A tab never gets another Space's rules.
    pub fn set_rules_for(
        &mut self,
        space: Id,
        overlay: Overlay,
        filtering: Option<bool>,
    ) -> Result<u64> {
        let generation = self
            .helpers
            .set_rules_for(space, overlay.clone(), filtering)?;
        self.keep(Some(space), overlay, filtering, generation);
        Ok(generation)
    }

    fn keep(&mut self, space: Option<Id>, overlay: Overlay, on: Option<bool>, generation: u64) {
        let rules = self.rules.entry(space).or_default();
        rules.set(overlay, on, generation);
    }

    /// See [`SiteData::drop_space`]. A tab that is still open keeps its
    /// document, but can't open another one.
    pub fn drop_space(&mut self, space: Id) {
        self.helpers.drop_space(space);
        if let Some(rules) = self.rules.remove(&Some(space)) {
            rules.retire();
        }
    }

    /// The linked comparison that opens next belongs to this Space. Call it
    /// after `for_comparison`. Without it a pane of a shared storage has no
    /// rules and opens nothing.
    pub fn lend_rules(&mut self, space: Id) {
        if let Ok(rules) = self.rules(Some(space)) {
            rules.lend();
        }
    }

    /// Compile WebKit's lists before a tab needs them. Call this from the
    /// window's normal poll, after its first frame. It returns at once.
    pub fn prepare_ahead(&self, mtm: MainThreadMarker) {
        if available()
            && let Some(rules) = self.rules.values().next()
        {
            rules.poll(mtm);
        }
    }

    fn rules(&mut self, space: Option<Id>) -> Result<Rc<SpaceRules>> {
        ensure!(
            self.keyed == space.is_some() && (!self.keyed || self.rules.contains_key(&space)),
            "This Space has no blocking rules."
        );
        Ok(self.rules.entry(space).or_default().clone())
    }

    pub fn in_use(&self) -> bool {
        self.native.is_some() || self.helpers.in_use()
    }

    pub fn retire(&mut self) -> SiteData {
        self.native = None;
        self.saved = None;
        // The rules of a Space go with it. Nothing else may keep them.
        SpaceRules::lend_nothing();
        self.rules.clear();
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
