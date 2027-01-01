//! Ordinary Spaces share one engine profile and its sign-ins, but each keeps
//! its own blocking rules. Pass both together, so that no page can open with
//! the rules of the Space that happens to be in front.
use super::Storage;
use anyhow::Result;
use mellow_host::SiteData;
use mellow_model::Id;

pub struct Profile<'a> {
    pub(super) storage: &'a mut Storage,
    pub(super) space: Option<Id>,
}

impl<'a> Profile<'a> {
    /// An isolated or protected Space has a profile to itself and needs no
    /// name. The shared profile refuses to open a page without one.
    pub fn new(storage: &'a mut Storage, space: Option<Id>) -> Self {
        Self { storage, space }
    }

    /// The profile that the panes of a linked comparison share with the tabs of
    /// this Space. None for a protected one, see `SiteData::for_comparison`.
    pub fn for_comparison(
        storage: &'a mut Storage,
        protected: bool,
        space: Option<Id>,
    ) -> Option<Self> {
        let storage = storage.for_comparison(protected)?;
        // A native WebKit pane takes its rules from here when it opens.
        #[cfg(all(target_os = "macos", feature = "mac-webkit-tabs"))]
        if let Some(space) = space {
            storage.lend_rules(space);
        }
        Some(Self::new(storage, space))
    }

    pub(super) fn reborrow(&mut self) -> Profile<'_> {
        Profile {
            storage: self.storage,
            space: self.space,
        }
    }

    pub(super) fn open<T>(self, open: impl FnOnce(&mut SiteData) -> Result<T>) -> Result<T> {
        match self.space {
            Some(space) => self.storage.in_space(space, open),
            None => open(self.storage),
        }
    }
}
