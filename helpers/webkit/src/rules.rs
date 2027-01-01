//! Only a verified rules file and a complete set of lists pass this gate.
//! A later update replaces them for new documents. If it can't be used, the
//! rules in use stay, because closing open pages would protect nobody.
use crate::{
    Output,
    lists::{self, Lists, Set},
};
use anyhow::{Context, Result, ensure};
use mellow_blocking::{Base, Flavor, Library, Policy, Target};
use mellow_surface::{LIBRARY, Overlay, RULES_DIR, RulesUpdate, WebEvent};
use std::{
    cell::RefCell,
    env,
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

#[derive(Default)]
struct State {
    /// The newest update that passed its checks, and the lists it names.
    wanted: u64,
    names: Vec<String>,
    /// Older lists are still attached while WebKit compiles those.
    compiling: bool,
    applied: u64,
    base: Option<(String, Arc<Base>)>,
    library: Option<Arc<Library>>,
    rules: Option<Rules>,
    views: Vec<Output>,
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

    pub fn current(&self) -> Option<Rules> {
        self.state.borrow().rules.clone()
    }

    pub fn attach(&self, view: Output) {
        let mut state = self.state.borrow_mut();
        state.views.push(view);
        if state.applied != 0 {
            view.send(WebEvent::RulesApplied(state.applied));
        }
    }

    pub fn detach(&self, view: Output) {
        self.state.borrow_mut().views.retain(|v| v.0 != view.0);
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

    /// Returns once pages may open. Only a first start without any compiled
    /// lists waits for WebKit's compiler.
    pub async fn update(self: &Rc<Self>, update: RulesUpdate) -> Result<()> {
        if update.generation <= self.state.borrow().wanted {
            return Ok(());
        }
        let checked = self.verify(&update)?;
        let own = lists::private(&self.home, &update.overlay.rules).await?;
        let (attached, same, compiling) = {
            let state = self.state.borrow();
            (
                state.rules.as_ref().map(|rules| rules.shared.clone()),
                state.names == update.lists,
                state.compiling,
            )
        };
        let ready = match &attached {
            Some(set) if same && !compiling => Some(set.clone()),
            // A switch must not wait for lists that are already on their way.
            Some(set) if same => {
                self.install(&update, checked, set.clone(), own);
                self.applied();
                return Ok(());
            }
            _ => self.lists.load(&update.lists).await,
        };
        let older = match ready {
            Some(set) => {
                self.install(&update, checked, set, own);
                self.state.borrow_mut().compiling = false;
                self.applied();
                return Ok(());
            }
            None => match attached {
                Some(set) => Some(set),
                None => self.lists.last().await,
            },
        };
        if let Some(set) = older {
            self.install(&update, checked, set, own);
            self.state.borrow_mut().compiling = true;
            let gate = self.clone();
            glib::spawn_future_local(async move { gate.finish(update.lists).await });
        } else {
            let set = self.lists.compile(&update.lists).await?;
            self.install(&update, checked, set, own);
            self.applied();
        }
        Ok(())
    }

    fn install(
        &self,
        update: &RulesUpdate,
        (base, library, policy): (Arc<Base>, Arc<Library>, Arc<Policy>),
        shared: Set,
        own: Set,
    ) {
        let mut state = self.state.borrow_mut();
        state.wanted = update.generation;
        state.names = update.lists.clone();
        state.base = Some((update.base.clone(), base.clone()));
        state.library = Some(library.clone());
        state.rules = Some(Rules {
            policy,
            source: Rc::new((base, library, update.overlay.clone())),
            shared,
            own,
        });
    }

    fn applied(&self) {
        let mut state = self.state.borrow_mut();
        if state.applied < state.wanted {
            state.applied = state.wanted;
            for view in &state.views {
                view.send(WebEvent::RulesApplied(state.applied));
            }
        }
    }

    async fn finish(&self, names: Vec<String>) {
        let result = self.lists.compile(&names).await;
        {
            let mut state = self.state.borrow_mut();
            // A newer choice of lists has its own compile.
            if state.names != names || !state.compiling {
                return;
            }
            match result {
                Ok(set) => {
                    state.compiling = false;
                    if let Some(rules) = &mut state.rules {
                        rules.shared = set;
                    }
                }
                Err(_) => {
                    eprintln!("WebKit couldn't compile the new lists. The old ones stay in use.");
                    // Let the next update try again.
                    state.names.clear();
                    state.compiling = false;
                    return;
                }
            }
        }
        self.applied();
    }
}
