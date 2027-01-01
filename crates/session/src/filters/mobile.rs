//! The phone apps fail closed until the blocker can prepare a policy.
use super::{FilterPreview, GeckoRules, MobileDocument, MobileVerdict, RuleFile};
use crate::{LabError, Session};
use std::sync::Arc;

/// Policies per Space. Kept in the session, so locking it drops them.
#[derive(Default)]
pub(crate) struct PageRules;

/// The blocker for the apps. `data` and `shipped` are app folders.
#[derive(uniffi::Object)]
pub struct MobileFilters {
    _private: (),
}

#[uniffi::export]
impl MobileFilters {
    /// Open the shared list store for the platform. This does not authorize requests.
    #[uniffi::constructor]
    pub fn open(
        session: Arc<Session>,
        data: String,
        shipped: String,
        ios: bool,
    ) -> Result<Arc<Self>, LabError> {
        let _ = (session, data, shipped, ios);
        Err(LabError::Filters)
    }

    /// Call off the main thread. True means pages may load.
    pub fn prepare(&self, space: String) -> bool {
        let _ = space;
        false
    }

    /// `kind` is a Kind name in lower case.
    pub fn check(
        &self,
        space: String,
        url: String,
        source: String,
        top: String,
        kind: String,
        method: String,
    ) -> MobileVerdict {
        let _ = (space, url, source, top, method);
        if kind == "document" {
            MobileVerdict::Stop
        } else {
            MobileVerdict::Block
        }
    }

    /// Return scripts for the current document and top-level site.
    pub fn document(&self, space: String, url: String, top: String) -> MobileDocument {
        let _ = (space, url, top);
        MobileDocument {
            main_script: String::new(),
            isolated_script: String::new(),
            generic: false,
        }
    }

    /// Resolve generic selectors for observed names in this document.
    pub fn selectors(
        &self,
        space: String,
        url: String,
        classes: Vec<String>,
        ids: Vec<String>,
    ) -> Vec<String> {
        let _ = (space, url, classes, ids);
        Vec::new()
    }

    /// Resolve the top-level site switch for this Space.
    pub fn active(&self, space: String, top: String) -> bool {
        let _ = (space, top);
        true
    }

    /// Return the current immutable base and a private in-memory overlay for GeckoView.
    pub fn gecko_rules(&self, space: String) -> Result<GeckoRules, LabError> {
        let _ = space;
        Err(LabError::Filters)
    }

    /// JSON files for WKContentRuleListStore. Private rules stay outside the shared folder.
    pub fn webkit_files(&self, space: String) -> Result<Vec<RuleFile>, LabError> {
        let _ = space;
        Err(LabError::Filters)
    }

    /// Request a refresh. Explicit updates can override metering.
    pub fn update(&self, force: bool) {
        let _ = force;
    }

    /// Report connectivity and metering changes to the shared manager.
    pub fn network(&self, metered: bool, online: bool) {
        let _ = (metered, online);
    }

    /// Blocks. Call off the main thread.
    pub fn preview(&self, url: String, trusted: bool) -> Result<FilterPreview, LabError> {
        let _ = (url, trusted);
        Err(LabError::Filters)
    }
}
