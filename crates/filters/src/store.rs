//! Files below `<data>/blocking`. Everything can be lost or damaged without
//! harm: a text that does not match its checksum counts as missing, and the
//! shipped lists take its place.
//!
//! Disk use on a desktop with the default lists, measured on 2027-01-01. It
//! counts the texts (3 MB) and the current and previous set of each engine:
//!
//! | Engines in use | About |
//! |---|---|
//! | Chromium | 24 MB |
//! | Chromium and Gecko | 46 MB |
//! | Chromium, Gecko, WebKit and Ladybird | 115 MB |
//!
//! The first design estimated 30 MB, which only holds for one engine. The
//! sets of an engine that was not used for 30 days are deleted.
use crate::{FetchError, fetch::LIST_LIMIT};
use anyhow::{Context, Result, ensure};
use flate2::{Compression, read::GzDecoder, write::GzEncoder};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::Mutex,
};
use tempfile::NamedTempFile;

const VERSION: u32 = 1;
const JSON_LIMIT: u64 = 16 * 1024 * 1024;

pub(crate) fn digest(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

pub(crate) struct Store {
    dir: PathBuf,
    /// One manager may change these files. None after [`Store::close`]. The
    /// lock also ends with the process.
    lock: Mutex<Option<File>>,
}

impl Store {
    pub fn open(data: &Path) -> Result<Self> {
        let dir = data.join("blocking");
        let mut builder = fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        builder.recursive(true);
        for name in ["lists", "rules"] {
            builder.create(dir.join(name))?;
        }
        let lock = OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(dir.join("lock"))?;
        lock.try_lock().with_context(|| {
            format!(
                "The filter lists in {} are already open in Mellow Next.",
                dir.display()
            )
        })?;
        let lock = Mutex::new(Some(lock));
        let store = Self { dir, lock };
        // What an interrupted download or compile left behind.
        for folder in [store.dir.clone(), store.lists(), store.rules()] {
            for entry in fs::read_dir(folder)?.flatten() {
                if entry.file_name().to_string_lossy().starts_with(".tmp") {
                    let path = entry.path();
                    let _ = fs::remove_dir_all(&path).or_else(|_| fs::remove_file(&path));
                }
            }
        }
        Ok(store)
    }

    /// Let another manager have the folder. Downloads and compiles that are
    /// still ending change nothing afterwards: every change goes through
    /// [`Store::ours`], under the same lock of the manager as this.
    pub fn close(&self) {
        let lock = self.lock.lock().unwrap_or_else(|e| e.into_inner()).take();
        if let Some(lock) = lock {
            // Closing alone is not enough while a helper is being started:
            // until it runs its own program, it has a copy of this handle.
            let _ = lock.unlock();
        }
    }

    pub fn ours(&self) -> Result<()> {
        let lock = self.lock.lock().unwrap_or_else(|e| e.into_inner());
        ensure!(lock.is_some(), "The filter lists were closed.");
        Ok(())
    }

    pub fn lists(&self) -> PathBuf {
        self.dir.join("lists")
    }
    pub fn rules(&self) -> PathBuf {
        self.dir.join("rules")
    }
    pub fn list(&self, id: &str) -> PathBuf {
        self.lists().join(format!("{id}.txt.gz"))
    }
    fn parts(&self, id: &str) -> PathBuf {
        self.lists().join(format!("{id}.parts.gz"))
    }

    /// A damaged or newer file counts as empty.
    pub fn load<T: DeserializeOwned + Default>(&self, name: &str) -> T {
        #[derive(Deserialize)]
        struct Versioned<T> {
            version: u32,
            #[serde(flatten)]
            value: T,
        }
        let read = || -> Result<Versioned<T>> {
            let mut text = Vec::new();
            File::open(self.dir.join(name))?
                .take(JSON_LIMIT)
                .read_to_end(&mut text)?;
            Ok(serde_json::from_slice(&text)?)
        };
        read()
            .ok()
            .filter(|file| file.version == VERSION)
            .map(|file| file.value)
            .unwrap_or_default()
    }

    pub fn save<T: Serialize>(&self, name: &str, value: &T) -> Result<()> {
        self.ours()?;
        #[derive(Serialize)]
        struct Versioned<'a, T> {
            version: u32,
            #[serde(flatten)]
            value: &'a T,
        }
        let version = VERSION;
        let text = serde_json::to_vec(&Versioned { version, value })?;
        let mut file = temporary(&self.dir)?;
        file.write_all(&text)?;
        publish(file, &self.dir.join(name))
    }

    /// Put an accepted text in place. `parts` is only kept when the text
    /// alone cannot give the files back.
    pub fn accept(&self, id: &str, text: NamedTempFile, parts: Option<&Texts>) -> Result<()> {
        self.ours()?;
        if let Some(parts) = parts {
            let file = pack(&self.lists(), &serde_json::to_vec(parts)?)?;
            publish(file, &self.parts(id))?;
        } else {
            remove(&self.parts(id))?;
        }
        publish(text, &self.list(id))
    }

    pub fn read_parts(&self, id: &str) -> Option<Texts> {
        let text = unpack(&self.parts(id), JSON_LIMIT * 4).ok()?;
        serde_json::from_slice(&text).ok()
    }

    pub fn forget(&self, id: &str) -> Result<()> {
        remove(&self.list(id))?;
        remove(&self.parts(id))
    }
}

/// Text by address.
pub(crate) type Texts = BTreeMap<String, String>;

fn remove(path: &Path) -> Result<()> {
    match fs::remove_file(path) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.into()),
        _ => Ok(()),
    }
}

/// A new file in the folder where it will end up.
fn temporary(dir: &Path) -> Result<NamedTempFile> {
    Ok(tempfile::Builder::new().prefix(".tmp").tempfile_in(dir)?)
}

/// The name never points at half a file, also after a power cut.
pub(crate) fn publish(file: NamedTempFile, path: &Path) -> Result<()> {
    file.as_file().sync_all()?;
    file.persist(path).map_err(|error| error.error)?;
    #[cfg(unix)]
    if let Some(dir) = path.parent() {
        File::open(dir)?.sync_all()?;
    }
    Ok(())
}

/// Compress into a temporary file in `dir`. The output has no date in it.
pub(crate) fn pack(dir: &Path, text: &[u8]) -> Result<NamedTempFile> {
    let mut file = GzEncoder::new(temporary(dir)?, Compression::new(7));
    file.write_all(text)?;
    Ok(file.finish()?)
}

fn unpack(path: &Path, limit: u64) -> Result<Vec<u8>> {
    let mut text = Vec::new();
    GzDecoder::new(File::open(path)?)
        .take(limit + 1)
        .read_to_end(&mut text)?;
    ensure!(text.len() as u64 <= limit, "This file is too large.");
    Ok(text)
}

/// Read a list and check that it is the one the state describes.
pub(crate) fn read_list(path: &Path, sha256: &str) -> Result<String> {
    let text = unpack(path, LIST_LIMIT as u64)?;
    ensure!(digest(&text) == sha256, "This list was damaged.");
    Ok(String::from_utf8(text)?)
}

/// state.json
#[derive(Debug, Default, Serialize, Deserialize)]
pub(crate) struct State {
    pub lists: BTreeMap<String, Stored>,
    /// How long each flavour took to compile, for the performance budget.
    #[serde(default)]
    pub compiled: BTreeMap<String, Timing>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub(crate) struct Stored {
    /// A source with a new address is a new list.
    pub url: String,
    /// The accepted text, if there is one.
    pub text: Option<Text>,
    /// The last time the host confirmed that text. Unix seconds, as below.
    pub checked: Option<i64>,
    pub failures: u32,
    pub retry: Option<i64>,
    /// The spread start of a refresh that is due.
    pub planned: Option<i64>,
    pub error: Option<FetchError>,
    pub held: Option<Held>,
    pub files: BTreeMap<String, Tag>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct Text {
    pub sha256: String,
    pub bytes: u64,
    pub rules: u32,
    /// The list's own `Expires`.
    pub hours: Option<u32>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct Tag {
    pub etag: Option<String>,
    pub sha256: String,
}

/// A download that lost most of its rules.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct Held {
    pub rules: u32,
    pub at: i64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct Timing {
    pub milliseconds: u64,
    pub at: i64,
    pub error: Option<String>,
}

/// current.json
#[derive(Debug, Default, Serialize, Deserialize)]
pub(crate) struct Sets {
    pub generation: u64,
    pub targets: BTreeMap<String, Slot>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub(crate) struct Slot {
    pub current: Option<Set>,
    pub previous: Option<Set>,
    /// Intact files that a helper could not use.
    pub refused: Vec<String>,
    /// When an engine last asked for this. Unix seconds.
    #[serde(default)]
    pub used: i64,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub(crate) struct Set {
    pub generation: u64,
    /// Of the file, or of all names when there are several.
    pub sha256: String,
    /// What went in. Another value means that the set is out of date.
    pub inputs: String,
    pub format: String,
    /// Names in `rules/` with their sizes.
    pub files: Vec<(String, u64)>,
}

/// seed.json, next to the shipped lists.
#[derive(Debug, Default, Serialize, Deserialize)]
pub(crate) struct Seed {
    #[serde(skip)]
    pub dir: PathBuf,
    pub lists: BTreeMap<String, Shipped>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct Shipped {
    pub url: String,
    /// Unix seconds.
    pub fetched: i64,
    pub sha256: String,
    pub bytes: u64,
    pub rules: u32,
    /// SHA-256 of every downloaded file, by address. For the record only.
    #[serde(default)]
    pub files: BTreeMap<String, String>,
}

impl Seed {
    pub fn open(dir: &Path) -> Result<Self> {
        let text = fs::read(dir.join("seed.json"));
        let text = text.context("The filter lists that came with Mellow Next are missing.")?;
        let seed: Self = serde_json::from_slice(&text)?;
        let dir = dir.to_owned();
        Ok(Self { dir, ..seed })
    }
    pub fn list(&self, id: &str) -> PathBuf {
        self.dir.join(format!("{id}.txt.gz"))
    }
}
