//! Browser-process rules delivery. Only the immutable lists and the pinned
//! library have paths. Space overlays never enter the shared store.
use super::*;
use mellow_blocking::{Flavor, Target};
use mellow_filters::{InUse, Manager, Ready};
use mellow_surface::{Overlay, ProfileCommand, ProfileReply, RulesUpdate};
use std::sync::{OnceLock, atomic::AtomicU64};
use std::{
    collections::{BTreeMap, BTreeSet},
    num::NonZeroU32 as SpaceKey,
};

struct Installed {
    manager: Arc<Manager>,
    library: PathBuf,
}
static INSTALLED: OnceLock<Installed> = OnceLock::new();
static TEST_RESOURCES: OnceLock<PathBuf> = OnceLock::new();

/// Supply the source tree's resources only from the integration test harness.
/// A packaged installation or an explicit manager always takes precedence.
#[doc(hidden)]
pub fn test_resources(path: PathBuf) {
    let _ = TEST_RESOURCES.set(path);
}

static ORDINARY: Mutex<String> = Mutex::new(String::new());

/// Install once at shell startup. A supervisor obtains files on demand, so
/// this call never waits for a compile or a download.
pub fn install_rules(manager: Arc<Manager>, library: PathBuf) {
    let _ = INSTALLED.set(Installed { manager, library });
}

/// Only the ordinary stream may supply custom rules for WebKit's shared lists.
/// Isolated and protected overlays are sent separately by SiteData::set_rules.
pub fn set_ordinary_rules(rules: String) {
    let mut current = ORDINARY.lock().unwrap();
    if *current != rules {
        *current = rules;
        ORDINARY_GENERATION.store(generation(), Ordering::Release);
    }
}
static ORDINARY_GENERATION: AtomicU64 = AtomicU64::new(0);

/// Changes when the list manager publishes or ordinary custom rules change.
/// Native panes can compare this value without opening files. Profile helpers
/// follow the manager automatically and acknowledge changes per open view.
pub fn rules_generation() -> u64 {
    static PUBLISHED: Mutex<(u64, u64)> = Mutex::new((0, 0));
    let mut seen = PUBLISHED.lock().unwrap();
    if let Some(i) = INSTALLED.get() {
        let latest = *i.manager.subscribe().borrow();
        if latest != seen.0 {
            *seen = (latest, generation());
        }
    }
    seen.1.max(ORDINARY_GENERATION.load(Ordering::Acquire))
}

const WEBKIT: Target = Target {
    flavor: Flavor::WebKit,
    mobile: false,
};

/// Obtain the base and ordered content rule lists off the UI thread.
/// Keep the returned value while a pane may still need any of its files.
pub fn webkit_rules() -> Result<WebKitRules> {
    // The Mac's own checks run without the shell, on the shipped lists.
    managed(WEBKIT, installation()?)
}

/// A native pane rejected this base before opening a page.
pub fn refuse_webkit_rules(base: &str) {
    if let Some(i) = INSTALLED.get() {
        i.manager.refuse(WEBKIT, base);
    }
}

/// Return the shared directory and pinned library path for native WebKit.
/// Call off the UI thread, as the first use of an engine can compile its lists.
pub fn rules_paths(target: Target) -> Result<(PathBuf, PathBuf)> {
    let installed = installation()?;
    let ready = installed.manager.current(target)?;
    Ok((
        ready.path.parent().context(UNAVAILABLE)?.to_owned(),
        installed.library.clone(),
    ))
}

pub(super) const UNAVAILABLE: &str = "Rules unavailable";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RulesFallback {
    LastGood,
    Seed,
}

#[derive(Default)]
pub(super) struct Status {
    pub unusable: AtomicBool,
    pub fallback: Mutex<Option<RulesFallback>>,
    pub applied: AtomicU64,
}

pub(super) fn generation() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

#[derive(Clone)]
pub(super) struct Settings {
    pub generation: u64,
    pub overlay: Overlay,
    pub filtering: Option<bool>,
    pub explicit: Option<(Ready, PathBuf)>,
    /// For WebKit only, beside the explicit rules file.
    pub explicit_lists: Vec<String>,
    pub defer: Option<Deferred>,
}

type Deferred = Arc<Mutex<Option<(SyncSender<()>, Receiver<()>)>>>;
impl Default for Settings {
    fn default() -> Self {
        Self {
            generation: generation(),
            overlay: Overlay::default(),
            filtering: None,
            explicit: None,
            explicit_lists: vec![],
            defer: None,
        }
    }
}

impl Settings {
    // Ensure an accepted overlay fits even the largest WebKit envelope after
    // a list refresh. A later update must never silently retain old settings.
    pub fn validate(&self) -> Result<()> {
        let packet = RulesUpdate {
            generation: u64::MAX,
            base: "0".repeat(64),
            lists: (0..32).map(|i| format!("{i:064x}")).collect(),
            overlay: self.overlay.clone(),
        };
        ensure!(packet.valid(), UNAVAILABLE);
        Ok(())
    }

    pub fn packet(&self, files: &Files) -> Result<RulesUpdate> {
        let mut overlay = self.overlay.clone();
        if let Some(on) = self.filtering {
            overlay.enabled = on;
        }
        let update = RulesUpdate {
            generation: self.generation,
            base: files.base.clone(),
            overlay,
            lists: files.lists.clone(),
        };
        ensure!(update.valid(), UNAVAILABLE);
        Ok(update)
    }
}

pub struct WebKitRules {
    pub dir: PathBuf,
    pub library: PathBuf,
    pub base: String,
    pub lists: Vec<String>,
    _leases: Vec<InUse>,
}

pub(super) type Files = WebKitRules;
impl Files {
    pub(super) fn configure(&self, command: &mut Command) {
        command
            .env(mellow_surface::RULES_DIR, native(&self.dir))
            .env(mellow_surface::LIBRARY, native(&self.library));
    }

    fn from_ready(ready: &Ready, library: &Path) -> Result<Self> {
        let dir = ready.path.parent().context(UNAVAILABLE)?;
        ensure!(dir.is_absolute() && library.is_absolute(), UNAVAILABLE);
        ensure!(
            ready.path == dir.join(format!("{}.rules", ready.sha256)),
            UNAVAILABLE
        );
        Ok(Self {
            dir: dir.to_owned(),
            library: library.to_owned(),
            base: ready.sha256.clone(),
            lists: vec![],
            _leases: vec![],
        })
    }
}

/// Windows accepts `/` in a path, but Gecko refuses to open one that has it.
fn native(path: &Path) -> PathBuf {
    path.components().collect()
}

fn managed(target: Target, installed: &Installed) -> Result<Files> {
    let manager = &installed.manager;
    let (base, lease) = if target.flavor == Flavor::Ladybird {
        manager.ladybird(target)?
    } else {
        manager.take(target)?
    };
    let mut files = Files {
        dir: base.path.parent().context(UNAVAILABLE)?.to_owned(),
        library: installed.library.clone(),
        base: base.sha256,
        lists: vec![],
        _leases: vec![lease],
    };
    ensure!(
        files.dir.is_absolute() && files.library.is_absolute(),
        UNAVAILABLE
    );
    if target == WEBKIT {
        let ordinary = ORDINARY.lock().unwrap().clone();
        let (ready, lease) = manager.webkit(target, &ordinary)?;
        ensure!(ready.dir == files.dir, UNAVAILABLE);
        files.lists = ready.lists;
        files._leases.push(lease);
    }
    Ok(files)
}

pub(super) fn obtain(target: Target, settings: &Settings) -> Result<Files> {
    if let Some((ready, library)) = &settings.explicit {
        let mut files = Files::from_ready(ready, library)?;
        if target == WEBKIT {
            files.lists = settings.explicit_lists.clone();
        }
        return Ok(files);
    }
    managed(target, installation()?)
}

fn installation() -> Result<&'static Installed> {
    if let Some(installed) = INSTALLED.get() {
        return Ok(installed);
    }
    // Standalone hosts (including the web tests) have no desktop session.
    // Share an offline seed manager for this process only. The temporary
    // store is locked until exit and reclaimed by the normal crash sweep.
    static SEED: OnceLock<(Installed, TemporaryHome)> = OnceLock::new();
    if SEED.get().is_none() {
        let shipped = mellow_filters::shipped().or_else(|error| {
            TEST_RESOURCES
                .get()
                .map(|root| mellow_filters::Shipped {
                    lists: root.join("lists"),
                    library: root.join("ublock").join("library.json"),
                })
                .ok_or(error)
        })?;
        let home = TemporaryHome::new("Rules")?;
        let manager = Manager::open_on_thread(home.path(), &shipped.lists)?;
        manager.network(true, false);
        let _ = SEED.set((
            Installed {
                manager,
                library: shipped.library,
            },
            home,
        ));
    }
    Ok(&SEED.get().context(UNAVAILABLE)?.0)
}

#[derive(Default)]
pub(super) struct Delivery {
    pub status: Arc<Status>,
    inner: Mutex<Active>,
}
#[derive(Default)]
struct Active {
    settings: Settings,
    files: Option<Files>,
    pending: Option<RulesUpdate>,
    spaces: BTreeMap<SpaceKey, Settings>,
    changed: BTreeSet<SpaceKey>,
    retired: BTreeSet<SpaceKey>,
    published: u64,
    webkit: bool,
    // Any earlier document may still be using its mapping until helper exit.
    previous: Vec<Files>,
}

impl Delivery {
    pub fn new(settings: Settings) -> Self {
        Self {
            inner: Mutex::new(Active {
                settings,
                ..Default::default()
            }),
            ..Default::default()
        }
    }
    pub fn update_space(&self, key: SpaceKey, settings: &Settings, opening: bool) -> bool {
        let mut active = self.inner.lock().unwrap();
        match active.spaces.get(&key) {
            Some(current) if current.generation >= settings.generation => return false,
            None if !opening => return false,
            _ => {}
        }
        active.spaces.insert(key, settings.clone());
        active.changed.insert(key);
        true
    }

    pub fn drop_space(&self, key: SpaceKey) {
        let mut active = self.inner.lock().unwrap();
        if active.spaces.remove(&key).is_some() {
            active.changed.remove(&key);
            active.retired.insert(key);
        }
    }

    pub fn set(&self, settings: Settings) {
        let mut active = self.inner.lock().unwrap();
        if let Some((ready, library)) = &settings.explicit
            && let Some(files) = &active.files
        {
            let Ok(mut new) = Files::from_ready(ready, library) else {
                return;
            };
            if active.webkit {
                new.lists = settings.explicit_lists.clone();
            }
            if files.dir != new.dir || files.library != new.library {
                return;
            }
            active.files = Some(new);
            active.changed = active.spaces.keys().copied().collect();
        }
        active.pending = active
            .files
            .as_ref()
            .and_then(|files| settings.packet(files).ok());
        active.settings = settings;
    }
    pub fn next(&self) -> Vec<ProfileCommand> {
        let mut active = self.inner.lock().unwrap();
        let mut batch: Vec<_> = std::mem::take(&mut active.retired)
            .into_iter()
            .map(ProfileCommand::DropSpace)
            .collect();
        if let Some(update) = active.pending.take() {
            batch.push(ProfileCommand::Rules(update));
        }
        if active.files.is_some() {
            for space in std::mem::take(&mut active.changed) {
                let update = active.spaces[&space]
                    .packet(active.files.as_ref().unwrap())
                    .expect("validated policy with verified files");
                batch.push(ProfileCommand::RulesFor { space, update });
            }
        }
        batch
    }
    pub fn applied(&self, generation: u64) {
        self.status.applied.fetch_max(generation, Ordering::Release);
    }
    pub fn failed(&self) -> anyhow::Error {
        self.status.unusable.store(true, Ordering::Release);
        anyhow::anyhow!(UNAVAILABLE)
    }
    pub fn refresh(&self, backend: Backend) -> bool {
        let Some(target) = target(backend) else {
            return false;
        };
        let published = rules_generation();
        {
            let active = self.inner.lock().unwrap();
            if active.settings.explicit.is_some() || active.published >= published {
                return false;
            }
        }
        let Some(installed) = INSTALLED.get() else {
            return false;
        };
        let Ok(next) = managed(target, installed) else {
            return false;
        };
        let mut active = self.inner.lock().unwrap();
        active.published = published;
        if active.settings.explicit.is_some()
            || active
                .files
                .as_ref()
                .is_some_and(|f| f.base == next.base && f.lists == next.lists)
        {
            return false;
        }
        active.settings.generation = generation();
        let Ok(packet) = active.settings.packet(&next) else {
            return false;
        };
        if let Some(files) = active.files.replace(next) {
            active.previous.push(files);
        }
        active.pending = Some(packet);
        for settings in active.spaces.values_mut() {
            settings.generation = generation();
        }
        active.changed = active.spaces.keys().copied().collect();
        true
    }
    pub fn start(
        &self,
        backend: Backend,
        single: Option<Single>,
        stop: &AtomicBool,
        mut tick: impl FnMut() -> Result<()>,
        mut launch: impl FnMut(Option<&Files>) -> Result<Connection>,
    ) -> Result<Connection> {
        let Some(target) = target(backend) else {
            return launch(None);
        };
        let published = rules_generation();
        for stage in [
            None,
            Some(RulesFallback::LastGood),
            Some(RulesFallback::Seed),
        ] {
            *self.status.fallback.lock().unwrap() = stage;
            let settings = self.inner.lock().unwrap().settings.clone();
            let files = obtain(target, &settings).map_err(|_| self.failed())?;
            let update = settings.packet(&files).map_err(|_| self.failed())?;
            ensure!(!stop.load(Ordering::Acquire), "Session closed");
            let connection = launch(Some(&files))?;
            if let Some(deferred) = &settings.defer
                && let Some((notify, wait)) = deferred.lock().unwrap().take()
            {
                notify.send(())?;
                wait.recv_timeout(Duration::from_secs(30))?;
            }
            if let Some(connection) = prepare(connection, update, single.clone(), stop, &mut tick)?
            {
                let mut active = self.inner.lock().unwrap();
                active.published = published;
                active.webkit = target == WEBKIT;
                if active.settings.generation != settings.generation {
                    active.pending =
                        Some(active.settings.packet(&files).map_err(|_| self.failed())?);
                }
                active.files = Some(files);
                return Ok(connection);
            }
            if settings.explicit.is_some() {
                break;
            }
            let installed = installation().map_err(|_| self.failed())?;
            installed.manager.refuse(target, &files.base);
        }
        Err(self.failed())
    }
}
pub(super) fn target(backend: Backend) -> Option<Target> {
    let flavor = match backend {
        Backend::Chromium { .. } => Flavor::Chromium,
        Backend::Gecko { .. } => Flavor::Gecko,
        #[cfg(target_os = "linux")]
        Backend::WebKit { .. } => Flavor::WebKit,
        #[cfg(all(feature = "windows-ladybird", any(windows, target_os = "linux")))]
        Backend::LadybirdBrowser => Flavor::Ladybird,
        _ => return None,
    };
    Some(Target {
        flavor,
        mobile: false,
    })
}

fn prepared(output: &mut impl Read, id: mellow_surface::ViewId) -> Result<()> {
    loop {
        let Some(reply) = ProfileReply::read(output)? else {
            continue;
        };
        ensure!(
            reply.id == id && matches!(reply.packet, Some(Packet::Prepared)),
            UNAVAILABLE
        );
        return Ok(());
    }
}

/// The single-view wire has no Prepare command. Send only the original
/// resize, verified rules and load before waiting for this helper's receipt.
/// Keep the ordinary event and input pumps out of the retry path.
#[derive(Clone)]
pub(super) struct Single {
    resize: Vec<u8>,
    load: Control,
}
impl Single {
    pub fn take(pending: &Pending, native: bool) -> Result<Self> {
        let Some(command @ Control::Input(Input::Resize(_))) = pending.pop() else {
            bail!("Session closed")
        };
        let Some(load @ Control::Web(WebAction::Load(_))) = pending.pop() else {
            bail!("Session closed")
        };
        let mut resize = Vec::new();
        #[cfg(target_os = "linux")]
        if native && let Some(ticket) = pending.resize_ticket() {
            command.write_gecko_resize(ticket, &mut resize)?;
        }
        #[cfg(not(target_os = "linux"))]
        let _ = native;
        if resize.is_empty() {
            command.write(&mut resize)?;
        }
        Ok(Self { resize, load })
    }

    fn send(
        self,
        update: RulesUpdate,
        input: &mut impl Write,
        output: &mut impl Read,
    ) -> Result<Vec<u8>> {
        let generation = update.generation;
        input.write_all(&self.resize)?;
        Control::Rules(update).write(input)?;
        self.load.write(input)?;
        let mut prefix = Vec::new();
        loop {
            let packet = Packet::read(output)?;
            // Gecko reports Version as soon as the control channel opens.
            // Neither that nor painting the empty surface accepts a base.
            match &packet {
                Packet::Event(WebEvent::RulesApplied(g)) => {
                    ensure!(*g == generation, UNAVAILABLE);
                    packet.write(&mut prefix)?;
                    return Ok(prefix);
                }
                Packet::Pixels(_) => continue,
                _ => packet.write(&mut prefix)?,
            }
            ensure!(prefix.len() <= mellow_surface::MAX_PACKET, UNAVAILABLE);
        }
    }
}

// Probe the gate without a page address. The regular per-view Prepare still
// protects tab cancellation, including when a suspended process wakes up.
fn prepare(
    connection: Connection,
    update: RulesUpdate,
    single: Option<Single>,
    stop: &AtomicBool,
    tick: &mut impl FnMut() -> Result<()>,
) -> Result<Option<Connection>> {
    let Connection {
        mut child,
        mut input,
        mut output,
    } = connection;
    let (send, recv) = mpsc::sync_channel(1);
    thread::Builder::new()
        .name("rules-prepare".into())
        .spawn(move || {
            let ready = (|| -> Result<Vec<u8>> {
                if let Some(single) = single {
                    return single.send(update, &mut input, &mut output);
                }
                ProfileCommand::Rules(update).write(&mut input)?;
                let id = mellow_surface::ViewId::MAX;
                ProfileCommand::Prepare(id).write(&mut input)?;
                prepared(&mut output, id)?;
                Ok(Vec::new())
            })();
            let _ = send.send((ready, input, output));
        })?;
    let deadline = Instant::now() + Duration::from_secs(90);
    loop {
        ensure!(!stop.load(Ordering::Acquire), "Session closed");
        ensure!(Instant::now() < deadline, UNAVAILABLE);
        tick()?;
        match recv.recv_timeout(Duration::from_millis(25)) {
            Ok((Ok(prefix), input, output)) => {
                let output: Box<dyn Read + Send> = if prefix.is_empty() {
                    output
                } else {
                    Box::new(std::io::Cursor::new(prefix).chain(output))
                };
                return Ok(Some(Connection {
                    child,
                    input,
                    output,
                }));
            }
            Ok((Err(_), _input, _output)) => {
                let end = Instant::now() + Duration::from_secs(2);
                while Instant::now() < end {
                    if let Some(exit) = child.try_wait()? {
                        return match exit.code() {
                            Some(mellow_surface::RULES_UNUSABLE) => Ok(None),
                            Some(mellow_surface::CHROMIUM_PROFILE_NEWER) => bail!(
                                "This site data needs a newer Chromium version. Update Mellow Next or choose another engine."
                            ),
                            Some(mellow_surface::CHROMIUM_PROFILE_UNVERIFIED) => bail!(
                                "Couldn’t check the Chromium version for this site data. Choose another engine or check the profile files."
                            ),
                            _ => bail!("The browser stopped ({exit})."),
                        };
                    }
                    thread::sleep(Duration::from_millis(5));
                }
                bail!("The browser session ended.")
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => bail!(UNAVAILABLE),
            Err(mpsc::RecvTimeoutError::Timeout) => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn profile_heartbeat_during_first_compile_is_not_a_refusal() -> Result<()> {
        let id = mellow_surface::ViewId::MAX;
        let mut bytes = Vec::new();
        for _ in 0..4 {
            ProfileReply::heartbeat(&mut bytes)?;
        }
        ProfileReply {
            id,
            packet: Some(Packet::Prepared),
        }
        .write(&mut bytes)?;
        prepared(&mut bytes.as_slice(), id)
    }
    #[cfg(windows)]
    #[test]
    fn helpers_get_paths_without_a_forward_slash() {
        let files = Files {
            dir: r"C:\Mellow\data/blocking".into(),
            library: r"C:\Mellow\blocking\ublock/library.json".into(),
            base: "a".repeat(64),
            lists: vec![],
            _leases: vec![],
        };
        let mut cmd = Command::new("helper");
        files.configure(&mut cmd);
        let given: Vec<_> = cmd
            .get_envs()
            .map(|(_, v)| v.unwrap().to_str().unwrap())
            .collect();
        assert_eq!(
            given,
            [
                r"C:\Mellow\data\blocking",
                r"C:\Mellow\blocking\ublock\library.json"
            ]
        );
    }
    #[test]
    fn protected_settings_only_enter_the_packet() -> Result<()> {
        let root = tempfile::tempdir()?;
        let marker = "private-only.example";
        let mut settings = Settings::default();
        settings.overlay.rules = format!("||{marker}^");
        let files = Files {
            dir: root.path().into(),
            library: root.path().join("library.json"),
            base: "a".repeat(64),
            lists: vec![],
            _leases: vec![],
        };
        let mut cmd = Command::new("helper");
        files.configure(&mut cmd);
        assert!(!format!("{cmd:?}").contains(marker));
        assert!(fs_empty(root.path())?);
        assert!(settings.packet(&files)?.overlay.rules.contains(marker));
        Ok(())
    }
    fn fs_empty(path: &Path) -> Result<bool> {
        Ok(std::fs::read_dir(path)?.next().is_none())
    }
}

/// After the first frame and on changes to rules_generation(), queue WebKitGTK
/// compilation without waiting for the probe, the list manager or a helper.
/// A foreground tab can always compile on demand if this optional work fails.
#[cfg(target_os = "linux")]
pub fn compile_webkit_ahead() -> Result<()> {
    static WORK: Mutex<Option<SyncSender<()>>> = Mutex::new(None);
    let mut slot = WORK.lock().unwrap();
    if slot.is_none() {
        let (send, recv) = mpsc::sync_channel(1);
        thread::Builder::new()
            .name("webkit-lists".into())
            .spawn(move || {
                // Linux sets niceness per thread. The compiler it starts inherits
                // this value. The helper also yields to a foreground tab's lock.
                let _ = rustix::process::nice(19);
                for () in recv {
                    if let Some(binary) = crate::webkit_helper()
                        && let Ok(files) = webkit_rules()
                    {
                        let _ = compile_ahead(&binary, &files);
                    }
                }
            })?;
        *slot = Some(send);
    }
    // Multiple publications during one compile need only one follow-up.
    if let Some(send) = slot.as_ref() {
        let _ = send.try_send(());
    }
    Ok(())
}

#[cfg(target_os = "linux")]
fn compile_ahead(binary: &Path, files: &WebKitRules) -> std::io::Result<bool> {
    let status = Command::new(binary)
        .env_clear()
        .current_dir("/")
        .env(mellow_surface::RULES_DIR, &files.dir)
        .arg("--compile-ahead")
        .args(&files.lists)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()?;
    Ok(status.success())
}

#[cfg(target_os = "linux")]
#[test]
fn webkit_warmup_uses_only_the_ordered_public_list_names() -> Result<()> {
    use std::{fs, os::unix::fs::PermissionsExt};
    let root = tempfile::tempdir()?;
    let helper = root.path().join("mellow-webkit");
    let files = WebKitRules {
        dir: root.path().to_owned(),
        base: "a".repeat(64),
        library: root.path().join("library.json"),
        lists: vec!["c".repeat(64), "b".repeat(64)],
        _leases: vec![],
    };
    for code in [0, 7] {
        let script = format!(
            r#"#!/bin/sh
if [ "$1" = --probe ]; then echo '{}'; exit 0; fi
test -z "$DISPLAY$WAYLAND_DISPLAY$MELLOW_MODE$MELLOW_BLOCKING_LIBRARY" || exit 9
if read -r line; then exit 10; fi
printf '%s\n' "$@" > "$MELLOW_BLOCKING_DIR/args"
echo {code} > "$MELLOW_BLOCKING_DIR/code"
exit {code}
"#,
            mellow_surface::webkit_protocol()
        );
        fs::write(&helper, script)?;
        fs::set_permissions(&helper, fs::Permissions::from_mode(0o700))?;
        assert!(crate::probe_webkit(&helper));
        assert_eq!(compile_ahead(&helper, &files)?, code == 0);
        assert_eq!(
            fs::read_to_string(root.path().join("code"))?.trim(),
            code.to_string()
        );
        assert_eq!(
            fs::read_to_string(root.path().join("args"))?,
            format!("--compile-ahead\n{}\n", files.lists.join("\n"))
        );
    }
    Ok(())
}
