//! Names and folders for what WebKit compiles. No Apple types, so these
//! rules are tested on every host.
use std::{
    collections::BTreeMap,
    fs::{self, File},
    io,
    path::{Path, PathBuf},
    sync::atomic::{AtomicU32, Ordering},
};

const LIST: &str = "mellow-";
const OWN: &str = "mellow-own-rules-";

/// Identifiers in the app's list store. Each one names its whole set, so a
/// set that was only partly compiled can't be taken for a complete one.
pub fn identifiers(lists: &[String]) -> Vec<String> {
    // FNV-1a. This only groups names that also carry their full digest.
    let set = lists
        .iter()
        .flat_map(|name| name.bytes())
        .fold(0xcbf2_9ce4_8422_2325_u64, |hash, byte| {
            (hash ^ u64::from(byte)).wrapping_mul(0x0000_0100_0000_01b3)
        });
    let count = lists.len();
    lists
        .iter()
        .enumerate()
        .map(|(i, name)| format!("{LIST}{set:016x}-{count}-{i}-{name}"))
        .collect()
}

fn parse(name: &str) -> Option<((&str, usize), usize)> {
    let mut parts = name.strip_prefix(LIST)?.split('-');
    let set = parts.next().filter(|set| set.len() == 16)?;
    let count = parts.next()?.parse().ok()?;
    let index = parts.next()?.parse().ok()?;
    let digest = parts.next()?;
    (digest.len() == 64 && parts.next().is_none() && index < count).then_some(((set, count), index))
}

/// Every complete set, in attach order.
pub fn complete(known: &[String]) -> Vec<Vec<String>> {
    let mut sets = BTreeMap::<_, BTreeMap<usize, String>>::new();
    for name in known {
        if let Some((set, index)) = parse(name) {
            sets.entry(set).or_default().insert(index, name.clone());
        }
    }
    sets.into_iter()
        .filter(|((_, count), lists)| lists.len() == *count)
        .map(|(_, lists)| lists.into_values().collect())
        .collect()
}

/// Lists of earlier sets and of earlier versions of this app.
pub fn surplus(known: &[String], keep: &[String]) -> Vec<String> {
    known
        .iter()
        .filter(|name| name.starts_with(LIST) && !keep.contains(name))
        .cloned()
        .collect()
}

/// WebKit compiles only into a folder. This one is for the rules of one
/// Space. It goes away with its owner, and after a crash at the next start.
pub struct OwnFolder {
    pub path: PathBuf,
    _lock: File,
}

impl OwnFolder {
    pub fn new(parent: &Path) -> io::Result<Self> {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let number = NEXT.fetch_add(1, Ordering::Relaxed);
        let path = parent.join(format!("{OWN}{}-{number}", std::process::id()));
        let mut folder = fs::DirBuilder::new();
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut folder, 0o700);
        folder.create(&path)?;
        let lock = File::create(path.join("lock"))?;
        lock.lock()?;
        Ok(Self { path, _lock: lock })
    }

    #[cfg(any(test, feature = "mac-webkit-tabs"))]
    /// Remove what a crashed process left. A running one holds its lock.
    pub fn clean(parent: &Path) {
        for entry in fs::read_dir(parent).into_iter().flatten().flatten() {
            let ours = entry
                .file_name()
                .to_str()
                .is_some_and(|name| name.starts_with(OWN));
            if !ours || !entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                continue;
            }
            let abandoned = match File::open(entry.path().join("lock")) {
                Ok(lock) => lock.try_lock().is_ok(),
                // Another process may be between its two steps.
                Err(_) => entry
                    .metadata()
                    .and_then(|data| data.modified())
                    .is_ok_and(|time| {
                        time.elapsed()
                            .is_ok_and(|age| age > std::time::Duration::from_secs(60))
                    }),
            };
            if abandoned {
                let _ = fs::remove_dir_all(entry.path());
            }
        }
    }
}

impl Drop for OwnFolder {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn digest(c: char) -> String {
        c.to_string().repeat(64)
    }

    #[test]
    fn a_partly_compiled_set_never_counts_as_complete() {
        let old = identifiers(&[digest('a'), digest('b')]);
        let new = identifiers(&[digest('a'), digest('c'), digest('d')]);
        assert!(old.iter().all(|name| !new.contains(name)));
        let mut known = vec![
            new[2].clone(),
            old[1].clone(),
            new[0].clone(),
            old[0].clone(),
            "another-app".into(),
            format!("mellow-{}", digest('e')),
        ];
        assert_eq!(complete(&known), std::slice::from_ref(&old));
        known.push(new[1].clone());
        assert!(complete(&known).contains(&new));
        let surplus = surplus(&known, &new);
        assert_eq!(surplus.len(), 3);
        assert!(!surplus.contains(&"another-app".into()));
        assert!(complete(&[]).is_empty());
    }

    #[test]
    fn own_rules_are_removed_with_their_space_or_after_a_crash() {
        let parent = tempfile::tempdir().unwrap();
        let left = parent.path().join(format!("{OWN}1-0"));
        fs::create_dir(&left).unwrap();
        fs::write(left.join("lock"), "").unwrap();
        fs::write(left.join("rule"), "private").unwrap();
        let other = parent.path().join("other-app");
        fs::create_dir(&other).unwrap();
        let open = OwnFolder::new(parent.path()).unwrap();
        fs::write(open.path.join("rule"), "private").unwrap();
        OwnFolder::clean(parent.path());
        assert!(!left.exists() && other.exists() && open.path.join("rule").exists());
        let path = open.path.clone();
        drop(open);
        assert!(!path.exists());
    }
}
