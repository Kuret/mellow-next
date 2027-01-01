//! WebKit's compiled copies of the shared request lists. They hold public
//! lists and the rules of ordinary Spaces, never those of another Space, so
//! every helper of this WebKit version can use the same folder.
use anyhow::{Context, Result, ensure};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    path::{Path, PathBuf},
    rc::Rc,
};
use webkit6::{UserContentFilter, UserContentFilterStore, gio, glib};

pub type Set = Rc<[UserContentFilter]>;
type Names = Vec<String>;

const STATE: &str = "complete.json";

pub struct Lists {
    source: PathBuf,
    root: PathBuf,
    native: UserContentFilterStore,
}

fn digest(name: &str) -> bool {
    name.len() == 64
        && name
            .bytes()
            .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
}

fn store(path: &Path) -> Result<UserContentFilterStore> {
    Ok(UserContentFilterStore::new(
        path.to_str()
            .context("WebKit requires a UTF-8 data directory.")?,
    ))
}

/// Put the new set first. Keep the one before it, because a helper that
/// still has the older settings may start again. The rest can go.
fn remember(mut sets: Vec<Names>, new: &[String]) -> (Vec<Names>, Names) {
    sets.retain(|set| set != new);
    sets.insert(0, new.to_vec());
    let old = sets.split_off(sets.len().min(2));
    let mut unused: Names = old
        .into_iter()
        .flatten()
        .filter(|name| !sets.iter().any(|set| set.contains(name)))
        .collect();
    unused.sort_unstable();
    unused.dedup();
    (sets, unused)
}

impl Lists {
    /// `source` is the folder the list manager publishes to. The compiled
    /// copies go next to it, in a folder for this exact WebKit version.
    pub fn open(source: &Path, version: &str) -> Result<Self> {
        let source = source.canonicalize()?;
        let all = source
            .parent()
            .context("Invalid rules folder.")?
            .join("webkit");
        let root = all.join(version);
        fs::create_dir_all(&root)?;
        ensure!(
            root.canonicalize()? == root,
            "Invalid folder for compiled lists."
        );
        // WebKit can't read what another version compiled.
        for entry in fs::read_dir(&all)?.flatten() {
            let other = entry.file_name();
            if other.to_str().is_some_and(|name| {
                name != version && name.bytes().all(|c| c.is_ascii_digit() || c == b'.')
            }) {
                let _ = fs::remove_dir_all(entry.path());
            }
        }
        Ok(Self {
            source,
            native: store(&root)?,
            root,
        })
    }

    fn complete(&self) -> Vec<Names> {
        let sets: Vec<Names> = fs::read(self.root.join(STATE))
            .ok()
            .and_then(|data| serde_json::from_slice(&data).ok())
            .unwrap_or_default();
        if sets.iter().flatten().all(|name| digest(name)) {
            sets
        } else {
            Vec::new()
        }
    }

    /// Every list, or nothing. Part of a set would block the wrong requests.
    pub async fn load(&self, names: &[String]) -> Option<Set> {
        let mut set = Vec::with_capacity(names.len());
        for name in names {
            set.push(self.native.load_future(name).await.ok()?);
        }
        (!set.is_empty()).then(|| set.into())
    }

    /// The newest set that was completely compiled, possibly by another helper.
    pub async fn last(&self) -> Option<Set> {
        for names in self.complete() {
            if let Some(set) = self.load(&names).await {
                return Some(set);
            }
        }
        None
    }

    /// WebKit compiles on its own thread. One helper at a time does this
    /// work, and the others then find the result.
    pub async fn compile(&self, names: &[String]) -> Result<Set> {
        let path = self.root.join("lock");
        let _lock = gio::spawn_blocking(move || {
            let file = File::create(path)?;
            file.lock().map(|()| file)
        })
        .await
        .map_err(|_| anyhow::anyhow!("The list lock stopped."))??;
        for name in names {
            ensure!(digest(name), "Invalid list name.");
            if self.native.load_future(name).await.is_ok() {
                continue;
            }
            let path = self.source.join(format!("{name}.json"));
            let expected = name.clone();
            let data = gio::spawn_blocking(move || -> Result<Vec<u8>> {
                ensure!(path.symlink_metadata()?.is_file(), "Invalid list file.");
                let data = fs::read(path)?;
                ensure!(
                    format!("{:x}", Sha256::digest(&data)) == expected,
                    "A list does not match its checksum."
                );
                Ok(data)
            })
            .await
            .map_err(|_| anyhow::anyhow!("The list reader stopped."))??;
            self.native
                .save_future(name, &glib::Bytes::from_owned(data))
                .await?;
        }
        let set = self.load(names).await.context("A list is missing.")?;
        let (sets, unused) = remember(self.complete(), names);
        let next = self.root.join(format!("{STATE}.new"));
        fs::write(&next, serde_json::to_vec(&sets)?)?;
        fs::rename(next, self.root.join(STATE))?;
        for name in unused {
            let _ = self.native.remove_future(&name).await;
        }
        Ok(set)
    }
}

/// Rules that belong to one Space. WebKit can only compile from a folder.
/// Use one in this helper's private home and remove it again at once: an
/// open list keeps working without its file.
pub async fn private(home: &Path, rules: &str) -> Result<Set> {
    use mellow_blocking::CompileError;
    let lists = match mellow_blocking::webkit_lists(crate::rules::TARGET, &[], rules) {
        Ok(lists) => lists,
        Err(CompileError::Empty) => return Ok(Rc::new([])),
        Err(error) => return Err(error.into()),
    };
    let folder = Private::new(home)?;
    let native = store(&folder.0)?;
    let mut set = Vec::new();
    for list in lists {
        let data = glib::Bytes::from_owned(list.json.into_bytes());
        native.save_future(&list.id, &data).await?;
        set.push(native.load_future(&list.id).await?);
    }
    Ok(set.into())
}

struct Private(PathBuf);

impl Private {
    fn new(home: &Path) -> Result<Self> {
        let path = home.join("own-rules");
        // Left by a helper that stopped during a compile.
        if path.symlink_metadata().is_ok() {
            fs::remove_dir_all(&path)?;
        }
        fs::create_dir(&path)?;
        Ok(Self(path))
    }
}

impl Drop for Private {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn two_complete_sets_are_kept_and_shared_lists_survive() {
        let set = |names: &[&str]| -> Names { names.iter().map(|s| s.to_string()).collect() };
        let (sets, unused) = remember(Vec::new(), &set(&["a", "b"]));
        assert!(unused.is_empty());
        let (sets, unused) = remember(sets, &set(&["a", "c"]));
        assert!(unused.is_empty());
        let (sets, unused) = remember(sets, &set(&["a", "d"]));
        assert_eq!(sets, [set(&["a", "d"]), set(&["a", "c"])]);
        assert_eq!(unused, ["b"]);
        // Going back to an earlier choice does not store it twice.
        let (sets, unused) = remember(sets, &set(&["a", "c"]));
        assert_eq!(sets, [set(&["a", "c"]), set(&["a", "d"])]);
        assert!(unused.is_empty());
    }

    #[test]
    fn a_private_folder_is_cleared_before_and_after_use() -> Result<()> {
        let home = tempfile::tempdir()?;
        let left = home.path().join("own-rules");
        fs::create_dir(&left)?;
        fs::write(left.join("rule"), "secret")?;
        let folder = Private::new(home.path())?;
        assert_eq!(fs::read_dir(&folder.0)?.count(), 0);
        drop(folder);
        assert!(!left.exists());
        Ok(())
    }
}
