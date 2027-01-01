//! WP3 implements these interfaces. Until a policy can be prepared, all
//! settings operations fail and mobile callers must withhold navigation.
use crate::{LabError, Session};
use mellow_address::filtering::Overlay;
use mellow_filters::Selection;
use std::sync::Arc;

/// One row of the catalogue or of the owner's own lists.
#[derive(Clone, Debug, uniffi::Record)]
pub struct FilterList {
    pub id: String,
    /// `Custom` for the owner's own lists, otherwise the name of a Group.
    pub group: String,
    pub name: String,
    pub url: String,
    pub home: String,
    pub on: bool,
    pub trusted: bool,
    pub rules: u32,
    pub updated: Option<i64>,
    pub updating: bool,
    /// Text for the owner.
    pub error: Option<String>,
}

/// A site switch belonging to this Space or inherited from the ordinary stream.
#[derive(Clone, Debug, uniffi::Record)]
pub struct FilterSite {
    pub host: String,
    pub exact: bool,
    pub on: bool,
    /// Set in this isolated or protected Space, not inherited.
    pub own: bool,
}

/// Editable settings and effective switches for one Space.
#[derive(Clone, Debug, uniffi::Record)]
pub struct FilterSettings {
    pub enabled: bool,
    /// None follows the global switch.
    pub space_enabled: Option<bool>,
    /// Empty in an isolated or protected Space, which cannot change lists.
    pub lists: Vec<FilterList>,
    pub sites: Vec<FilterSite>,
    /// Only the rules this Space can edit.
    pub rules: String,
    pub rules_trusted: bool,
    /// The cookie question has not been answered on this device.
    pub offer_cookie_lists: bool,
}

/// One rejected line of custom rules, numbered from one.
#[derive(Clone, Debug, uniffi::Record)]
pub struct RuleError {
    pub line: u32,
    pub reason: String,
}

/// Summary of a candidate list before it is added.
#[derive(Clone, Debug, uniffi::Record)]
pub struct FilterPreview {
    pub url: String,
    pub title: String,
    pub home: Option<String>,
    pub bytes: u64,
    pub network: u32,
    pub cosmetic: u32,
    pub scriptlets: u32,
    pub needs_trust: u32,
    pub unsupported: u32,
    pub sample: Vec<String>,
}

/// A mobile request decision, with replacement bytes only from the shipped library.
#[derive(Clone, Debug, uniffi::Enum)]
pub enum MobileVerdict {
    Allow,
    Block,
    Stop,
    Rewrite { url: String },
    Replace { mime: String, body: Vec<u8> },
}

/// Content for one document in Android WebView or WKWebView.
#[derive(Clone, Debug, uniffi::Record)]
pub struct MobileDocument {
    pub main_script: String,
    pub isolated_script: String,
    pub generic: bool,
}

/// One complete WebKit content rule list and its digest-based identifier.
#[derive(Clone, Debug, uniffi::Record)]
pub struct RuleFile {
    pub id: String,
    pub path: String,
}

/// What GeckoView's extension loads: the base file and the overlay as JSON.
#[derive(Clone, Debug, uniffi::Record)]
pub struct GeckoRules {
    pub generation: u64,
    pub sha256: String,
    pub path: String,
    pub overlay: String,
}

impl Session {
    /// Combine inherited settings with this Space’s private switches, sites and rules in memory.
    pub fn filter_overlay(&self, space: &str) -> Result<Overlay, LabError> {
        let _ = space;
        Err(LabError::FiltersNotImplemented)
    }

    /// Return the ordinary stream’s selected lists without private Space data.
    pub fn filter_selection(&self) -> Result<Selection, LabError> {
        Err(LabError::FiltersNotImplemented)
    }
}

#[uniffi::export]
impl Session {
    /// Return the effective settings visible in this unlocked Space.
    pub fn filter_settings(&self, space: String) -> Result<FilterSettings, LabError> {
        let _ = space;
        Err(LabError::FiltersNotImplemented)
    }

    /// Change the global switch for Spaces without an override.
    pub fn set_filtering(&self, on: bool) -> Result<(), LabError> {
        let _ = on;
        Err(LabError::FiltersNotImplemented)
    }

    /// Override filtering for one Space or clear its override with None.
    pub fn set_space_filtering(&self, space: String, on: Option<bool>) -> Result<(), LabError> {
        let _ = (space, on);
        Err(LabError::FiltersNotImplemented)
    }

    /// `url` is the page. `on` is None to remove the entry.
    pub fn set_site_filtering(
        &self,
        space: String,
        url: String,
        exact: bool,
        on: Option<bool>,
    ) -> Result<(), LabError> {
        let _ = (space, url, exact, on);
        Err(LabError::FiltersNotImplemented)
    }

    /// Change a catalogue list in the ordinary stream.
    pub fn set_filter_list(&self, id: String, on: bool) -> Result<(), LabError> {
        let _ = (id, on);
        Err(LabError::FiltersNotImplemented)
    }

    /// Add an HTTPS source at the chosen trust level in the ordinary stream.
    pub fn add_filter_list(
        &self,
        url: String,
        title: String,
        trusted: bool,
    ) -> Result<(), LabError> {
        let _ = (url, title, trusted);
        Err(LabError::FiltersNotImplemented)
    }

    /// Clear a custom source while retaining its revision.
    pub fn remove_filter_list(&self, id: String) -> Result<(), LabError> {
        let _ = id;
        Err(LabError::FiltersNotImplemented)
    }

    /// Saves every usable line and returns the others.
    pub fn save_rules(&self, space: String, text: String) -> Result<Vec<RuleError>, LabError> {
        let _ = (space, text);
        Err(LabError::FiltersNotImplemented)
    }

    /// Grant or revoke privileged resources for this Space’s own rules.
    pub fn set_rules_trusted(&self, space: String, on: bool) -> Result<(), LabError> {
        let _ = (space, on);
        Err(LabError::FiltersNotImplemented)
    }

    /// The answer stays on this device. True also switches the lists on.
    pub fn answer_cookie_lists(&self, hide: bool) -> Result<(), LabError> {
        let _ = hide;
        Err(LabError::FiltersNotImplemented)
    }
}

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
        Err(LabError::FiltersNotImplemented)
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
        Err(LabError::FiltersNotImplemented)
    }

    /// JSON files for WKContentRuleListStore. Private rules stay outside the shared folder.
    pub fn webkit_files(&self, space: String) -> Result<Vec<RuleFile>, LabError> {
        let _ = space;
        Err(LabError::FiltersNotImplemented)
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
        Err(LabError::FiltersNotImplemented)
    }
}
