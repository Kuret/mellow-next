//! One manager per running shell. It owns the files below `<data>/blocking`,
//! refreshes lists in the background and publishes compiled rules.
use crate::{
    Entry, FetchError, InUse, ListStatus, Preview, Ready, Selection, WebKitReady, catalog, fetch,
    fetch::{Document, Fetched, Fetcher, Origin, Part, Parts},
    schedule::{self, HOLD, Next, Timing},
    store::{self, Held, Seed, Set, Sets, State, Store, Stored, Tag, Text, digest},
    text,
    worker::{self, Compiler, Counts, Done, Input, Job, Output},
};
use anyhow::{Context, Result, anyhow, ensure};
use mellow_blocking::{CompileError, Flavor, LineError, Summary, Target, Trust};
use mellow_model::Id;
use rand::Rng;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, MutexGuard, Weak,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use tempfile::{NamedTempFile, TempDir};
use tokio::{
    runtime::Runtime,
    sync::{Semaphore, mpsc, watch},
    task::{JoinSet, spawn_blocking},
};

/// Limits for all lists that are on, together. The compiler has the same.
const TOTAL_BYTES: u64 = 64 * 1024 * 1024;
const TOTAL_RULES: u64 = 500_000;
const PARALLEL: usize = 4;
const HOURLY: Duration = Duration::from_secs(3600);
/// One list with everything it includes.
const DOWNLOAD: Duration = Duration::from_secs(300);
const STATE: &str = "state.json";
const SETS: &str = "current.json";
const REFUSED: usize = 16;
const DAY: i64 = 24 * 3600;
/// An engine that was not used for this long compiles again when it is.
const UNUSED: i64 = 30 * DAY;

/// What a test replaces.
pub(crate) struct Setup {
    pub fetcher: Fetcher,
    pub compiler: Compiler,
    pub limit: Duration,
    pub clock: Arc<dyn Fn() -> i64 + Send + Sync>,
    pub first_check: Duration,
    pub catalog: Vec<Entry>,
}

impl Setup {
    fn new(compiler: Compiler) -> Self {
        Self {
            fetcher: Fetcher::default(),
            compiler,
            limit: worker::LIMIT,
            clock: Arc::new(|| {
                let now = SystemTime::now().duration_since(UNIX_EPOCH);
                now.unwrap_or_default().as_secs() as i64
            }),
            first_check: Duration::from_secs(rand::thread_rng().gen_range(60..=90)),
            catalog: catalog().to_vec(),
        }
    }
}

/// Lists, updates and compiled rules for this device.
///
/// Open one per running shell and share it between all Spaces. What differs
/// per Space travels in an overlay and never comes here: these files are not
/// encrypted. Dropping the manager stops its downloads and compiler.
pub struct Manager {
    inner: Arc<Inner>,
    runtime: Option<Runtime>,
}

struct Inner {
    store: Store,
    seed: Seed,
    setup: Setup,
    stop: AtomicBool,
    shared: Mutex<Shared>,
    /// Held while something compiles, so that two callers do it once.
    building: Mutex<()>,
    generation: watch::Sender<u64>,
    commands: mpsc::UnboundedSender<Command>,
}

#[derive(Default)]
struct Shared {
    /// None until the shell has said what it wants.
    selection: Option<Selection>,
    state: State,
    sets: Sets,
    /// Flavours that an engine asked for since the start.
    used: BTreeMap<String, Use>,
    /// Inputs that could not be compiled, by flavour.
    failed: BTreeMap<String, String>,
    updating: BTreeSet<String>,
    metered: bool,
    offline: bool,
    /// Names in `rules/` and how many guards hold each.
    held: BTreeMap<String, usize>,
    /// Shipped texts that turned out to be damaged.
    damaged: BTreeSet<String>,
}

#[derive(Clone)]
struct Use {
    output: Output,
    target: Target,
    rules: String,
}

enum Command {
    /// The selection changed. These lists were switched on.
    Selected(Vec<String>),
    Update(bool),
    Network,
    Compile,
    Clean,
    /// Answer when nothing is left to do.
    #[cfg(test)]
    Idle(std::sync::mpsc::Sender<()>),
}

/// A list that is on.
#[derive(Clone)]
struct Item {
    id: String,
    url: String,
    origin: Origin,
    trusted: bool,
    stop: bool,
    hours: Option<u32>,
}

/// The text to use for a list.
struct Copy {
    path: PathBuf,
    text: Text,
    at: i64,
    shipped: bool,
}

/// A text that passed: packed on disk, its counts and its bad lines.
type Inspected = (NamedTempFile, Counts, Vec<(u32, String)>);

impl Manager {
    /// `dir` is the app's data folder on this device; the manager keeps its
    /// files in `blocking` below it. `seed` is the shipped folder, see
    /// [`crate::shipped`]. Never waits for the network.
    ///
    /// Open one manager per folder in a process and share it. Opening fails
    /// while another manager has this folder, when the shipped lists
    /// are missing and, on a desktop, when [`crate::worker`] was not called.
    pub fn open(dir: &Path, seed: &Path) -> Result<Arc<Self>> {
        Self::with(dir, seed, Setup::new(Compiler::platform()?))
    }

    /// Compiles on a thread instead of in a process. For tests of other
    /// crates, which have no `main` of their own.
    #[doc(hidden)]
    pub fn open_on_thread(dir: &Path, seed: &Path) -> Result<Arc<Self>> {
        let compiler = Compiler::thread(Arc::new(worker::Core));
        Self::with(dir, seed, Setup::new(compiler))
    }

    pub(crate) fn with(dir: &Path, seed: &Path, setup: Setup) -> Result<Arc<Self>> {
        let store = Store::open(dir)?;
        let state: State = store.load(STATE);
        let sets: Sets = store.load(SETS);
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .thread_name("filter lists")
            .enable_all()
            .build()?;
        let (commands, receiver) = mpsc::unbounded_channel();
        let inner = Arc::new(Inner {
            seed: Seed::open(seed)?,
            setup,
            stop: AtomicBool::new(false),
            building: Mutex::default(),
            generation: watch::channel(sets.generation).0,
            commands,
            shared: Mutex::new(Shared {
                state,
                sets,
                ..Shared::default()
            }),
            store,
        });
        inner.prune(&mut inner.lock());
        runtime.spawn(run(inner.clone(), receiver));
        Ok(Arc::new(Self {
            inner,
            runtime: Some(runtime),
        }))
    }

    /// Call this before the first [`Manager::current`] and after each change.
    /// Lists that were just switched on are downloaded at once. The text of
    /// a removed source is deleted.
    pub fn select(&self, selection: Selection) {
        let mut shared = self.inner.lock();
        let before: BTreeSet<_> = self.inner.items(&shared).into_iter().map(key).collect();
        let first = shared.selection.is_none();
        let kept: BTreeSet<_> = selection
            .sources
            .iter()
            .map(|(id, _)| id.to_string())
            .collect();
        let removed: Vec<_> = shared
            .state
            .lists
            .keys()
            .filter(|id| Id::parse_str(id).is_ok() && !kept.contains(*id))
            .cloned()
            .collect();
        for id in removed {
            shared.state.lists.remove(&id);
            let _ = self.inner.store.forget(&id);
        }
        shared.selection = Some(selection);
        let _ = self.inner.store.save(STATE, &shared.state);
        // What was on when the shell started waits for the first check.
        let new = self.inner.items(&shared).into_iter();
        let new = new.filter(|item| !first && !before.contains(&key(item.clone())));
        let new = new.map(|item| item.id).collect();
        drop(shared);
        self.inner.send(Command::Selected(new));
    }

    /// The last good rules, otherwise the shipped ones. The first call for an
    /// engine compiles them, which can take seconds, so stay off the UI
    /// thread. After that it returns at once, also while newer rules are
    /// being compiled.
    ///
    /// Use [`Manager::take`] for a helper that will open the file.
    pub fn current(&self, target: Target) -> Result<Ready> {
        Ok(self.take(target)?.0)
    }

    /// Like `current`, with a guard. The file is not deleted while the guard
    /// lives, so keep it as long as a helper may open the file.
    pub fn take(&self, target: Target) -> Result<(Ready, InUse)> {
        self.ready(Output::Rules, target)
    }

    /// A helper, or this device, could not use this file from `take` or
    /// `current`. They return the one before it from now on, or else rules
    /// made from the shipped lists, with a higher generation. An intact file
    /// with this hash is never offered again; a damaged one is compiled
    /// again. An unknown hash changes nothing.
    ///
    /// The hash of a file from [`Manager::ladybird`] works too, and for
    /// WebKit any hash in [`WebKitReady::lists`].
    pub fn refuse(&self, target: Target, sha256: &str) {
        for output in [Output::Rules, Output::Text, Output::WebKit] {
            self.inner.refuse(&slot(output, target), sha256);
        }
    }

    /// The lists that are on, with `rules`, as content rule lists for
    /// WebKit. Returns the last good set at once, also when `rules` changed,
    /// and converts in the background; then [`Manager::subscribe`] gives a
    /// higher generation. Only the first call for a target converts first.
    ///
    /// `rules` are the owner's rules from the ordinary stream. **Never pass
    /// the rules of an isolated or protected Space.** These files are shared
    /// and not encrypted.
    pub fn webkit(&self, target: Target, rules: &str) -> Result<(WebKitReady, InUse)> {
        let (set, guard) = self.inner.obtain(Use {
            output: Output::WebKit,
            target,
            rules: rules.to_owned(),
        })?;
        let names = set.files.iter();
        let names = names.filter_map(|(name, _)| name.strip_suffix(".json"));
        let ready = WebKitReady {
            generation: set.generation,
            dir: self.inner.store.rules(),
            lists: names.map(str::to_owned).collect(),
        };
        Ok((ready, guard))
    }

    /// The text that Ladybird's own blocker reads. The same promises as
    /// [`Manager::take`].
    pub fn ladybird(&self, target: Target) -> Result<(Ready, InUse)> {
        self.ready(Output::Text, target)
    }

    fn ready(&self, output: Output, target: Target) -> Result<(Ready, InUse)> {
        let (set, guard) = self.inner.obtain(Use {
            output,
            target,
            rules: String::new(),
        })?;
        let (name, _) = set.files.first().context("There are no rules.")?;
        let ready = Ready {
            generation: set.generation,
            path: self.inner.store.rules().join(name),
            sha256: set.sha256,
        };
        Ok((ready, guard))
    }

    /// Check for new versions. `force` is the owner's **Update now**: it
    /// ignores the intervals and a metered network.
    pub fn update(&self, force: bool) {
        self.inner.send(Command::Update(force));
    }

    /// Track connectivity. Without a network nothing starts by itself. On a
    /// metered one a list may become seven days old.
    pub fn network(&self, metered: bool, online: bool) {
        let mut shared = self.inner.lock();
        shared.metered = metered;
        let back = shared.offline && online;
        shared.offline = !online;
        drop(shared);
        if back {
            self.inner.send(Command::Network);
        }
    }

    /// Download and inspect a list without adding it.
    pub async fn preview(&self, url: &str, trust: Trust) -> Result<Preview, FetchError> {
        let url = fetch::address(url)?;
        let inner = self.inner.clone();
        let runtime = self.runtime.as_ref().ok_or(FetchError::Offline)?;
        // The caller may run on another executor than tokio's.
        let task = runtime.spawn(async move {
            let nothing = Parts::new();
            let fetch = inner.setup.fetcher.list(&url, Origin::Owner, &nothing);
            let found = tokio::time::timeout(DOWNLOAD, fetch).await;
            let Fetched::New(document) = found.map_err(|_| FetchError::Offline)?? else {
                return Err(FetchError::NotAList);
            };
            spawn_blocking(move || inner.describe(url.as_str(), &document.text, trust))
                .await
                .map_err(|_| FetchError::NotAList)?
        });
        task.await.map_err(|_| FetchError::Offline)?
    }

    /// The state of every list in the catalogue and of every source.
    pub fn status(&self) -> Vec<ListStatus> {
        self.inner.status()
    }

    /// The value is the newest generation. It rises when better rules are
    /// ready for an engine that is in use.
    pub fn subscribe(&self) -> watch::Receiver<u64> {
        self.inner.generation.subscribe()
    }
}

impl Drop for Manager {
    /// Another manager can open the folder as soon as this returns.
    fn drop(&mut self) {
        self.inner.stop.store(true, Ordering::Relaxed);
        let _shared = self.inner.lock();
        self.inner.store.close();
        if let Some(runtime) = self.runtime.take() {
            runtime.shutdown_background();
        }
    }
}

/// What makes a list a different one.
fn key(item: Item) -> (String, String) {
    (item.id, item.url)
}

fn slot(output: Output, target: Target) -> String {
    let flavor = match target.flavor {
        Flavor::Chromium => "chromium",
        Flavor::Gecko => "gecko",
        Flavor::WebKit => "webkit",
        Flavor::Ladybird => "ladybird",
    };
    let mobile = if target.mobile { "-mobile" } else { "" };
    let output = match output {
        Output::Inspect | Output::Rules => "",
        Output::Text => "-text",
        Output::WebKit => "-lists",
    };
    format!("{flavor}{mobile}{output}")
}

impl Inner {
    fn lock(&self) -> MutexGuard<'_, Shared> {
        // No invariant spans a panic: every change ends with the last write.
        self.shared
            .lock()
            .unwrap_or_else(|error| error.into_inner())
    }
    fn now(&self) -> i64 {
        (self.setup.clock)()
    }
    fn send(&self, command: Command) {
        let _ = self.commands.send(command);
    }

    /// The lists that are on. Our defaults come first, so that they stay when
    /// everything together is too large.
    fn items(&self, shared: &Shared) -> Vec<Item> {
        let on = |entry: &Entry| match &shared.selection {
            Some(selection) => selection.lists.contains(&entry.id),
            None => entry.on,
        };
        let entries = self.setup.catalog.iter().filter(|entry| on(entry));
        let (first, rest): (Vec<_>, Vec<_>) = entries.partition(|entry| entry.on);
        let entries = first.into_iter().chain(rest).map(|entry| Item {
            id: entry.id.clone(),
            url: entry.url.clone(),
            origin: Origin::Catalog,
            trusted: entry.trusted,
            stop: entry.stop,
            hours: Some(entry.hours),
        });
        let sources = shared.selection.iter().flat_map(|all| &all.sources);
        let sources = sources.filter(|(_, source)| source.on);
        let sources = sources.map(|(id, source)| Item {
            id: id.to_string(),
            url: source.url.clone(),
            origin: Origin::Owner,
            trusted: source.trusted,
            stop: false,
            hours: None,
        });
        entries.chain(sources).collect()
    }

    /// The newest of our own copy and the shipped one.
    fn copy(&self, shared: &Shared, id: &str, url: &str) -> Option<Copy> {
        let seed = self
            .seed
            .lists
            .get(id)
            .filter(|_| !shared.damaged.contains(id));
        let seed = seed.map(|list| Copy {
            path: self.seed.list(id),
            text: Text {
                sha256: list.sha256.clone(),
                bytes: list.bytes,
                rules: list.rules,
                hours: None,
            },
            at: list.fetched,
            shipped: true,
        });
        let stored = shared.state.lists.get(id).filter(|list| list.url == url);
        let own = stored.and_then(|list| {
            let path = self.store.list(id);
            let copy = Copy {
                text: list.text.clone()?,
                at: list.checked?,
                shipped: false,
                path,
            };
            copy.path.is_file().then_some(copy)
        });
        match (own, seed) {
            (Some(own), Some(seed)) if own.at >= seed.at => Some(own),
            (own, None) => own,
            (_, seed) => seed,
        }
    }

    /// The copies that go into a compile, and the lists that do not fit.
    fn copies(&self, shared: &Shared) -> (Vec<(Item, Copy)>, Vec<String>) {
        let (mut bytes, mut rules) = (0, 0);
        let (mut all, mut left) = (Vec::new(), Vec::new());
        for item in self.items(shared) {
            let Some(copy) = self.copy(shared, &item.id, &item.url) else {
                continue;
            };
            let more = (bytes + copy.text.bytes, rules + u64::from(copy.text.rules));
            if more.0 > TOTAL_BYTES || more.1 > TOTAL_RULES {
                left.push(item.id);
                continue;
            }
            (bytes, rules) = more;
            all.push((item, copy));
        }
        (all, left)
    }

    fn inputs(&self, shared: &Shared, wanted: &Use, shipped: bool) -> (Vec<Input>, String) {
        let copies = if shipped {
            let entries = self.setup.catalog.iter().filter(|entry| entry.seed);
            let copies = entries.filter_map(|entry| {
                let list = self.seed.lists.get(&entry.id)?;
                Some(Input {
                    id: entry.id.clone(),
                    path: self.seed.list(&entry.id),
                    sha256: list.sha256.clone(),
                    trusted: entry.trusted,
                    stop: entry.stop,
                })
            });
            copies
                .filter(|input| !shared.damaged.contains(&input.id))
                .collect()
        } else {
            let copies = self.copies(shared).0.into_iter();
            let copies = copies.map(|(item, copy)| Input {
                id: item.id,
                path: copy.path,
                sha256: copy.text.sha256,
                trusted: item.trusted,
                stop: item.stop,
            });
            copies.collect::<Vec<_>>()
        };
        let mut text = format!(
            "{}\n{}\n",
            mellow_blocking::FORMAT,
            digest(wanted.rules.as_bytes())
        );
        for input in &copies {
            let Input {
                id,
                sha256,
                trusted,
                stop,
                ..
            } = input;
            text += &format!("{id} {sha256} {trusted} {stop}\n");
        }
        (copies, digest(text.as_bytes()))
    }

    /// The set to hand out: complete, and made by this version's compiler.
    fn usable(&self, shared: &Shared, slot: &str) -> Option<Set> {
        let slot = shared.sets.targets.get(slot)?;
        let complete = |set: &&Set| {
            set.format == mellow_blocking::FORMAT
                && set.files.iter().all(|(name, size)| {
                    fs::metadata(self.store.rules().join(name))
                        .is_ok_and(|file| file.is_file() && file.len() == *size)
                })
        };
        let sets = [&slot.current, &slot.previous];
        sets.into_iter().flatten().find(complete).cloned()
    }

    /// All engines together take about 115 MB, see `store.rs`. Give up those that no engine
    /// uses any longer, and sets that this version cannot read.
    fn prune(&self, shared: &mut Shared) {
        let now = self.now();
        let slots = &mut shared.sets.targets;
        let before = slots.len();
        slots.retain(|_, slot| now - slot.used < UNUSED);
        let mut changed = slots.len() != before;
        for slot in slots.values_mut() {
            for set in [&mut slot.current, &mut slot.previous] {
                let old = |set: &mut Set| set.format != mellow_blocking::FORMAT;
                changed |= set.take_if(old).is_some();
            }
        }
        if changed {
            let _ = self.store.save(SETS, &shared.sets);
        }
        self.clean(shared);
    }

    fn obtain(self: &Arc<Self>, wanted: Use) -> Result<(Set, InUse)> {
        let name = slot(wanted.output, wanted.target);
        let find = || {
            let mut shared = self.lock();
            shared.used.insert(name.clone(), wanted.clone());
            let set = self.usable(&shared, &name)?;
            let stale = shared.selection.is_some() && {
                let inputs = self.inputs(&shared, &wanted, false).1;
                set.inputs != inputs && shared.failed.get(&name) != Some(&inputs)
            };
            if stale {
                self.send(Command::Compile);
            }
            let now = self.now();
            let sets = &mut shared.sets;
            if let Some(slot) = sets.targets.get_mut(&name)
                && (now - slot.used).abs() >= DAY
            {
                slot.used = now;
                let _ = self.store.save(SETS, sets);
            }
            let guard = self.guard(&mut shared, &set);
            Some((set, guard))
        };
        if let Some(found) = find() {
            return Ok(found);
        }
        let _building = self.building.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(found) = find() {
            return Ok(found);
        }
        let own = self.build(&name, &wanted, false);
        if let Err(error) = own {
            // The lists that came with the app always compiled before.
            self.build(&name, &wanted, true).map_err(|_| error)?;
        }
        find().context("The compiled filter rules are missing.")
    }

    fn guard(self: &Arc<Self>, shared: &mut Shared, set: &Set) -> InUse {
        let names: Vec<_> = set.files.iter().map(|(name, _)| name.clone()).collect();
        for name in &names {
            *shared.held.entry(name.clone()).or_default() += 1;
        }
        let inner: Weak<Self> = Arc::downgrade(self);
        InUse(Box::new(move || {
            let Some(inner) = inner.upgrade() else { return };
            let mut shared = inner.lock();
            for name in &names {
                if let Some(count) = shared.held.get_mut(name) {
                    *count -= 1;
                }
            }
            shared.held.retain(|_, count| *count > 0);
            drop(shared);
            inner.send(Command::Clean);
        }))
    }

    /// Compile one flavour and publish it. The caller holds `building`.
    fn build(&self, name: &str, wanted: &Use, shipped: bool) -> Result<()> {
        let start = Instant::now();
        let mut result = Err(anyhow!("The filter lists are damaged."));
        // Each round can find damaged texts, and then does without them.
        for _ in 0..3 {
            let (inputs, digest) = self.inputs(&self.lock(), wanted, shipped);
            let job = Job::new(wanted.output, wanted.target, inputs, wanted.rules.clone());
            let done =
                self.setup
                    .compiler
                    .run(job, &self.store.rules(), self.setup.limit, &self.stop);
            result = match done {
                Ok(Done::Damaged(ids)) => {
                    self.lost(&ids);
                    continue;
                }
                Ok(Done::Files(dir, names)) => self.publish(name, &dir, &names, digest.clone()),
                Ok(Done::Counts(..)) => Err(anyhow!("The compiler gave another answer.")),
                Err(error) => Err(error),
            };
            if result.is_err() && !shipped {
                self.lock().failed.insert(name.to_owned(), digest);
            }
            break;
        }
        let mut shared = self.lock();
        shared.state.compiled.insert(
            name.to_owned(),
            store::Timing {
                milliseconds: start.elapsed().as_millis() as u64,
                at: self.now(),
                error: result.as_ref().err().map(ToString::to_string),
            },
        );
        let _ = self.store.save(STATE, &shared.state);
        result
    }

    /// Texts that do not match their checksum. Use the shipped ones, and
    /// download our own again.
    fn lost(&self, ids: &[String]) {
        let mut shared = self.lock();
        for id in ids {
            let own = shared.state.lists.get_mut(id).and_then(|list| {
                list.files.clear();
                list.retry = None;
                list.text.take()
            });
            if own.is_none() {
                shared.damaged.insert(id.clone());
            }
        }
        let _ = self.store.save(STATE, &shared.state);
    }

    fn publish(&self, name: &str, dir: &TempDir, names: &[String], inputs: String) -> Result<()> {
        let rules = self.store.rules();
        let mut files = Vec::new();
        for file in names {
            let bytes = fs::read(dir.path().join(file))?;
            let stem = file.split('.').next().unwrap_or_default();
            ensure!(digest(&bytes) == stem, "A compiled file was damaged.");
            files.push((file.clone(), bytes.len() as u64));
        }
        let sha256 = match names {
            [one] => one.split('.').next().unwrap_or_default().to_owned(),
            all => digest(all.join("\n").as_bytes()),
        };
        let mut shared = self.lock();
        self.store.ours()?;
        let shared = &mut *shared;
        shared.failed.remove(name);
        let slot = shared.sets.targets.entry(name.to_owned()).or_default();
        ensure!(
            !slot.refused.contains(&sha256),
            "A helper refused these rules before."
        );
        for (file, _) in &files {
            let target = rules.join(file);
            // An intact file with this name holds the same bytes, and Windows
            // does not replace a file that a helper has open.
            let same = fs::read(&target).is_ok_and(|old| file.starts_with(&digest(&old)));
            if !same {
                fs::rename(dir.path().join(file), target)?;
            }
        }
        #[cfg(unix)]
        fs::File::open(&rules)?.sync_all()?;
        let same = |set: &Set| set.sha256 == sha256 && set.format == mellow_blocking::FORMAT;
        if let Some(set) = slot.current.as_mut().filter(|set| same(set)) {
            // Only a comment changed.
            set.inputs = inputs;
        } else {
            shared.sets.generation += 1;
            let set = Set {
                generation: shared.sets.generation,
                sha256,
                inputs,
                format: mellow_blocking::FORMAT.into(),
                files,
            };
            slot.previous = slot.current.replace(set);
            slot.used = self.now();
        }
        // Written last. Until then a restart finds the earlier set.
        self.store.save(SETS, &shared.sets)?;
        self.generation.send_replace(shared.sets.generation);
        self.clean(shared);
        Ok(())
    }

    fn refuse(&self, name: &str, sha256: &str) {
        let mut shared = self.lock();
        let shared = &mut *shared;
        let Some(slot) = shared.sets.targets.get_mut(name) else {
            return;
        };
        // A set has one file, except for WebKit.
        let named = |set: &mut Set| {
            let mut stems = set.files.iter().map(|(file, _)| file.split('.').next());
            stems.any(|stem| stem == Some(sha256))
        };
        let Some(set) = slot.current.take_if(named) else {
            if slot.previous.take_if(named).is_some() {
                let _ = self.store.save(SETS, &shared.sets);
            }
            return;
        };
        let intact = set.files.iter().all(|(file, _)| {
            fs::read(self.store.rules().join(file))
                .is_ok_and(|bytes| file.starts_with(&digest(&bytes)))
        });
        if intact {
            // Compiling these lists again would give the same file.
            slot.refused.push(set.sha256.clone());
            let extra = slot.refused.len().saturating_sub(REFUSED);
            slot.refused.drain(..extra);
            shared.failed.insert(name.to_owned(), set.inputs);
        } else {
            for (file, _) in &set.files {
                let _ = fs::remove_file(self.store.rules().join(file));
            }
        }
        if let Some(mut previous) = slot.previous.take() {
            // Helpers only move to a higher generation.
            shared.sets.generation += 1;
            previous.generation = shared.sets.generation;
            slot.current = Some(previous);
        }
        let _ = self.store.save(SETS, &shared.sets);
        self.generation.send_replace(shared.sets.generation);
    }

    /// Delete compiled files that are neither in a set nor held by a guard.
    /// Looks only at our own kinds of files in `rules/`.
    fn clean(&self, shared: &Shared) {
        if self.store.ours().is_err() {
            return;
        }
        let slots = shared.sets.targets.values();
        let sets = slots
            .flat_map(|slot| [&slot.current, &slot.previous])
            .flatten();
        let mut keep: BTreeSet<&str> = shared.held.keys().map(String::as_str).collect();
        keep.extend(
            sets.flat_map(|set| &set.files)
                .map(|(name, _)| name.as_str()),
        );
        let Ok(entries) = fs::read_dir(self.store.rules()) else {
            return;
        };
        for entry in entries.flatten() {
            let name = entry.file_name();
            let Some(name) = name.to_str() else { continue };
            let ours = name.split_once('.').is_some_and(|(stem, kind)| {
                stem.len() == 64
                    && stem.bytes().all(|c| c.is_ascii_hexdigit())
                    && matches!(kind, "rules" | "txt" | "json")
            });
            if ours && !keep.contains(name) {
                // Windows refuses this for an open file. Try again later.
                let _ = fs::remove_file(entry.path());
            }
        }
    }

    fn status(&self) -> Vec<ListStatus> {
        let shared = self.lock();
        let left = self.copies(&shared).1;
        let status = |id: String, url: &str| {
            let copy = self.copy(&shared, &id, url);
            let stored = shared.state.lists.get(&id).filter(|list| list.url == url);
            let error = stored.and_then(|list| list.error);
            ListStatus {
                rules: copy.as_ref().map_or(0, |copy| copy.text.rules),
                updated: copy.filter(|copy| !copy.shipped).map(|copy| copy.at),
                updating: shared.updating.contains(&id),
                error: error.or_else(|| left.contains(&id).then_some(FetchError::TooLarge)),
                id,
            }
        };
        let entries = self.setup.catalog.iter();
        let entries = entries.map(|entry| status(entry.id.clone(), &entry.url));
        let sources = shared.selection.iter().flat_map(|all| &all.sources);
        let sources = sources.map(|(id, source)| status(id.to_string(), &source.url));
        entries.chain(sources).collect()
    }

    fn timing(&self, shared: &Shared, item: &Item) -> Timing {
        let copy = self.copy(shared, &item.id, &item.url);
        let stored = shared.state.lists.get(&item.id);
        let stored = stored.filter(|list| list.url == item.url);
        let own = copy.as_ref().and_then(|copy| copy.text.hours);
        Timing {
            hours: item.hours.or(own).unwrap_or(120),
            at: copy.map(|copy| copy.at),
            retry: stored.and_then(|list| list.retry),
            planned: stored.and_then(|list| list.planned),
        }
    }

    /// Our record of a list. A source with a new address starts again.
    fn record<'a>(&self, shared: &'a mut Shared, item: &Item) -> &'a mut Stored {
        let list = shared.state.lists.entry(item.id.clone()).or_default();
        if list.url != item.url {
            *list = Stored {
                url: item.url.clone(),
                ..Stored::default()
            };
        }
        list
    }

    /// The lists to refresh now, and the time of the next one.
    fn due(&self) -> (Vec<Item>, Option<i64>) {
        let mut shared = self.lock();
        let (mut now, mut soonest) = (Vec::new(), None);
        if shared.offline {
            return (now, soonest);
        }
        let time = self.now();
        let mut at = |next: i64| soonest = Some(soonest.map_or(next, |s: i64| s.min(next)));
        let mut planned = false;
        for item in self.items(&shared) {
            match schedule::next(&self.timing(&shared, &item), time, shared.metered) {
                Next::Now => now.push(item),
                Next::At(next) => at(next),
                Next::Plan => {
                    let start = schedule::spread(time);
                    self.record(&mut shared, &item).planned = Some(start);
                    planned = true;
                    at(start);
                }
            }
        }
        if planned {
            let _ = self.store.save(STATE, &shared.state);
        }
        (now, soonest)
    }

    /// More refreshes will start within minutes. One compile is enough.
    fn more_to_come(&self) -> bool {
        let shared = self.lock();
        let now = self.now();
        !shared.offline
            && self.items(&shared).iter().any(|item| {
                let timing = self.timing(&shared, item);
                timing.planned.is_some()
                    && matches!(schedule::next(&timing, now, shared.metered),
                        Next::At(at) if Some(at) == timing.planned)
            })
    }

    /// The files of our copy, if all of them are still intact.
    fn known(&self, item: &Item) -> Parts {
        let stored = {
            let shared = self.lock();
            let list = shared.state.lists.get(&item.id);
            list.filter(|list| list.url == item.url).cloned()
        };
        let read = || {
            let Stored { text, files, .. } = stored?;
            let mut texts = self.store.read_parts(&item.id).unwrap_or_default();
            if texts.is_empty() && files.len() == 1 {
                let text = store::read_list(&self.store.list(&item.id), &text?.sha256).ok()?;
                texts.insert(files.keys().next()?.clone(), text);
            }
            let parts = files.into_iter().map(|(url, tag)| {
                let text = texts.remove(&url)?;
                let etag = tag.etag;
                (digest(text.as_bytes()) == tag.sha256).then_some((url, Part { etag, text }))
            });
            parts.collect::<Option<Parts>>()
        };
        read().unwrap_or_default()
    }

    /// Returns whether the text in use changed.
    async fn refresh(self: Arc<Self>, item: Item) -> bool {
        let result = self.clone().download(&item).await;
        let mut shared = self.lock();
        shared.updating.remove(&item.id);
        let now = self.now();
        let list = self.record(&mut shared, &item);
        list.planned = None;
        list.error = result.as_ref().err().copied();
        match result {
            Ok(_) => {
                list.checked = Some(now);
                list.failures = 0;
                list.retry = None;
                list.held = None;
            }
            Err(FetchError::Shrunk) => {
                let held = list.held.as_ref().map_or(now, |held| held.at);
                list.retry = Some(schedule::spread(held + HOLD));
            }
            Err(_) => {
                list.failures = list.failures.saturating_add(1);
                list.retry = Some(schedule::retry(now, list.failures));
            }
        }
        let _ = self.store.save(STATE, &shared.state);
        result.unwrap_or(false)
    }

    async fn download(self: Arc<Self>, item: &Item) -> Result<bool, FetchError> {
        let url = fetch::address(&item.url)?;
        let (this, list) = (self.clone(), item.clone());
        let known = spawn_blocking(move || this.known(&list))
            .await
            .unwrap_or_default();
        let fetch = self.setup.fetcher.list(&url, item.origin, &known);
        let found = tokio::time::timeout(DOWNLOAD, fetch).await;
        match found.map_err(|_| FetchError::Offline)?? {
            Fetched::Unchanged => Ok(false),
            Fetched::New(document) => {
                let item = item.clone();
                spawn_blocking(move || self.accept(&item, document))
                    .await
                    .map_err(|_| FetchError::NotAList)?
            }
        }
    }

    /// Count the rules of a text in the compiler process.
    fn inspect(
        &self,
        id: &str,
        text: &str,
        trusted: bool,
        stop: bool,
    ) -> Result<Inspected, FetchError> {
        // Our own disk or compiler failed. The old copy stays.
        let file = store::pack(&self.store.lists(), text.as_bytes());
        let file = file.map_err(|_| FetchError::NotAList)?;
        let input = Input {
            id: id.to_owned(),
            path: file.path().to_owned(),
            sha256: digest(text.as_bytes()),
            trusted,
            stop,
        };
        let target = Target {
            flavor: Flavor::Chromium,
            mobile: false,
        };
        let job = Job::new(Output::Inspect, target, vec![input], String::new());
        let rules = self.store.rules();
        let done = self
            .setup
            .compiler
            .run(job, &rules, self.setup.limit, &self.stop);
        let (counts, errors) = match done {
            Ok(Done::Counts(counts, errors)) => (counts, errors),
            Err(ref error)
                if let Some(CompileError::Directive { id: source, line }) =
                    error.downcast_ref()
                    && source == id
                    && *line > 0 =>
            {
                return Err(FetchError::Directive { line: *line });
            }
            _ => return Err(FetchError::NotAList),
        };
        let lines = text::rules(text).count() as u64;
        let usable = u64::from(counts.usable());
        if usable == 0 || usable * 2 < lines {
            return Err(FetchError::NotAList);
        }
        Ok((file, counts, errors))
    }

    fn accept(&self, item: &Item, document: Document) -> Result<bool, FetchError> {
        let Document { text, parts } = document;
        let (file, counts, _) = self.inspect(&item.id, &text, item.trusted, item.stop)?;
        let rules = counts.usable();
        let bytes = text.len() as u64;
        let sha256 = digest(text.as_bytes());

        let mut shared = self.lock();
        let items = self.items(&shared);
        if !items
            .iter()
            .any(|one| one.id == item.id && one.url == item.url)
        {
            // Switched off or changed meanwhile.
            return Ok(false);
        }
        let old = self.copy(&shared, &item.id, &item.url);
        if let Some(old) = old.as_ref().filter(|_| item.origin == Origin::Catalog)
            && u64::from(rules) * 2 < u64::from(old.text.rules)
        {
            let now = self.now();
            let list = self.record(&mut shared, item);
            let agrees = |held: &Held| {
                now - held.at >= HOLD && u64::from(rules) * 2 >= u64::from(held.rules)
            };
            if !list.held.as_ref().is_some_and(agrees) {
                // Keep the first moment, unless it is even smaller by now.
                if list.held.as_ref().is_none_or(|held| now - held.at >= HOLD) {
                    list.held = Some(Held { rules, at: now });
                }
                return Err(FetchError::Shrunk);
            }
        }
        let others = self.copies(&shared).0.into_iter();
        let others = others.filter(|(one, _)| one.id != item.id);
        let total = others.fold((bytes, u64::from(rules)), |(bytes, rules), (_, copy)| {
            (bytes + copy.text.bytes, rules + u64::from(copy.text.rules))
        });
        if total.0 > TOTAL_BYTES || total.1 > TOTAL_RULES {
            return Err(FetchError::TooLarge);
        }

        let files = parts.iter().map(|(url, part)| {
            let sha256 = digest(part.text.as_bytes());
            let etag = part.etag.clone();
            (url.clone(), Tag { etag, sha256 })
        });
        let files = files.collect();
        let single = parts.len() == 1 && parts.values().all(|part| part.text == text);
        let texts = parts
            .into_iter()
            .map(|(url, part)| (url, part.text))
            .collect();
        self.store
            .accept(&item.id, file, (!single).then_some(&texts))
            .map_err(|_| FetchError::NotAList)?;
        let changed = old.is_none_or(|old| old.text.sha256 != sha256);
        let list = self.record(&mut shared, item);
        list.files = files;
        list.text = Some(Text {
            sha256,
            bytes,
            rules,
            hours: text::expires(&text),
        });
        Ok(changed)
    }

    fn describe(&self, url: &str, text: &str, trust: Trust) -> Result<Preview, FetchError> {
        let (_, counts, errors) = self.inspect("preview", text, trust == Trust::Trusted, false)?;
        let home = text::field(text, "Homepage");
        let home = home.and_then(mellow_address::parse_web);
        let title = text::field(text, "Title").map(|title| text::line(title, 100));
        let title = title.filter(|title| !title.is_empty()).unwrap_or_else(|| {
            // The address without its query, for a list without a name.
            let plain = url.trim_start_matches("https://");
            text::line(plain.split('?').next().unwrap_or_default(), 100)
        });
        Ok(Preview {
            url: url.to_owned(),
            title,
            home: home.map(String::from),
            bytes: text.len() as u64,
            summary: Summary {
                network: counts.network,
                cosmetic: counts.cosmetic,
                scriptlets: counts.scriptlets,
                needs_trust: counts.needs_trust,
                unsupported: counts.unsupported,
                errors: errors
                    .into_iter()
                    .map(|(line, reason)| LineError { line, reason })
                    .collect(),
            },
            sample: text::rules(text)
                .take(20)
                .map(|rule| text::line(rule, 300))
                .collect(),
        })
    }

    /// Bring every flavour in use up to date, one after the other.
    fn compile_used(&self) {
        let used = self.lock().used.clone();
        for (name, wanted) in used {
            let _building = self.building.lock().unwrap_or_else(|e| e.into_inner());
            if self.stop.load(Ordering::Relaxed) {
                return;
            }
            let stale = {
                let shared = self.lock();
                let inputs = self.inputs(&shared, &wanted, false).1;
                let current = self.usable(&shared, &name);
                current.is_none_or(|set| set.inputs != inputs)
                    && shared.failed.get(&name) != Some(&inputs)
            };
            if stale {
                let _ = self.build(&name, &wanted, false);
            }
        }
    }
}

/// The background task. It alone starts downloads and compiles.
async fn run(inner: Arc<Inner>, mut commands: mpsc::UnboundedReceiver<Command>) {
    let gate = Arc::new(Semaphore::new(PARALLEL));
    let mut downloads = JoinSet::new();
    let mut compile = JoinSet::new();
    // `changed`: something may need a compile. `wanted`: somebody waits.
    let (mut changed, mut wanted) = (false, false);
    let mut checking = false;
    #[cfg(test)]
    let mut waiting = Vec::new();
    let mut next = tokio::time::Instant::now() + inner.setup.first_check;
    loop {
        let mut start = Vec::new();
        tokio::select! {
            command = commands.recv() => match command {
                None => return,
                Some(Command::Clean) => inner.clean(&inner.lock()),
                #[cfg(test)]
                Some(Command::Idle(answer)) => waiting.push(answer),
                Some(Command::Compile) => (changed, wanted) = (true, true),
                Some(Command::Network) if checking => next = tokio::time::Instant::now(),
                Some(Command::Network) => {}
                Some(Command::Selected(new)) => {
                    (changed, wanted) = (true, true);
                    let shared = inner.lock();
                    let now = inner.now();
                    start = inner.items(&shared);
                    start.retain(|item| {
                        new.contains(&item.id)
                            && !matches!(
                                schedule::next(&inner.timing(&shared, item), now, false),
                                Next::At(_)
                            )
                    });
                }
                Some(Command::Update(true)) => {
                    (changed, wanted) = (true, true);
                    start = inner.items(&inner.lock());
                }
                Some(Command::Update(false)) => {
                    checking = true;
                    next = tokio::time::Instant::now();
                }
            },
            () = tokio::time::sleep_until(next) => {
                checking = true;
                let (due, soonest) = inner.due();
                start = due;
                // The clock stands still while the computer sleeps, so look
                // at the time of day every hour.
                let wait = soonest.map_or(HOURLY, |at| {
                    Duration::from_secs((at - inner.now()).max(1) as u64)
                });
                next = tokio::time::Instant::now() + wait.min(HOURLY);
            }
            Some(done) = downloads.join_next() => changed |= done.unwrap_or(false),
            Some(_) = compile.join_next() => {}
        }
        for item in start {
            if inner.lock().updating.insert(item.id.clone()) {
                let (inner, gate) = (inner.clone(), gate.clone());
                downloads.spawn(async move {
                    let _turn = gate.acquire_owned().await;
                    inner.refresh(item).await
                });
            }
        }
        let quiet = downloads.is_empty() && compile.is_empty();
        if changed && quiet && (wanted || !inner.more_to_come()) {
            (changed, wanted) = (false, false);
            let inner = inner.clone();
            compile.spawn_blocking(move || inner.compile_used());
        }
        #[cfg(test)]
        if downloads.is_empty() && compile.is_empty() && commands.is_empty() {
            let now = tokio::time::Instant::now();
            if next > now {
                for answer in waiting.drain(..) {
                    let _ = answer.send(());
                }
            }
        }
    }
}

#[cfg(test)]
#[path = "manager_tests.rs"]
mod tests;
