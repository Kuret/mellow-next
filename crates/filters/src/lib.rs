//! Filter lists on this device: the catalogue, the only component that
//! downloads lists, the store with the last good copies, and the separate
//! process that compiles them. Nothing here is synced or belongs to a Space.
//!
//! Disk use with the default lists: about 24 MB for Chromium alone, 46 MB
//! with Gecko, and 115 MB when all four desktop engines are in use.
mod catalog;
mod fetch;
mod manager;
mod schedule;
mod store;
#[cfg(test)]
mod testing;
mod text;
#[cfg(feature = "tools")]
pub mod tools;
mod worker;

pub use catalog::catalog;
pub use manager::Manager;
use mellow_blocking::Summary;
use mellow_model::{Id, ListSource};
use std::path::{Path, PathBuf};
pub use worker::worker;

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

/// Content rule lists for WebKit, in the order to load them.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct WebKitReady {
    pub generation: u64,
    /// The `rules` folder. Each file is `<dir>/<SHA-256 of its JSON>.json`.
    pub dir: PathBuf,
    /// The SHA-256 values, as 64 lowercase hex digits.
    pub lists: Vec<String>,
}

/// Keeps the files of a [`Ready`] or [`WebKitReady`] on disk. Files without
/// one are deleted when they are no longer the current or the previous set.
#[must_use]
pub struct InUse(Box<dyn Fn() + Send + Sync>);

impl Drop for InUse {
    fn drop(&mut self) {
        (self.0)();
    }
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

/// Reason a preview or update could not be accepted. The text is for the
/// owner; a screen may use its own.
#[derive(
    Clone, Copy, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize, thiserror::Error,
)]
#[serde(rename_all = "lowercase")]
pub enum FetchError {
    #[error("The list could not be downloaded. Check the connection and try again.")]
    Offline,
    #[error("This address can’t be used for a filter list.")]
    Address,
    #[error("The server did not send the list.")]
    Refused,
    #[error("This list is too large, or all lists together are too large.")]
    TooLarge,
    #[error("There is no usable filter list at this address.")]
    NotAList,
    /// Invalid directive in this list. The line counts from one after includes.
    #[error(
        "Line {line} of this list has an invalid condition or include. An earlier version, if there is one, stays in use."
    )]
    Directive { line: u32 },
    /// More than half the rules disappeared. The old copy stays in use.
    #[error("This list lost more than half its rules. The earlier version stays in use.")]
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

/// The files that every package contains.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Shipped {
    /// The `seed` for [`Manager::open`].
    pub lists: PathBuf,
    /// uBlock Origin's scriptlets. The host gives this path to the helpers,
    /// which check its SHA-256 themselves.
    pub library: PathBuf,
}

/// Find the shipped files of the running desktop program:
///
/// - Linux and Windows: `blocking/lists/` and `blocking/ublock/library.json`
///   beside the program.
/// - macOS: the same below `Contents/Resources/`.
///
/// A debug build without that folder uses `resources/` in the source tree.
/// No environment variable can point to another version's files. The phone
/// apps unpack both themselves and do not call this.
pub fn shipped() -> anyhow::Result<Shipped> {
    let program = std::env::current_exe()?;
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../resources");
    let mut places = vec![place(&program, cfg!(target_os = "macos"))];
    if cfg!(debug_assertions) {
        places.push(Some(source));
    }
    places
        .into_iter()
        .flatten()
        .map(|dir| Shipped {
            lists: dir.join("lists"),
            library: dir.join("ublock").join("library.json"),
        })
        .find(|found| found.lists.join("seed.json").is_file() && found.library.is_file())
        .ok_or_else(|| anyhow::anyhow!("The filter lists that came with Mellow Next are missing."))
}

fn place(program: &Path, mac: bool) -> Option<PathBuf> {
    let dir = program.parent()?;
    Some(if mac {
        dir.parent()?.join("Resources/blocking")
    } else {
        dir.join("blocking")
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_bad_directive_names_its_line() {
        let text = FetchError::Directive { line: 12 }.to_string();
        assert!(text.starts_with("Line 12 of this list"), "{text}");
        assert!(text.ends_with("stays in use."), "{text}");
    }

    #[test]
    fn packages_keep_the_lists_beside_the_program() {
        let linux = place(Path::new("/opt/mellow/mellow-desktop"), false);
        assert_eq!(linux.unwrap(), Path::new("/opt/mellow/blocking"));
        let mac = place(Path::new("/Applications/M.app/Contents/MacOS/M"), true);
        let want = Path::new("/Applications/M.app/Contents/Resources/blocking");
        assert_eq!(mac.unwrap(), want);
    }
}
