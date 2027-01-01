//! Only a verified rules file and a complete set of lists pass this gate.
//! A later update replaces them for new documents. If it can't be used, the
//! rules in use stay, because closing open pages would protect nobody.
use crate::{
    Output,
    lists::{self, Lists, Set},
};
use anyhow::{Context, Result, ensure};
use mellow_blocking::{Base, Flavor, Library, Policy, Target};
use mellow_surface::{LIBRARY, MAX_SPACE_KEYS, Overlay, RULES_DIR, RulesUpdate, WebEvent};
use std::{
    cell::RefCell,
    collections::{BTreeMap, BTreeSet},
    env,
    num::NonZeroU32,
    path::{Path, PathBuf},
    rc::Rc,
    sync::Arc,
};
use webkit6::glib;

pub const TARGET: Target = Target {
    flavor: Flavor::WebKit,
    mobile: false,
};

/// Everything a new document needs. Open documents keep their own.
#[derive(Clone)]
pub struct Rules {
    policy: Arc<Policy>,
    source: Rc<(Arc<Base>, Arc<Library>, Overlay)>,
    shared: Set,
    own: Set,
}

impl Rules {
    /// The Space's choice replaces the general switch. Sites still come first.
    pub fn policy(&self, choice: Option<bool>) -> Result<Arc<Policy>> {
        let (base, library, overlay) = &*self.source;
        match choice {
            Some(enabled) if enabled != overlay.enabled => {
                let overlay = Overlay {
                    enabled,
                    ..overlay.clone()
                };
                Ok(Policy::new(base.clone(), library.clone(), &overlay)?)
            }
            _ => Ok(self.policy.clone()),
        }
    }

    pub fn lists(&self) -> [&Set; 2] {
        [&self.shared, &self.own]
    }
}

/// Spaces can share a profile. Each has a key and its own context here. None
/// is the only Space of its profile, and never stands in for a key.
pub type Key = Option<NonZeroU32>;

#[derive(Default)]
struct Space {
    /// The newest update that passed its checks, and the lists it names.
    wanted: u64,
    names: Vec<String>,
    /// Older lists are still attached while WebKit compiles those.
    compiling: bool,
    applied: u64,
    rules: Option<Rules>,
    views: Vec<Output>,
}

impl Space {
    fn applied(&mut self) {
        if self.applied < self.wanted {
            self.applied = self.wanted;
            for view in &self.views {
                view.send(WebEvent::RulesApplied(self.applied));
            }
        }
    }
}

#[derive(Default)]
struct State {
    /// Every context uses the same file and library.
    base: Option<(String, Arc<Base>)>,
    library: Option<Arc<Library>>,
    jobs: BTreeSet<Vec<String>>,
    contexts: BTreeMap<Key, Space>,
}

pub struct Gate {
    lists: Rc<Lists>,
    folder: PathBuf,
    library: PathBuf,
    home: PathBuf,
    state: RefCell<State>,
}

fn location(key: &str) -> Result<PathBuf> {
    let path = PathBuf::from(env::var_os(key).context("Missing rules folder.")?);
    ensure!(path.is_absolute(), "Invalid rules folder.");
    Ok(path)
}

fn load(folder: &Path, hash: &str) -> Result<Arc<Base>> {
    let path = folder.join(format!("{hash}.rules"));
    ensure!(path.symlink_metadata()?.is_file(), "Invalid rules file.");
    let mut digest = [0; 32];
    for (i, byte) in digest.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&hash[i * 2..i * 2 + 2], 16)?;
    }
    let file = std::fs::File::open(path)?;
    // SAFETY: The list manager publishes immutable files named by digest and
    // keeps each one while a helper uses it. An update is always a new file.
    let bytes = unsafe { memmap2::Mmap::map(&file)? };
    Ok(Base::open(bytes, digest)?)
}

impl Gate {
    pub fn open(version: &str) -> Result<Rc<Self>> {
        let folder = location(RULES_DIR)?;
        let home = env::current_dir()?;
        lists::forget_private(&home)?;
        Ok(Rc::new(Self {
            lists: Lists::open(&folder, version)?,
            folder,
            library: location(LIBRARY)?,
            home,
            state: RefCell::default(),
        }))
    }

    /// Nothing for an unknown, retired or failed key.
    pub fn current(&self, key: Key) -> Option<Rules> {
        self.state.borrow().contexts.get(&key)?.rules.clone()
    }

    pub fn attach(&self, key: Key, view: Output) {
        if let Some(context) = self.state.borrow_mut().contexts.get_mut(&key) {
            context.views.push(view);
            if context.applied != 0 {
                view.send(WebEvent::RulesApplied(context.applied));
            }
        }
    }

    pub fn detach(&self, key: Key, view: Output) {
        if let Some(context) = self.state.borrow_mut().contexts.get_mut(&key) {
            context.views.retain(|known| known.0 != view.0);
        }
    }

    /// The Space is gone. Its rules go with it.
    pub fn forget(&self, key: Key) {
        self.state.borrow_mut().contexts.remove(&key);
    }

    fn verify(&self, update: &RulesUpdate) -> Result<(Arc<Base>, Arc<Library>, Arc<Policy>)> {
        // WebKit blocks nothing without lists. Never take that for a choice.
        ensure!(
            update.valid() && !update.lists.is_empty(),
            "Invalid filter rules."
        );
        let state = self.state.borrow();
        let base = match &state.base {
            Some((hash, base)) if *hash == update.base => base.clone(),
            _ => load(&self.folder, &update.base)?,
        };
        let library = match &state.library {
            Some(library) => library.clone(),
            None => Library::open(&std::fs::read(&self.library)?)?,
        };
        let policy = Policy::new(base.clone(), library.clone(), &update.overlay)?;
        ensure!(policy.self_check(), "The rules failed their self-check.");
        Ok((base, library, policy))
    }

    /// Returns once pages of this key may open. Only a first start without
    /// any compiled lists waits for WebKit's compiler.
    pub async fn update(self: &Rc<Self>, key: Key, update: RulesUpdate) -> Result<()> {
        {
            let state = self.state.borrow();
            let known = state.contexts.get(&key);
            if known.is_some_and(|context| update.generation <= context.wanted) {
                return Ok(());
            }
            ensure!(
                known.is_some() || state.contexts.len() <= MAX_SPACE_KEYS,
                "Too many Spaces."
            );
        }
        let checked = self.verify(&update)?;
        let own = lists::private(&self.home, &update.overlay.rules).await?;
        let (complete, attached, pending) = {
            let state = self.state.borrow();
            let all = || state.contexts.values();
            let shared = |context: &Space| context.rules.as_ref().map(|r| r.shared.clone());
            (
                // Another Space may have these lists in use already.
                all()
                    .find(|context| !context.compiling && context.names == update.lists)
                    .and_then(shared),
                state
                    .contexts
                    .get(&key)
                    .and_then(shared)
                    .or_else(|| all().find_map(shared)),
                state
                    .contexts
                    .get(&key)
                    .is_some_and(|context| context.compiling && context.names == update.lists),
            )
        };
        let ready = match complete {
            Some(set) => Some(set),
            None => self.lists.load(&update.lists).await,
        };
        if let Some(set) = ready {
            self.install(key, &update, checked, set, own, false);
            self.applied(key);
            return Ok(());
        }
        let older = match attached {
            Some(set) => Some(set),
            None => self.lists.last().await,
        };
        let Some(set) = older else {
            let set = self.lists.compile(&update.lists).await?;
            self.install(key, &update, checked, set, own, false);
            self.applied(key);
            return Ok(());
        };
        self.install(key, &update, checked, set, own, true);
        if pending {
            // A switch must not wait for lists that are already on their way.
            self.applied(key);
        }
        if self.state.borrow_mut().jobs.insert(update.lists.clone()) {
            let gate = self.clone();
            glib::spawn_future_local(async move { gate.finish(update.lists).await });
        }
        Ok(())
    }

    fn install(
        &self,
        key: Key,
        update: &RulesUpdate,
        (base, library, policy): (Arc<Base>, Arc<Library>, Arc<Policy>),
        shared: Set,
        own: Set,
        compiling: bool,
    ) {
        let mut state = self.state.borrow_mut();
        state.base = Some((update.base.clone(), base.clone()));
        state.library = Some(library.clone());
        let context = state.contexts.entry(key).or_default();
        context.wanted = update.generation;
        context.names = update.lists.clone();
        context.compiling = compiling;
        context.rules = Some(Rules {
            policy,
            source: Rc::new((base, library, update.overlay.clone())),
            shared,
            own,
        });
    }

    fn applied(&self, key: Key) {
        if let Some(context) = self.state.borrow_mut().contexts.get_mut(&key) {
            context.applied();
        }
    }

    async fn finish(&self, names: Vec<String>) {
        let result = self.lists.compile(&names).await;
        let mut state = self.state.borrow_mut();
        state.jobs.remove(&names);
        if result.is_err() {
            eprintln!("WebKit couldn't compile the new lists. The old ones stay in use.");
        }
        // A context that chose other lists since then has its own compile.
        for context in state.contexts.values_mut() {
            if !context.compiling || context.names != names {
                continue;
            }
            context.compiling = false;
            match &result {
                Ok(set) => {
                    if let Some(rules) = &mut context.rules {
                        rules.shared = set.clone();
                    }
                    context.applied();
                }
                // Let the next update try again.
                Err(_) => context.names.clear(),
            }
        }
    }
}
