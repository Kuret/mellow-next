//! Device-local list management. WP2 supplies the catalogue, downloader and store.
//! Until then no manager can open or publish a usable generation.
use anyhow::Result;
use mellow_blocking::{Summary, Target, Trust};
use mellow_model::{Id, ListSource};
use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

/// Group headings for the built-in catalogue.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd, serde::Deserialize)]
pub enum Group {
    BuiltIn,
    Ads,
    Privacy,
    Malware,
    Cookies,
    Annoyances,
    Multipurpose,
    Regional,
}

/// One line of catalog.json.
#[derive(Clone, Debug, serde::Deserialize)]
pub struct Entry {
    pub id: String,
    pub group: Group,
    pub name: String,
    pub url: String,
    pub home: String,
    /// SPDX name, or `unconfirmed`.
    pub licence: String,
    pub hours: u32,
    /// On by default.
    pub on: bool,
    pub trusted: bool,
    pub stop: bool,
    /// Shipped with the app.
    pub seed: bool,
}

/// Lists in the ordinary stream, including custom sources.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Selection {
    /// Catalogue ids.
    pub lists: Vec<String>,
    pub sources: Vec<(Id, ListSource)>,
}

/// The rules file to give to a helper.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Ready {
    pub generation: u64,
    pub sha256: String,
    pub path: PathBuf,
}

/// What a new list contains, before the owner adds it.
#[derive(Clone, Debug)]
pub struct Preview {
    pub url: String,
    pub title: String,
    pub home: Option<String>,
    pub bytes: u64,
    pub summary: Summary,
    /// The first 20 rules, as plain text.
    pub sample: Vec<String>,
}

/// Reason a preview or update could not be accepted.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FetchError {
    NotImplemented,
    Offline,
    Address,
    Refused,
    TooLarge,
    NotAList,
    /// More than half the rules disappeared. The old copy stays in use.
    Shrunk,
}

/// Local refresh state. Errors leave the last good copy in use.
#[derive(Clone, Debug)]
pub struct ListStatus {
    /// A catalogue id, or the id of a custom source.
    pub id: String,
    pub rules: u32,
    /// Unix seconds. None means only the shipped copy, or no copy at all.
    pub updated: Option<i64>,
    pub updating: bool,
    pub error: Option<FetchError>,
}

/// Publishes immutable list files. Private overlays must stay out of the store.
pub struct Manager {
    _private: (),
}

impl Manager {
    /// Never waits for the network. `seed` is the shipped folder.
    pub fn open(dir: &Path, seed: &Path) -> Result<Arc<Self>> {
        let _ = (dir, seed);
        anyhow::bail!("Filter list management is not implemented yet.")
    }

    /// Schedule compilation when the enabled lists change.
    pub fn select(&self, selection: Selection) {
        let _ = selection;
    }

    /// The last good rules, otherwise the shipped ones.
    pub fn current(&self, target: Target) -> Result<Ready> {
        let _ = target;
        anyhow::bail!("Filter list management is not implemented yet.")
    }

    /// A helper refused this file. `current` returns the one before it.
    pub fn refuse(&self, target: Target, sha256: &str) {
        let _ = (target, sha256);
    }

    /// Return the complete set of WebKit JSON files or keep the previous generation.
    pub fn webkit(&self, target: Target, rules: &str) -> Result<Vec<PathBuf>> {
        let _ = (target, rules);
        anyhow::bail!("Filter list management is not implemented yet.")
    }

    /// Return the filtered base text file for Ladybird.
    pub fn ladybird(&self, target: Target) -> Result<PathBuf> {
        let _ = target;
        anyhow::bail!("Filter list management is not implemented yet.")
    }

    /// `force` ignores the intervals and a metered network.
    pub fn update(&self, force: bool) {
        let _ = force;
    }

    /// Track connectivity for automatic refreshes. Manual updates bypass metering.
    pub fn network(&self, metered: bool, online: bool) {
        let _ = (metered, online);
    }

    /// Inspect a bounded HTTPS download without changing the selection.
    pub async fn preview(&self, url: &str, trust: Trust) -> Result<Preview, FetchError> {
        let _ = (url, trust);
        Err(FetchError::NotImplemented)
    }

    /// Snapshot the local state of each list without starting a download.
    pub fn status(&self) -> Vec<ListStatus> {
        Vec::new()
    }

    /// The value is the newest generation.
    pub fn subscribe(&self) -> tokio::sync::watch::Receiver<u64> {
        tokio::sync::watch::channel(0).1
    }
}

/// Built-in list metadata in display order. Empty until WP2 supplies the catalogue.
pub fn catalog() -> &'static [Entry] {
    &[]
}
