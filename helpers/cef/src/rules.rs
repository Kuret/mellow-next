//! Only a verified list file crosses the startup gate. Space settings stay in memory.
use super::*;
use mellow_blocking::{Base, Library, Policy};
use mellow_surface::{LIBRARY, RULES_DIR, RulesUpdate};
use std::{
    collections::{BTreeMap, BTreeSet},
    num::NonZeroU32,
    path::PathBuf,
};

#[derive(Debug)]
pub(super) struct Unusable;
impl std::fmt::Display for Unusable {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Rules unavailable")
    }
}
impl std::error::Error for Unusable {}

#[derive(Clone)]
pub(super) struct Snapshot {
    pub generation: u64,
    pub policy: Arc<Policy>,
}

#[derive(Default)]
pub(super) struct Gate {
    base: Option<(String, Arc<Base>)>,
    library: Option<Arc<Library>>,
    current: Option<Snapshot>,
    spaces: BTreeMap<NonZeroU32, Snapshot>,
    retired: BTreeSet<NonZeroU32>,
}

fn location(key: &str) -> Result<PathBuf> {
    let path = PathBuf::from(env::var_os(key).ok_or(Unusable)?);
    ensure!(path.is_absolute(), Unusable);
    Ok(path)
}

fn load(hash: &str) -> Result<Arc<Base>> {
    let path = location(RULES_DIR)?.join(format!("{hash}.rules"));
    ensure!(path.symlink_metadata()?.is_file(), Unusable);
    let mut digest = [0; 32];
    for (i, byte) in digest.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&hash[i * 2..i * 2 + 2], 16)?;
    }
    let file = std::fs::File::open(path)?;
    // SAFETY: the manager publishes immutable files by digest and holds a lease
    // while this helper is using them. Updates always publish a different file.
    let bytes = unsafe { memmap2::Mmap::map(&file)? };
    Ok(Base::open(bytes, digest)?)
}

impl Gate {
    pub fn ready(&self) -> Result<Snapshot> {
        self.current.clone().context(Unusable)
    }

    pub fn for_view(&self, space: Option<NonZeroU32>) -> Option<Snapshot> {
        match space {
            None => self.current.clone(),
            Some(key) => self.spaces.get(&key).cloned(),
        }
    }

    pub fn forget(&mut self, space: NonZeroU32) {
        self.retired.insert(space);
        self.spaces.remove(&space);
    }

    pub fn update_space(&mut self, space: NonZeroU32, update: RulesUpdate) -> Result<Snapshot> {
        self.ready()?;
        ensure!(!self.retired.contains(&space), Unusable);
        ensure!(
            self.spaces.contains_key(&space) || self.spaces.len() < mellow_surface::MAX_SPACE_KEYS,
            Unusable
        );
        if let Some(old) = self.spaces.get(&space)
            && update.generation <= old.generation
        {
            return Ok(old.clone());
        }
        // An unsuccessful install must not leave the previous key usable.
        self.spaces.remove(&space);
        let snapshot = self.install(update)?;
        self.spaces.insert(space, snapshot.clone());
        Ok(snapshot)
    }

    pub fn update(&mut self, update: RulesUpdate) -> Result<Snapshot> {
        if let Some(old) = &self.current
            && update.generation <= old.generation
        {
            return Ok(old.clone());
        }
        let metrics = env::var_os("MELLOW_RULES_TIMING").is_some();
        #[cfg(target_os = "linux")]
        let before = metrics.then(private_kib);
        let start = Instant::now();
        let result = self.install(update);
        if metrics {
            eprintln!("rules gate {} us", start.elapsed().as_micros());
            #[cfg(target_os = "linux")]
            if let Some(before) = before {
                eprintln!("rules private {} KiB", private_kib() - before);
            }
        }
        let snapshot = result.map_err(|_| Unusable)?;
        self.current = Some(snapshot.clone());
        Ok(snapshot)
    }

    fn install(&mut self, update: RulesUpdate) -> Result<Snapshot> {
        ensure!(update.valid(), Unusable);
        let base = match &self.base {
            Some((hash, base)) if hash == &update.base => base.clone(),
            _ => load(&update.base)?,
        };
        let library = match &self.library {
            Some(library) => library.clone(),
            None => Library::open(&std::fs::read(location(LIBRARY)?)?)?,
        };
        let policy = Policy::new(base.clone(), library.clone(), &update.overlay)?;
        if !self
            .base
            .as_ref()
            .is_some_and(|(_, old)| Arc::ptr_eq(old, &base))
        {
            ensure!(policy.self_check(), Unusable);
        }
        let snapshot = Snapshot {
            generation: update.generation,
            policy,
        };
        self.base = Some((update.base, base));
        self.library = Some(library);
        Ok(snapshot)
    }
}

#[cfg(target_os = "linux")]
fn private_kib() -> i64 {
    std::fs::read_to_string("/proc/self/smaps_rollup")
        .unwrap_or_default()
        .lines()
        .filter(|s| s.starts_with("Private_Clean:") || s.starts_with("Private_Dirty:"))
        .filter_map(|s| s.split_ascii_whitespace().nth(1)?.parse::<i64>().ok())
        .sum()
}
