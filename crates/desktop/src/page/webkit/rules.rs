//! The blocking rules of one Space for its native WebKit views. A thread
//! reads and checks files. WebKit compiles in its own thread and answers on
//! the main one. Views poll, as they do for everything else they wait for.
//! Completion handlers own no view, so a closed pane can't start a load.
use super::sets::{self, OwnFolder};
use block2::RcBlock;
use mellow_blocking::{Base, Flavor, Library, Policy, Target, WebKitList};
use mellow_host::WebKitRules;
use mellow_surface::Overlay;
use objc2::rc::Retained;
use objc2_foundation::{MainThreadMarker, NSArray, NSError, NSString, NSURL};
use objc2_web_kit::{WKContentRuleList, WKContentRuleListStore};
use sha2::{Digest, Sha256};
use std::{
    cell::{OnceCell, RefCell},
    fs,
    path::PathBuf,
    rc::Rc,
    sync::{
        Arc, Mutex, Weak,
        mpsc::{self, TryRecvError},
    },
    time::{Duration, Instant},
};

pub(super) const TARGET: Target = Target {
    flavor: Flavor::WebKit,
    mobile: false,
};
/// Only a first start without any compiled lists waits this long.
const FIRST: Duration = Duration::from_secs(90);

type List = Retained<WKContentRuleList>;
pub(super) type Set = Rc<[List]>;
type Slot<T> = Rc<OnceCell<Option<T>>>;

/// What a new document needs. Open documents keep their own.
#[derive(Clone)]
pub(super) struct Rules {
    pub(super) policy: Arc<Policy>,
    shared: Set,
    own: Set,
}

impl Rules {
    pub(super) fn lists(&self) -> [&Set; 2] {
        [&self.shared, &self.own]
    }
}

struct Prepared {
    files: WebKitRules,
    policy: Arc<Policy>,
    own: Vec<WebKitList>,
}

/// Spaces use the same rules file. Keep one copy while any of them does.
fn base(files: &WebKitRules) -> anyhow::Result<Arc<Base>> {
    static OPEN: Mutex<Option<(String, Weak<Base>)>> = Mutex::new(None);
    let mut open = OPEN.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((name, base)) = &*open
        && *name == files.base
        && let Some(base) = base.upgrade()
    {
        return Ok(base);
    }
    anyhow::ensure!(files.base.len() == 64, "Invalid rules file.");
    let mut digest = [0; 32];
    for (i, byte) in digest.iter_mut().enumerate() {
        let pair = files.base.get(i * 2..i * 2 + 2).unwrap_or_default();
        *byte = u8::from_str_radix(pair, 16)?;
    }
    let data = fs::read(files.dir.join(format!("{}.rules", files.base)))?;
    let base = Base::open(data, digest)?;
    *open = Some((files.base.clone(), Arc::downgrade(&base)));
    Ok(base)
}

fn prepare(overlay: Overlay) -> anyhow::Result<Prepared> {
    let mut left = 3;
    loop {
        let files = mellow_host::webkit_rules()?;
        anyhow::ensure!(!files.lists.is_empty(), "Missing WebKit lists.");
        let library = Library::open(&fs::read(&files.library)?)?;
        let policy = base(&files).and_then(|base| {
            let policy = Policy::new(base, library.clone(), &overlay)?;
            anyhow::ensure!(policy.self_check(), "The rules failed their self-check.");
            Ok(policy)
        });
        left -= 1;
        match policy {
            Ok(policy) => {
                let own = mellow_blocking::webkit_lists(TARGET, &[], &overlay.rules)?;
                return Ok(Prepared { files, policy, own });
            }
            Err(error) if left == 0 => return Err(error),
            // The list manager then offers the file before this one.
            Err(_) => mellow_host::refuse_webkit_rules(&files.base),
        }
    }
}

fn reply(slot: Slot<List>) -> RcBlock<dyn Fn(*mut WKContentRuleList, *mut NSError)> {
    RcBlock::new(move |list: *mut WKContentRuleList, error: *mut NSError| {
        // SAFETY: WebKit lends an optional valid rule list to this block.
        let value = if error.is_null() {
            unsafe { Retained::retain(list) }
        } else {
            None
        };
        let _ = slot.set(value);
    })
}

fn look(store: &WKContentRuleListStore, name: &str) -> Slot<List> {
    let slot = Slot::default();
    // SAFETY: WebKit copies the identifier and the block before it returns,
    // and calls the block on the main thread.
    unsafe {
        store.lookUpContentRuleListForIdentifier_completionHandler(
            Some(&NSString::from_str(name)),
            Some(&reply(slot.clone())),
        );
    }
    slot
}

fn compile(store: &WKContentRuleListStore, name: &str, json: &str) -> Slot<List> {
    let slot = Slot::default();
    // SAFETY: WebKit copies its arguments before the call returns and
    // replies on the main thread.
    unsafe {
        store.compileContentRuleListForIdentifier_encodedContentRuleList_completionHandler(
            Some(&NSString::from_str(name)),
            Some(&NSString::from_str(json)),
            Some(&reply(slot.clone())),
        );
    }
    slot
}

fn remove(store: &WKContentRuleListStore, name: &str) {
    let done = RcBlock::new(|_: *mut NSError| {});
    // SAFETY: As above. A list that is attached keeps working without its file.
    unsafe {
        store.removeContentRuleListForIdentifier_completionHandler(
            Some(&NSString::from_str(name)),
            Some(&done),
        );
    }
}

fn known(store: &WKContentRuleListStore) -> Slot<Vec<String>> {
    let slot = Slot::default();
    let out = slot.clone();
    let done = RcBlock::new(move |names: *mut NSArray<NSString>| {
        // SAFETY: WebKit lends the optional array for this call only.
        let names = unsafe { names.as_ref() };
        let _ = out.set(names.map(|names| names.iter().map(|name| name.to_string()).collect()));
    });
    // SAFETY: WebKit copies the block and calls it on the main thread.
    unsafe { store.getAvailableContentRuleListIdentifiers(Some(&done)) };
    slot
}

enum Step {
    Known(Slot<Vec<String>>),
    /// Lists from an earlier run. They serve until the new ones are ready.
    Older(Vec<String>, Vec<List>, Slot<List>),
    Look(Slot<List>),
    Read(mpsc::Receiver<Option<String>>),
    Compile(Slot<List>),
}

struct Job {
    files: Rc<WebKitRules>,
    names: Vec<String>,
    known: Vec<String>,
    got: Vec<List>,
    step: Step,
}

enum Progress {
    Waiting,
    Older(Set),
    Done(Set),
    Failed,
}

fn read(path: PathBuf, digest: String) -> Option<mpsc::Receiver<Option<String>>> {
    let (send, receive) = mpsc::sync_channel(1);
    std::thread::Builder::new()
        .name("webkit-rules".into())
        .spawn(move || {
            let data = fs::read(path)
                .ok()
                .filter(|data| format!("{:x}", Sha256::digest(data)) == digest)
                .and_then(|data| String::from_utf8(data).ok());
            let _ = send.send(data);
        })
        .ok()?;
    Some(receive)
}

impl Job {
    fn start(store: &WKContentRuleListStore, files: Rc<WebKitRules>) -> Self {
        Self {
            names: sets::identifiers(&files.lists),
            files,
            known: Vec::new(),
            got: Vec::new(),
            step: Step::Known(known(store)),
        }
    }

    fn next(&mut self, store: &WKContentRuleListStore) -> Progress {
        match self.names.get(self.got.len()) {
            Some(name) => {
                self.step = Step::Look(look(store, name));
                Progress::Waiting
            }
            None => {
                for name in sets::surplus(&self.known, &self.names) {
                    remove(store, &name);
                }
                Progress::Done(std::mem::take(&mut self.got).into())
            }
        }
    }

    fn advance(&mut self, store: &WKContentRuleListStore, fallback: bool) -> Progress {
        match &mut self.step {
            Step::Known(slot) => {
                let Some(found) = slot.get() else {
                    return Progress::Waiting;
                };
                self.known = found.clone().unwrap_or_default();
                let complete = sets::complete(&self.known);
                if fallback
                    && !complete.contains(&self.names)
                    && let Some(names) = complete.into_iter().next()
                {
                    let slot = look(store, &names[0]);
                    self.step = Step::Older(names, Vec::new(), slot);
                    return Progress::Waiting;
                }
                self.next(store)
            }
            Step::Older(names, got, slot) => {
                match slot.get() {
                    None => return Progress::Waiting,
                    Some(Some(list)) => got.push(list.clone()),
                    // Another WebKit version can't read these.
                    Some(None) => return self.next(store),
                }
                if let Some(name) = names.get(got.len()) {
                    *slot = look(store, name);
                    return Progress::Waiting;
                }
                let older = std::mem::take(got).into();
                self.next(store);
                Progress::Older(older)
            }
            Step::Look(slot) => match slot.get() {
                None => Progress::Waiting,
                Some(Some(list)) => {
                    self.got.push(list.clone());
                    self.next(store)
                }
                Some(None) => {
                    let digest = &self.files.lists[self.got.len()];
                    let path = self.files.dir.join(format!("{digest}.json"));
                    match read(path, digest.clone()) {
                        Some(receive) => {
                            self.step = Step::Read(receive);
                            Progress::Waiting
                        }
                        None => Progress::Failed,
                    }
                }
            },
            Step::Read(receive) => match receive.try_recv() {
                Ok(Some(json)) => {
                    let name = &self.names[self.got.len()];
                    self.step = Step::Compile(compile(store, name, &json));
                    Progress::Waiting
                }
                Err(TryRecvError::Empty) => Progress::Waiting,
                Ok(None) | Err(TryRecvError::Disconnected) => Progress::Failed,
            },
            Step::Compile(slot) => match slot.get() {
                None => Progress::Waiting,
                Some(Some(list)) => {
                    self.got.push(list.clone());
                    self.next(store)
                }
                Some(None) => Progress::Failed,
            },
        }
    }
}

/// The shared lists of this app. They are public lists and ordinary rules.
#[derive(Default)]
struct Shared {
    attached: Option<(Vec<String>, Set)>,
    failed: Option<Vec<String>>,
    job: Option<Job>,
}

enum Found {
    Ready(Set),
    Older(Set),
    Waiting,
    Failed,
}

thread_local! {
    static SHARED: RefCell<Shared> = RefCell::default();
    /// Set just before a linked comparison opens its panes.
    static COMPARING: RefCell<Option<Rc<SpaceRules>>> = const { RefCell::new(None) };
}

impl Shared {
    fn want(&mut self, files: &Rc<WebKitRules>, mtm: MainThreadMarker) -> Found {
        if let Some((names, set)) = &self.attached
            && *names == files.lists
        {
            return Found::Ready(set.clone());
        }
        if self.failed.as_ref() == Some(&files.lists) {
            return match &self.attached {
                Some((_, set)) => Found::Older(set.clone()),
                None => Found::Failed,
            };
        }
        // SAFETY: The store belongs to this app and this thread.
        let Some(store) = (unsafe { WKContentRuleListStore::defaultStore(mtm) }) else {
            return Found::Failed;
        };
        let fallback = self.attached.is_none();
        let job = self
            .job
            .get_or_insert_with(|| Job::start(&store, files.clone()));
        match job.advance(&store, fallback) {
            Progress::Waiting => {}
            // No names: this set is only a stand-in for the wanted one.
            Progress::Older(set) => self.attached = Some((Vec::new(), set)),
            Progress::Done(set) => {
                let names = job.files.lists.clone();
                self.job = None;
                self.attached = Some((names, set));
                return self.want(files, mtm);
            }
            Progress::Failed => {
                self.failed = Some(job.files.lists.clone());
                self.job = None;
            }
        }
        match &self.attached {
            Some((_, set)) => Found::Older(set.clone()),
            None => Found::Waiting,
        }
    }
}

/// The rules of one Space, compiled into a store that only it uses. WebKit
/// keeps an open list without its file, so the folder goes away at once.
struct Own {
    waiting: std::vec::IntoIter<WebKitList>,
    got: Vec<List>,
    slot: Option<Slot<List>>,
    store: Option<(Retained<WKContentRuleListStore>, OwnFolder)>,
}

#[cfg(feature = "mac-webkit-tabs")]
pub(crate) fn clean_up() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        let _ = std::thread::Builder::new()
            .name("own-rules".into())
            .spawn(|| OwnFolder::clean(&std::env::temp_dir()));
    });
}

impl Own {
    fn start(lists: Vec<WebKitList>, mtm: MainThreadMarker) -> Option<Self> {
        let store = if lists.is_empty() {
            None
        } else {
            let folder = OwnFolder::new(&std::env::temp_dir()).ok()?;
            let path = NSString::from_str(folder.path.to_str()?);
            let url = NSURL::fileURLWithPath(&path);
            // SAFETY: A new, private folder for one store on this thread.
            let store = unsafe { WKContentRuleListStore::storeWithURL(Some(&url), mtm)? };
            Some((store, folder))
        };
        Some(Self {
            waiting: lists.into_iter(),
            got: Vec::new(),
            slot: None,
            store,
        })
    }

    /// None while WebKit is at work, then the lists or an error.
    fn advance(&mut self) -> Option<Result<Set, ()>> {
        if let Some(slot) = &self.slot {
            match slot.get()? {
                Some(list) => self.got.push(list.clone()),
                None => return Some(Err(())),
            }
            self.slot = None;
        }
        match (self.waiting.next(), &self.store) {
            (Some(list), Some((store, _))) => {
                self.slot = Some(compile(store, &list.id, &list.json));
                None
            }
            (Some(_), None) => Some(Err(())),
            (None, _) => Some(Ok(std::mem::take(&mut self.got).into())),
        }
    }
}

struct Next {
    generation: u64,
    files: Rc<WebKitRules>,
    policy: Arc<Policy>,
    own: Own,
    ready: Option<Set>,
}

#[derive(Default)]
struct State {
    overlay: Overlay,
    /// The newest settings, and the published lists they were built with.
    generation: u64,
    published: Option<u64>,
    dirty: bool,
    worker: Option<(u64, mpsc::Receiver<Option<Prepared>>)>,
    next: Option<Next>,
    current: Option<Rules>,
    files: Option<Rc<WebKitRules>>,
    installed: u64,
    compiling: bool,
    applied: u64,
    began: Option<Instant>,
    broken: bool,
    retired: bool,
}

#[derive(Default)]
pub(crate) struct SpaceRules(RefCell<State>);

impl SpaceRules {
    #[cfg(feature = "mac-webkit-tabs")]
    pub(crate) fn set(&self, mut overlay: Overlay, filtering: Option<bool>, generation: u64) {
        if let Some(enabled) = filtering {
            overlay.enabled = enabled;
        }
        let mut state = self.0.borrow_mut();
        if state.generation != generation {
            state.overlay = overlay;
            state.generation = generation;
            state.dirty = true;
        }
    }

    #[cfg(feature = "mac-webkit-tabs")]
    pub(crate) fn lend(self: &Rc<Self>) {
        COMPARING.set(Some(self.clone()));
    }

    /// The panes of a protected Space start with the default settings.
    #[cfg(feature = "mac-webkit-tabs")]
    pub(crate) fn lend_default() {
        COMPARING.set(None);
    }

    /// Nobody named the Space yet. A pane must not open with other rules.
    #[cfg(feature = "mac-webkit-tabs")]
    pub(crate) fn lend_nothing() {
        let none = Rc::new(Self::default());
        none.retire();
        COMPARING.set(Some(none));
    }

    pub(super) fn for_comparison() -> Rc<Self> {
        COMPARING.with_borrow(|rules| rules.clone().unwrap_or_default())
    }

    pub(super) fn current(&self) -> Option<Rules> {
        self.0.borrow().current.clone()
    }

    pub(super) fn applied(&self) -> u64 {
        self.0.borrow().applied
    }

    /// No page can open. An update that fails later keeps the rules in use.
    pub(super) fn broken(&self) -> bool {
        self.0.borrow().broken
    }

    /// The Space is gone. No new document may open with its rules.
    #[cfg(feature = "mac-webkit-tabs")]
    pub(crate) fn retire(&self) {
        let mut state = self.0.borrow_mut();
        *state = State {
            retired: true,
            broken: true,
            ..State::default()
        };
    }

    pub(crate) fn poll(&self, mtm: MainThreadMarker) {
        self.0.borrow_mut().poll(mtm);
    }
}

impl State {
    fn fail(&mut self) {
        self.next = None;
        self.broken = self.current.is_none();
    }

    fn poll(&mut self, mtm: MainThreadMarker) {
        if self.retired {
            return;
        }
        let published = mellow_host::rules_generation();
        if self.published != Some(published) {
            self.published = Some(published);
            self.dirty = true;
        }
        if self.dirty && self.worker.is_none() {
            self.dirty = false;
            self.broken = false;
            self.began.get_or_insert_with(Instant::now);
            let overlay = self.overlay.clone();
            let (send, receive) = mpsc::sync_channel(1);
            let started = std::thread::Builder::new()
                .name("blocking-rules".into())
                .spawn(move || {
                    let _ = send.send(prepare(overlay).ok());
                });
            if started.is_ok() {
                self.worker = Some((self.generation, receive));
            } else {
                self.fail();
            }
        }
        if let Some((generation, receive)) = &self.worker {
            match receive.try_recv() {
                Err(TryRecvError::Empty) => {}
                Ok(Some(prepared)) => {
                    self.next = Own::start(prepared.own, mtm).map(|own| Next {
                        generation: *generation,
                        files: Rc::new(prepared.files),
                        policy: prepared.policy,
                        own,
                        ready: None,
                    });
                    self.worker = None;
                    if self.next.is_none() {
                        self.fail();
                    }
                }
                Ok(None) | Err(TryRecvError::Disconnected) => {
                    self.worker = None;
                    self.fail();
                }
            }
        }
        self.install(mtm);
        if self.compiling
            && let Some(files) = &self.files
        {
            let found = SHARED.with_borrow_mut(|shared| shared.want(files, mtm));
            match found {
                Found::Ready(set) => {
                    if let Some(rules) = &mut self.current {
                        rules.shared = set;
                    }
                    self.compiling = false;
                    self.applied = self.installed;
                }
                Found::Failed => self.compiling = false,
                Found::Older(_) | Found::Waiting => {}
            }
        }
        if self.current.is_none() && self.began.is_some_and(|began| began.elapsed() > FIRST) {
            self.broken = true;
        }
    }

    fn install(&mut self, mtm: MainThreadMarker) {
        let Some(next) = &mut self.next else {
            return;
        };
        if next.ready.is_none() {
            match next.own.advance() {
                None => return,
                Some(Ok(set)) => next.ready = Some(set),
                Some(Err(())) => return self.fail(),
            }
        }
        let found = SHARED.with_borrow_mut(|shared| shared.want(&next.files, mtm));
        // A switch must not wait for lists that were already on their way.
        let same = self
            .files
            .as_ref()
            .is_some_and(|files| files.lists == next.files.lists);
        let (shared, complete) = match found {
            Found::Ready(set) => (set, true),
            Found::Older(set) => (set, false),
            Found::Waiting => return,
            Found::Failed => return self.fail(),
        };
        let Some(next) = self.next.take() else {
            return;
        };
        self.current = Some(Rules {
            policy: next.policy,
            shared,
            own: next.ready.unwrap_or_else(|| Rc::new([])),
        });
        self.files = Some(next.files);
        self.installed = next.generation;
        self.compiling = !complete;
        self.broken = false;
        if complete || same {
            self.applied = next.generation;
        }
    }
}
