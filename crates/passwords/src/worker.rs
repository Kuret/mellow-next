//! One supervised connector per confirmed account. No child is started until
//! an explicit Open. The UI never reads a pipe, even on cancellation.
use crate::{connector::*, hints, policy};
use mellow_host::PasswordProcess;
use mellow_session::{PasswordCache, PasswordSettings, Session};
use std::{
    collections::HashMap,
    sync::{
        Arc, Mutex, OnceLock, Weak,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};
use uuid::Uuid;

mod panel;
use panel::Panel;

fn sibling() -> Result<std::path::PathBuf, Error> {
    Ok(std::env::current_exe()
        .map_err(|_| Error::Unavailable)?
        .with_file_name(format!("mellow-passwords{}", std::env::consts::EXE_SUFFIX)))
}

const IDLE: Duration = Duration::from_secs(600);
const LIMIT: Duration = Duration::from_secs(60);

pub enum Request {
    Open {
        url: String,
    },
    Search {
        query: String,
        cursor: u64,
    },
    Matches {
        url: String,
        cursor: u64,
    },
    Names(Vec<ItemRef>),
    Get {
        item: ItemRef,
        url: String,
        roles: Vec<Role>,
        fill_once: Option<String>,
    },
    Save {
        vault: String,
        url: String,
        title: String,
        username: String,
        password: Secret,
    },
}
pub enum Reply {
    Opened { load: Load, page: Page },
    Page(Page),
    Names(Vec<Option<String>>),
    Values(Vec<(Role, Secret)>),
    Saved(ItemRef),
}
type Outcome = Result<Reply, Error>;

// No overlapping provider prompts, including between browser windows.
static BUSY: AtomicBool = AtomicBool::new(false);
pub(crate) struct Permit;
impl Permit {
    pub(crate) fn take() -> Result<Self, Error> {
        BUSY.compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .map(|_| Self)
            .map_err(|_| Error::Busy)
    }
}
impl Drop for Permit {
    fn drop(&mut self) {
        BUSY.store(false, Ordering::Release)
    }
}

struct Binding {
    session: Weak<Session>,
    space: String,
    account: Uuid,
    settings: PasswordSettings,
}
impl Binding {
    fn new(session: &Arc<Session>, space: &str, account: Uuid) -> Result<Self, Error> {
        let settings = session
            .password_settings(space)
            .map_err(|_| Error::Locked)?;
        let this = Self {
            session: Arc::downgrade(session),
            space: space.into(),
            account,
            settings,
        };
        this.selector()?;
        Ok(this)
    }
    fn selector(&self) -> Result<&str, Error> {
        self.settings
            .accounts
            .iter()
            .find(|a| a.id == self.account && a.confirmed && self.settings.allowed.contains(&a.id))
            .and_then(|a| a.name.as_deref())
            .filter(|s| !s.trim().is_empty())
            .ok_or(Error::Denied)
    }
    fn current(&self) -> Result<Arc<Session>, Error> {
        let session = self.session.upgrade().ok_or(Error::Locked)?;
        let settings = session
            .password_settings(&self.space)
            .map_err(|_| Error::Locked)?;
        if settings != self.settings {
            return Err(Error::Stale);
        }
        Ok(session)
    }
    fn same(&self, other: &Self) -> bool {
        self.session.ptr_eq(&other.session)
            && self.space == other.space
            && self.account == other.account
            && self.settings == other.settings
    }
}

#[derive(Default)]
struct Control {
    stopped: AtomicBool,
    process: Mutex<Option<PasswordProcess>>,
}
impl Control {
    fn stop(&self) {
        self.stopped.store(true, Ordering::Release);
        let process = self
            .process
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take();
        drop(process);
    }
    fn check(&self) -> Result<(), Error> {
        if self.stopped.load(Ordering::Acquire) {
            Err(Error::Stale)
        } else {
            Ok(())
        }
    }
    fn launch(&self, binding: &Binding) -> Result<Client, Error> {
        self.check()?;
        #[cfg(not(test))]
        let path = sibling()?;
        #[cfg(test)]
        let path = tests::fixture()?;
        let (process, read, write) =
            PasswordProcess::start(&path).map_err(|_| Error::Unavailable)?;
        {
            let mut slot = self.process.lock().map_err(|_| Error::Io)?;
            self.check()?;
            *slot = Some(process);
        }
        let mut client = Client::new(read, write);
        client.hello(binding.selector()?, env!("CARGO_PKG_VERSION"))?;
        binding.current()?;
        self.check()?;
        client.connect()?;
        Ok(client)
    }
}

struct Job {
    request: Request,
    deadline: Instant,
    response: mpsc::Sender<Outcome>,
    first_match: Option<Arc<OnceLock<String>>>,
    permit: Permit,
}
enum Task {
    Run(Job),
    Dismiss,
}
struct Slot {
    binding: Arc<Binding>,
    control: Arc<Control>,
    queue: mpsc::SyncSender<Task>,
    revision: u64,
    last: Instant,
    open: bool,
}
impl Drop for Slot {
    fn drop(&mut self) {
        self.control.stop()
    }
}
impl Slot {
    fn new(binding: Binding, revision: u64) -> Result<Self, Error> {
        let (queue, rx) = mpsc::sync_channel(2);
        let slot = Self {
            binding: Arc::new(binding),
            control: Arc::default(),
            queue,
            revision,
            last: Instant::now(),
            open: false,
        };
        let binding = slot.binding.clone();
        let control = slot.control.clone();
        thread::Builder::new()
            .name("passwords".into())
            .spawn(move || {
                serve(&binding, &control, rx);
                control.stop();
            })
            .map_err(|_| Error::Unavailable)?;
        Ok(slot)
    }
    fn valid(&mut self) -> bool {
        if self.control.check().is_err() {
            return false;
        }
        let Some(session) = self.binding.session.upgrade() else {
            return false;
        };
        let revision = session.password_revision();
        if self.revision == revision {
            return true;
        }
        self.revision = revision;
        self.binding.current().is_ok()
    }
}

/// Hints are an optional optimization. A failed edit changes nothing else.
fn rewrite(
    binding: &Binding,
    control: &Control,
    edit: impl FnOnce(Option<Vec<u8>>, &[u8; 32]) -> Option<Vec<u8>>,
) {
    if binding.settings.cache == PasswordCache::Off {
        return;
    }
    let Ok(session) = binding.current() else {
        return;
    };
    let Ok(key) = session.password_hint_key(&binding.space, binding.account) else {
        return;
    };
    let Ok(prior) = session.password_hints(&binding.space, binding.account) else {
        return;
    };
    if let Some(bytes) = edit(prior, &key)
        && control.check().is_ok()
    {
        let _ = session.save_password_hints_if_current(
            &binding.space,
            binding.account,
            &bytes,
            &binding.settings,
        );
    }
}

fn remember_created(binding: &Binding, control: &Control, site: &Destination) {
    rewrite(binding, control, |prior, key| {
        hints::add_exact(prior, key, site)
    });
}

fn serve(binding: &Binding, control: &Control, rx: mpsc::Receiver<Task>) {
    let mut client = None;
    let mut panel = Panel::default();
    let mut expires = Instant::now() + IDLE;
    while let Ok(task) = rx.recv_timeout(expires.saturating_duration_since(Instant::now())) {
        if control.check().is_err() || Instant::now() >= expires {
            break;
        }
        let Task::Run(Job {
            request,
            deadline,
            response,
            first_match,
            permit,
        }) = task
        else {
            panel = Panel::default();
            if let Some(ref mut c) = client
                && Client::dismiss(c).is_err()
            {
                break;
            }
            continue;
        };
        let live = !matches!(request, Request::Search { .. } | Request::Matches { .. });
        let saved_site = match &request {
            Request::Save { url, .. } => policy::destination(url),
            _ => None,
        };
        let result = (|| {
            if Instant::now() >= deadline {
                return Err(Error::Timeout);
            }
            binding.current()?;
            if client.is_none() {
                if !matches!(request, Request::Open { .. }) {
                    return Err(Error::Stale);
                }
                client = Some(control.launch(binding)?);
            }
            let c = client.as_mut().ok_or(Error::Io)?;
            binding.current()?;
            control.check()?;
            if Instant::now() >= deadline {
                return Err(Error::Timeout);
            }
            panel.run(c, binding, control, request, first_match.as_deref())
        })();
        if live && result.is_ok() {
            expires = Instant::now() + IDLE
        }
        let failed = result.is_err();
        drop(permit);
        if response.send(result).is_err() || failed {
            break;
        }
        // The save receipt must never depend on a second provider call.
        // Creation always uses ExactDomain. Reconcile all sites on next Open.
        if let Some(site) = saved_site {
            remember_created(binding, control, &site);
        }
    }
}

struct Pending {
    id: u64,
    account: Uuid,
    deadline: Instant,
    write: bool,
    live: bool,
    first_match: Option<Arc<OnceLock<String>>>,
    response: mpsc::Receiver<Outcome>,
}
#[derive(Default)]
pub struct Worker {
    slots: HashMap<Uuid, Slot>,
    sequence: u64,
    pending: Option<Pending>,
    expired: Option<(u64, Error)>,
}
impl Worker {
    /// Used when building menus. Availability never starts the helper or
    /// indicates authorization. The actual launch checks the protocol.
    pub fn installed() -> bool {
        static BUNDLED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        *BUNDLED.get_or_init(|| sibling().is_ok_and(|path| path.is_file()))
    }

    pub fn hint(session: &Session, space: &str, account: Uuid, url: &str) -> bool {
        Self::lookup(session, space, account, url, false).0
    }

    /// Whether this account may have a login for the page, and the usernames
    /// last shown for it. Both come from this device and may be out of date.
    /// They help choose which account to open and authorize nothing. Names
    /// are empty unless this device keeps them.
    pub fn cached(session: &Session, space: &str, account: Uuid, url: &str) -> (bool, Vec<String>) {
        Self::lookup(session, space, account, url, true)
    }

    fn lookup(
        session: &Session,
        space: &str,
        account: Uuid,
        url: &str,
        names: bool,
    ) -> (bool, Vec<String>) {
        let miss = (false, Vec::new());
        let Some(dest) = policy::destination(url) else {
            return miss;
        };
        let Ok(mode) = session.password_settings(space).map(|s| s.cache) else {
            return miss;
        };
        if mode == PasswordCache::Off {
            return miss;
        }
        let Ok(Some(bytes)) = session.password_hints(space, account) else {
            return miss;
        };
        let Ok(key) = session.password_hint_key(space, account) else {
            return miss;
        };
        if !hints::contains(&bytes, &key, &dest) {
            return miss;
        }
        let names = if names && mode == PasswordCache::Usernames {
            hints::names(&bytes, &key, &dest)
        } else {
            Vec::new()
        };
        (true, names)
    }
    pub fn send(
        &mut self,
        session: Arc<Session>,
        space: &str,
        account: Uuid,
        request: Request,
    ) -> Result<u64, Error> {
        self.tick();
        if self.pending.is_some() || self.expired.is_some() {
            return Err(Error::Unavailable);
        }
        let opening = matches!(request, Request::Open { .. });
        if let Request::Open { url } = &request
            && policy::destination(url).is_none()
        {
            return Err(Error::Invalid);
        }
        let revision = session.password_revision();
        let binding = Binding::new(&session, space, account)?;
        let permit = Permit::take()?;
        if self
            .slots
            .get(&account)
            .is_some_and(|s| !s.binding.same(&binding))
        {
            self.slots.remove(&account);
        }
        if !self.slots.contains_key(&account) && opening {
            self.slots.insert(account, Slot::new(binding, revision)?);
        }
        let slot = self.slots.get_mut(&account).ok_or(Error::Stale)?;
        if !opening && !slot.open {
            return Err(Error::Stale);
        }
        let id = self.sequence.checked_add(1).ok_or(Error::Unavailable)?;
        self.sequence = id;
        let (response, rx) = mpsc::channel();
        let first_match = opening.then(|| Arc::new(OnceLock::new()));
        let deadline = Instant::now() + LIMIT;
        let write = matches!(request, Request::Save { .. });
        let live = !matches!(request, Request::Search { .. } | Request::Matches { .. });
        if slot
            .queue
            .try_send(Task::Run(Job {
                request,
                deadline,
                response,
                first_match: first_match.clone(),
                permit,
            }))
            .is_err()
        {
            self.slots.remove(&account);
            return Err(Error::Unavailable);
        }
        slot.open = true;
        self.pending = Some(Pending {
            id,
            account,
            deadline,
            write,
            live,
            first_match,
            response: rx,
        });
        Ok(id)
    }
    /// Only a vault label. A progress update cannot select or authorize an item.
    pub fn matching_vault(&mut self) -> Option<(u64, Uuid, String)> {
        self.tick();
        let pending = self.pending.as_mut()?;
        let label = pending.first_match.as_ref()?.get()?.clone();
        pending.first_match = None;
        let slot = self.slots.get(&pending.account)?;
        slot.control.check().ok()?;
        slot.binding.current().ok()?;
        Some((pending.id, pending.account, label))
    }

    pub fn try_recv(&mut self) -> Option<(u64, Outcome)> {
        self.tick();
        if let Some((id, e)) = self.expired.take() {
            return Some((id, Err(e)));
        }
        let p = self.pending.as_ref()?;
        let mut result = match p.response.try_recv() {
            Ok(r) => r,
            Err(mpsc::TryRecvError::Empty) => return None,
            Err(_) => Err(if p.write {
                Error::UnknownOutcome
            } else {
                Error::Io
            }),
        };
        let p = self.pending.take()?;
        let slot = self.slots.get_mut(&p.account)?;
        if slot.binding.current().is_err() {
            result = Err(if p.write {
                Error::UnknownOutcome
            } else {
                Error::Stale
            });
        }
        if result.is_err() {
            self.slots.remove(&p.account);
        } else if p.live {
            slot.last = Instant::now()
        }
        Some((p.id, result))
    }
    pub fn tick(&mut self) {
        let now = Instant::now();
        if let Some(p) = &self.pending {
            let expired = now >= p.deadline;
            let revoked = self.slots.get_mut(&p.account).is_none_or(|s| {
                // A terminated pipe can still have a precise final error.
                s.control.check().is_ok() && !s.valid()
            });
            if expired || revoked {
                let err = if p.write {
                    Error::UnknownOutcome
                } else if expired {
                    Error::Timeout
                } else {
                    Error::Stale
                };
                self.expired = Some((p.id, err));
                self.slots.remove(&p.account);
                self.pending = None;
            }
        }
        self.slots.retain(|id, s| {
            self.pending.as_ref().is_some_and(|p| p.account == *id)
                || (now.duration_since(s.last) < IDLE && s.valid())
        });
    }
    pub fn cancel(&mut self) {
        self.expired = None;
        if let Some(p) = self.pending.take() {
            self.slots.remove(&p.account);
        }
    }
    pub fn dismiss(&mut self) {
        self.cancel();
        self.slots
            .retain(|_, s| !std::mem::take(&mut s.open) || s.queue.try_send(Task::Dismiss).is_ok());
    }
    pub fn forget(&mut self) {
        self.cancel();
        self.slots.clear();
    }
}

#[cfg(test)]
mod tests;
