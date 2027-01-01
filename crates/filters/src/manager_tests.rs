use super::*;
use crate::{
    Group,
    testing::{Reply, Server, fetcher},
    worker::{Launch, Rules},
};
use flate2::read::GzDecoder;
use mellow_blocking::{CompileError, Compiled, Source, WebKitList};
use mellow_model::ListSource;
use std::{io::Read, process::ExitCode, sync::atomic::AtomicI64};
use tempfile::tempdir;

const HOUR: i64 = 3600;
const DAY: i64 = 24 * HOUR;
const START: i64 = 1_800_000_000;
const CHROMIUM: Target = Target {
    flavor: Flavor::Chromium,
    mobile: false,
};
const GECKO: Target = Target {
    flavor: Flavor::Gecko,
    mobile: false,
};
const WEBKIT: Target = Target {
    flavor: Flavor::WebKit,
    mobile: true,
};

/// Stands in for the compiler: its output is the rules as plain text. Some
/// rules make it misbehave.
struct Fake;

fn misbehave(text: &str) {
    assert!(!text.contains("panic.test"));
    while text.contains("hang.test") {
        std::thread::sleep(Duration::from_secs(1));
    }
}

fn plain(sources: &[Source<'_>]) -> String {
    let rules = sources.iter().flat_map(|source| text::rules(source.text));
    rules.map(|rule| format!("{rule}\n")).collect()
}

impl Rules for Fake {
    fn inspect(&self, text: &str, trust: Trust) -> Summary {
        misbehave(text);
        let mut summary = Summary::default();
        for rule in text::rules(text) {
            let count = match rule {
                _ if rule.contains(' ') => &mut summary.unsupported,
                _ if rule.contains("+js(trusted-") && trust == Trust::Standard => {
                    &mut summary.needs_trust
                }
                _ if rule.contains("+js(") => &mut summary.scriptlets,
                _ if rule.contains("##") => &mut summary.cosmetic,
                _ => &mut summary.network,
            };
            *count += 1;
        }
        summary
    }
    fn compile(&self, _: Target, sources: &[Source<'_>]) -> Result<Compiled, CompileError> {
        let text = plain(sources);
        misbehave(&text);
        // Fine alone, but not with the others.
        assert!(sources.len() == 1 || !text.contains("together.test"));
        Ok(Compiled {
            sha256: hex::decode(digest(text.as_bytes()))
                .unwrap()
                .try_into()
                .unwrap(),
            bytes: text.into_bytes(),
            lists: BTreeMap::new(),
        })
    }
    fn webkit(
        &self,
        _: Target,
        sources: &[Source<'_>],
        rules: &str,
    ) -> Result<Vec<WebKitList>, CompileError> {
        let list = |id: &str, text: &str| WebKitList {
            id: id.into(),
            json: serde_json::to_string(&[text, rules]).unwrap(),
        };
        let text = plain(sources);
        Ok(vec![
            list("b", &text),
            list("a", "second"),
            list("c", "second"),
        ])
    }
    fn ladybird(&self, _: Target, sources: &[Source<'_>]) -> String {
        plain(sources)
    }
}

const CHILD: &str = "MELLOW_TEST_COMPILER";

/// Not a test: the compiler process of the other tests.
#[test]
fn compiler_child() {
    if std::env::var_os(CHILD).is_some() {
        let code = worker::child(&Fake);
        std::process::exit(i32::from(code != ExitCode::SUCCESS));
    }
}

fn process() -> Compiler {
    Compiler::Process(Launch {
        program: std::env::current_exe().unwrap(),
        args: ["--exact", "manager::tests::compiler_child", "--nocapture"]
            .map(Into::into)
            .into(),
        env: vec![(CHILD.into(), "1".into())],
    })
}

/// A manager with its own list host, clock and catalogue: `main` and `extra`
/// are shipped, `late` is on but not shipped, `off` is off.
struct Rig {
    server: Server,
    data: TempDir,
    seed: TempDir,
    now: Arc<AtomicI64>,
    catalog: Vec<Entry>,
}

const ALL: [&str; 4] = ["main", "extra", "late", "off"];

fn rules(name: &str, count: usize) -> String {
    (0..count).map(|n| format!("||{name}{n}.test^\n")).collect()
}

impl Rig {
    async fn new() -> Self {
        let server = Server::start().await;
        let entry = |id: &str| Entry {
            id: id.into(),
            group: Group::Ads,
            name: id.into(),
            url: server.url("lists.test", &format!("/{id}.txt")),
            home: "https://lists.test/".into(),
            licence: "MIT".into(),
            hours: 120,
            on: id != "off",
            trusted: false,
            stop: false,
            seed: matches!(id, "main" | "extra"),
        };
        for id in ALL {
            server.set(&format!("/{id}.txt"), Reply::text(rules(id, 10)));
        }
        let rig = Self {
            catalog: ALL.map(entry).into(),
            server,
            data: tempdir().unwrap(),
            seed: tempdir().unwrap(),
            now: Arc::new(AtomicI64::new(START)),
        };
        rig.ship(&[("main", 10), ("extra", 10)]);
        rig
    }

    /// The last number is what seed.json says about a list.
    fn ship(&self, lists: &[(&str, u32)]) {
        let mut seed = Seed::default();
        for (id, count) in lists {
            let text = format!("! shipped\n||shipped-{id}.test^\n");
            let file = store::pack(self.seed.path(), text.as_bytes()).unwrap();
            file.persist(self.seed.path().join(format!("{id}.txt.gz")))
                .unwrap();
            let list = store::Shipped {
                url: self
                    .catalog
                    .iter()
                    .find(|e| e.id == *id)
                    .unwrap()
                    .url
                    .clone(),
                fetched: START - HOUR,
                sha256: digest(text.as_bytes()),
                bytes: text.len() as u64,
                rules: *count,
                files: BTreeMap::new(),
            };
            seed.lists.insert((*id).into(), list);
        }
        let text = serde_json::to_vec(&seed).unwrap();
        fs::write(self.seed.path().join("seed.json"), text).unwrap();
    }

    fn setup(&self, compiler: Compiler) -> Setup {
        let now = self.now.clone();
        Setup {
            fetcher: fetcher(),
            compiler,
            limit: Duration::from_secs(20),
            clock: Arc::new(move || now.load(Ordering::SeqCst)),
            first_check: Duration::from_secs(3600),
            catalog: self.catalog.clone(),
        }
    }

    /// Also directly after another manager was dropped.
    fn open_with(&self, change: impl Fn(&mut Setup)) -> Arc<Manager> {
        let mut setup = self.setup(Compiler::thread(Arc::new(Fake)));
        change(&mut setup);
        Manager::with(self.data.path(), self.seed.path(), setup).unwrap()
    }
    fn open(&self) -> Arc<Manager> {
        self.open_with(|_| {})
    }

    fn later(&self, seconds: i64) {
        self.now.fetch_add(seconds, Ordering::SeqCst);
    }
    fn file(&self, name: &str) -> PathBuf {
        self.data.path().join("blocking").join(name)
    }
    fn names(&self, dir: &str) -> Vec<String> {
        let entries = fs::read_dir(self.file(dir)).unwrap();
        let mut names: Vec<_> = entries
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .filter(|name| !name.starts_with(".tmp"))
            .collect();
        names.sort();
        names
    }
}

#[track_caller]
fn wait<T>(what: &str, mut done: impl FnMut() -> Option<T>) -> T {
    let start = Instant::now();
    loop {
        if let Some(value) = done() {
            return value;
        }
        assert!(
            start.elapsed() < Duration::from_secs(30),
            "waited for {what}"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn select(lists: &[&str]) -> Selection {
    Selection {
        lists: lists.iter().map(|id| id.to_string()).collect(),
        sources: Vec::new(),
    }
}

impl Manager {
    fn text(&self, target: Target) -> String {
        fs::read_to_string(self.current(target).unwrap().path).unwrap()
    }
    fn one(&self, id: &str) -> ListStatus {
        let all = self.status().into_iter();
        all.into_iter().find(|list| list.id == id).unwrap()
    }
    /// Ends when the background task has nothing left to do.
    #[track_caller]
    fn settle(&self) {
        let (answer, idle) = std::sync::mpsc::channel();
        self.inner.send(Command::Idle(answer));
        let wait = Duration::from_secs(60);
        idle.recv_timeout(wait)
            .expect("the background task is idle");
    }
    #[track_caller]
    fn refresh(&self) {
        self.update(true);
        self.settle();
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn starts_without_a_network() {
    let rig = Rig::new().await;
    for id in ALL {
        rig.server.set(&format!("/{id}.txt"), Reply::status(503));
    }
    let manager = rig.open_with(|setup| setup.first_check = Duration::ZERO);
    let shipped = "||shipped-main.test^\n||shipped-extra.test^\n";
    assert_eq!(manager.text(CHROMIUM), shipped);
    let ready = manager.current(CHROMIUM).unwrap();
    assert_eq!(ready.generation, 1);
    assert_eq!(ready.sha256, digest(shipped.as_bytes()));
    assert!(ready.path.is_absolute());
    // The download failed, and the shell can say so.
    wait("an error", || {
        manager
            .one("late")
            .error
            .filter(|e| *e == FetchError::Offline)
    });
    let main = manager.one("main");
    assert_eq!((main.rules, main.updated, main.error), (10, None, None));
    assert_eq!(manager.text(CHROMIUM), shipped);
    // Each engine gets its own file when it is first used.
    assert!(!rig.names("rules").is_empty());
    assert_eq!(manager.current(GECKO).unwrap().generation, 2);
    // Without a network nothing is tried at all.
    manager.network(false, false);
    rig.server.take();
    rig.later(30 * DAY);
    manager.update(false);
    manager.settle();
    assert_eq!(rig.server.take(), [""; 0]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_damaged_store_never_stops_the_start() {
    let rig = Rig::new().await;
    let manager = rig.open();
    manager.refresh();
    let good = manager.text(CHROMIUM);
    assert!(good.contains("||main9.test^"));
    let rules = manager.current(CHROMIUM).unwrap().path;
    drop(manager);

    let shipped = "||shipped-main.test^\n||shipped-extra.test^\n";
    let damage = |path: &Path| {
        let mut bytes = fs::read(path).unwrap();
        let middle = bytes.len() / 2;
        bytes[middle] ^= 0x55;
        fs::write(path, bytes).unwrap();
    };
    // Losing the newest set only costs a compile.
    for broken in ["", "{", "{\"version\":99}", "[1]", "\0\0\0\0"] {
        fs::write(rig.file("current.json"), broken).unwrap();
        let manager = rig.open();
        assert_eq!(manager.text(CHROMIUM), good, "{broken}");
    }
    fs::remove_file(&rules).unwrap();
    assert_eq!(rig.open().text(CHROMIUM), good);
    fs::write(&rules, "short").unwrap();
    assert_eq!(rig.open().text(CHROMIUM), good);
    // The same size with other bytes: only the helper notices.
    damage(&rules);
    let manager = rig.open();
    let bad = manager.current(CHROMIUM).unwrap();
    manager.refuse(CHROMIUM, &bad.sha256);
    assert_eq!(manager.text(CHROMIUM), good);
    drop(manager);

    // A damaged text is replaced by the shipped one.
    damage(&rig.file("lists/main.txt.gz"));
    fs::remove_file(rig.file("current.json")).unwrap();
    let manager = rig.open();
    let text = manager.text(CHROMIUM);
    assert!(text.contains("||shipped-main.test^") && text.contains("||extra9.test^"));
    assert!(manager.one("main").updated.is_none());
    drop(manager);
    // So is a whole list that is not the one we accepted.
    let other = b"||other.test^\n";
    let file = store::pack(&rig.file("lists"), other).unwrap();
    file.persist(rig.file("lists/extra.txt.gz")).unwrap();
    fs::remove_file(rig.file("current.json")).unwrap();
    let text = rig.open().text(CHROMIUM);
    assert!(text.contains("||shipped-extra.test^") && !text.contains("||other.test^"));
    // Without its state, no text can be trusted.
    fs::write(rig.file("state.json"), "{}").unwrap();
    fs::remove_file(rig.file("current.json")).unwrap();
    let manager = rig.open();
    assert_eq!(manager.text(CHROMIUM), shipped);
    drop(manager);
    // Even a damaged shipped list only leaves itself out.
    damage(&rig.seed.path().join("main.txt.gz"));
    fs::remove_file(rig.file("current.json")).unwrap();
    assert_eq!(rig.open().text(CHROMIUM), "||shipped-extra.test^\n");
}

#[tokio::test(flavor = "multi_thread")]
async fn an_update_publishes_a_new_generation() {
    let rig = Rig::new().await;
    let manager = rig.open();
    manager.select(select(&["main", "late"]));
    let first = manager.current(CHROMIUM).unwrap();
    let mut news = manager.subscribe();
    assert_eq!(*news.borrow_and_update(), 1);
    rig.server.set(
        "/main.txt",
        Reply::text(rules("new", 12)).header("ETag", "\"1\""),
    );
    manager.refresh();
    wait("a generation", || news.has_changed().unwrap().then_some(()));
    let second = manager.current(CHROMIUM).unwrap();
    assert_eq!(second.generation, 2);
    assert_eq!(*news.borrow_and_update(), 2);
    assert!(manager.text(CHROMIUM).contains("||new11.test^"));
    // The set before it stays on disk.
    assert!(first.path.is_file() && first != second);
    let main = manager.one("main");
    assert_eq!(
        (main.rules, main.updated, main.updating),
        (12, Some(START), false)
    );
    assert_eq!(manager.one("off").updated, None);

    // A restart uses the saved file, without compiling or downloading.
    drop(manager);
    rig.server.take();
    rig.later(HOUR);
    let broken = |setup: &mut Setup| {
        setup.compiler = Compiler::Process(Launch {
            program: "/nonexistent".into(),
            args: Vec::new(),
            env: Vec::new(),
        })
    };
    let manager = rig.open_with(broken);
    manager.select(select(&["main", "late"]));
    assert_eq!(manager.current(CHROMIUM).unwrap(), second);
    assert_eq!(rig.server.take(), [""; 0]);
    // The ETag survived as well, and an unchanged list is no news.
    let mut news = manager.subscribe();
    news.borrow_and_update();
    manager.refresh();
    let seen = rig.server.seen();
    let main = seen.iter().find(|seen| seen.path == "/main.txt").unwrap();
    assert_eq!(main.header("if-none-match"), Some("\"1\""));
    assert!(!news.has_changed().unwrap());
    assert_eq!(manager.one("main").updated, Some(START + HOUR));
    drop(manager);

    // Another comment is a new text but the same rules.
    let manager = rig.open();
    manager.select(select(&["main", "late"]));
    manager.current(CHROMIUM).unwrap();
    rig.server.set(
        "/main.txt",
        Reply::text(format!("! today\n{}", rules("new", 12))),
    );
    manager.refresh();
    assert_eq!(manager.current(CHROMIUM).unwrap(), second);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_bad_download_keeps_the_last_good_rules() {
    let rig = Rig::new().await;
    for compiler in [process(), Compiler::thread(Arc::new(Fake))] {
        let thread = matches!(compiler, Compiler::Thread { .. });
        rig.server.set("/main.txt", Reply::text(rules("main", 10)));
        let manager = rig.open_with(|setup| {
            setup.compiler = compiler.clone();
            setup.limit = Duration::from_secs(3);
        });
        manager.select(select(&ALL));
        manager.current(CHROMIUM).unwrap();
        manager.refresh();
        let good = manager.current(CHROMIUM).unwrap();
        assert!(manager.text(CHROMIUM).contains("||main9.test^"));
        // The last one leaves a thread that never ends, so nothing follows.
        for (reply, error) in [
            (Reply::text("<html>Log in</html>"), FetchError::NotAList),
            (
                Reply::typed("text/html", rules("main", 10)),
                FetchError::NotAList,
            ),
            (Reply::text("! Title: Empty\n"), FetchError::NotAList),
            (Reply::text("not a rule\n".repeat(9)), FetchError::NotAList),
            // Six lines that do not parse against five that do.
            (
                Reply::text(rules("main", 5) + &"not a rule\n".repeat(6)),
                FetchError::NotAList,
            ),
            (Reply::status(404), FetchError::Refused),
            (Reply::status(500), FetchError::Offline),
            (
                Reply::redirect("https://127.0.0.1/x.txt"),
                FetchError::Refused,
            ),
            (
                Reply::text(rules("main", 10) + "||panic.test^\n"),
                FetchError::NotAList,
            ),
            (
                Reply::text(rules("main", 10) + "||hang.test^\n"),
                FetchError::NotAList,
            ),
        ] {
            rig.server.set("/main.txt", reply);
            manager.refresh();
            assert_eq!(manager.one("main").error, Some(error));
            assert_eq!(manager.current(CHROMIUM).unwrap(), good);
        }
        if thread {
            continue;
        }
        // The other lists are not held back, and neither is a better one.
        rig.server
            .set("/extra.txt", Reply::text(rules("newer", 10)));
        manager.refresh();
        assert!(manager.text(CHROMIUM).contains("||newer9.test^"));
        rig.server.set(
            "/main.txt",
            Reply::text(rules("main", 5) + &"not a rule\n".repeat(5)),
        );
        rig.later(2 * DAY);
        manager.refresh();
        assert_eq!(manager.one("main").error, None);
        assert_eq!(manager.one("main").rules, 5);
        assert!(rig.names("rules").len() <= 2);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_failed_compile_keeps_the_last_good_rules() {
    let rig = Rig::new().await;
    let manager = rig.open_with(|setup| setup.compiler = process());
    manager.select(select(&["main", "extra"]));
    let good = manager.current(CHROMIUM).unwrap();
    rig.server
        .set("/main.txt", Reply::text(rules("together.test/", 10)));
    manager.refresh();
    assert_eq!(manager.one("main").error, None);
    assert_eq!(manager.current(CHROMIUM).unwrap(), good);
    // Not tried again and again with the same lists.
    let compiled = || {
        let state: State = manager.inner.store.load(STATE);
        state.compiled["chromium"].clone()
    };
    let failed = compiled();
    assert_eq!(
        failed.error.as_deref(),
        Some("Compiling the filter lists stopped unexpectedly.")
    );
    rig.later(HOUR);
    for _ in 0..3 {
        manager.current(CHROMIUM).unwrap();
    }
    manager.settle();
    assert_eq!(compiled().at, failed.at);
    // An engine without an earlier set still gets the shipped lists.
    assert!(manager.text(GECKO).contains("||shipped-main.test^"));
    rig.server.set("/main.txt", Reply::text(rules("fixed", 10)));
    manager.refresh();
    for target in [CHROMIUM, GECKO] {
        assert!(manager.text(target).contains("||fixed9.test^"));
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_list_that_lost_its_rules_waits_for_a_second_opinion() {
    let rig = Rig::new().await;
    let manager = rig.open();
    let source = ListSource {
        url: rig.server.url("lists.test", "/mine.txt"),
        title: "Mine".into(),
        trusted: false,
        on: true,
    };
    let id = Id::from_u128(7);
    let selection = Selection {
        sources: vec![(id, source)],
        ..select(&["main"])
    };
    manager.select(selection);
    for path in ["/main.txt", "/mine.txt"] {
        rig.server.set(path, Reply::text(rules("big", 100)));
    }
    manager.refresh();
    let count = |id: &str| (manager.one(id).rules, manager.one(id).error);
    assert_eq!(count("main"), (100, None));

    let publish = |count: usize| {
        for path in ["/main.txt", "/mine.txt"] {
            rig.server.set(path, Reply::text(rules("small", count)));
        }
    };
    publish(49);
    manager.refresh();
    assert_eq!(count("main"), (100, Some(FetchError::Shrunk)));
    // The owner chose the other one. We know nothing about its size.
    assert_eq!(count(&id.to_string()), (49, None));
    rig.later(DAY - 1);
    manager.refresh();
    assert_eq!(count("main"), (100, Some(FetchError::Shrunk)));
    // A day later it is still that size, but not if it halves once more.
    rig.later(1);
    publish(20);
    manager.refresh();
    assert_eq!(count("main"), (100, Some(FetchError::Shrunk)));
    rig.later(DAY);
    manager.refresh();
    assert_eq!(count("main"), (20, None));
    // Back to normal in between: the next loss starts a new day.
    publish(100);
    manager.refresh();
    publish(30);
    manager.refresh();
    publish(100);
    rig.later(DAY);
    manager.refresh();
    publish(30);
    manager.refresh();
    assert_eq!(count("main"), (100, Some(FetchError::Shrunk)));
}

#[tokio::test(flavor = "multi_thread")]
async fn lists_that_do_not_fit_are_left_out() {
    let rig = Rig::new().await;
    rig.ship(&[("main", 499_985), ("extra", 10)]);
    let manager = rig.open();
    manager.select(select(&ALL));
    rig.server.set("/main.txt", Reply::status(503));
    manager.refresh();
    // `extra` took ten of the last fifteen. The others do not fit.
    assert_eq!(manager.one("extra").error, None);
    for id in ["late", "off"] {
        assert_eq!(manager.one(id).error, Some(FetchError::TooLarge));
        assert!(!rig.file(&format!("lists/{id}.txt.gz")).exists());
    }
    assert!(!manager.text(CHROMIUM).contains("late"));
}

#[tokio::test(flavor = "multi_thread")]
async fn switching_a_list_on_downloads_it() {
    let rig = Rig::new().await;
    let manager = rig.open();
    manager.select(select(&["main"]));
    manager.text(CHROMIUM);
    manager.settle();
    assert_eq!(rig.server.take(), [""; 0]);
    let source = |path: &str, on| ListSource {
        url: rig.server.url("home.test", path),
        title: "Mine".into(),
        trusted: false,
        on,
    };
    rig.server.set("/mine.txt", Reply::text("||mine.test^\n"));
    rig.server.set("/other.txt", Reply::text("||other.test^\n"));
    let id = Id::from_u128(9);
    let mine = |path, on| Selection {
        sources: vec![(id, source(path, on))],
        ..select(&["main", "off"])
    };
    manager.select(mine("/mine.txt", true));
    wait("both lists", || {
        let text = manager.text(CHROMIUM);
        (text.contains("||mine.test^") && text.contains("||off9.test^")).then_some(())
    });
    let mut paths = rig.server.take();
    paths.sort();
    assert_eq!(paths, ["/mine.txt", "/off.txt"]);
    // Another address is another list. The old text is not used for it.
    rig.server.set("/other.txt", Reply::status(503));
    manager.select(mine("/other.txt", true));
    wait("the change", || {
        (!manager.text(CHROMIUM).contains("||mine.test^")).then_some(())
    });
    manager.settle();
    assert_eq!(manager.one(&id.to_string()).rules, 0);
    rig.server.set("/other.txt", Reply::text("||other.test^\n"));
    manager.refresh();
    assert!(manager.text(CHROMIUM).contains("||other.test^"));
    // Off keeps the text, removed deletes it.
    let file = format!("lists/{id}.txt.gz");
    manager.select(mine("/other.txt", false));
    wait("the change", || {
        (!manager.text(CHROMIUM).contains("other")).then_some(())
    });
    assert!(rig.file(&file).is_file());
    manager.select(select(&[]));
    wait("no lists", || {
        (manager.text(CHROMIUM) == "||no-lists.invalid^\n").then_some(())
    });
    assert!(!rig.file(&file).exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn files_in_use_are_not_deleted() {
    let rig = Rig::new().await;
    let manager = rig.open();
    manager.select(select(&["main"]));
    // WebKitGTK keeps its own files here, and others may be in `rules`.
    fs::create_dir_all(rig.file("webkit/2.52/store")).unwrap();
    let webkit = rig
        .file("webkit/2.52/store")
        .join(format!("{}.json", "a".repeat(64)));
    for path in [
        &webkit,
        &rig.file("rules/notes.rules"),
        &rig.file("rules/x"),
    ] {
        fs::write(path, "other").unwrap();
    }
    let (first, guard) = manager.take(CHROMIUM).unwrap();
    let (_, second_guard) = manager.take(CHROMIUM).unwrap();
    let next = |name: &str| {
        rig.server.set("/main.txt", Reply::text(rules(name, 10)));
        manager.refresh();
        manager.current(CHROMIUM).unwrap()
    };
    let second = next("second");
    assert!(first.path.is_file() && second.path.is_file());
    let third = next("third");
    assert!(first.path.is_file() && second.path.is_file() && third.path.is_file());
    let fourth = next("fourth");
    assert!(first.path.is_file(), "a helper still uses this file");
    assert!(!second.path.exists() && third.path.is_file() && fourth.path.is_file());
    drop(guard);
    manager.settle();
    assert!(first.path.is_file(), "another helper still uses this file");
    drop(second_guard);
    wait("the clean-up", || (!first.path.exists()).then_some(()));
    assert_eq!(rig.names("rules").len(), 4);
    assert!(webkit.is_file());
    // A guard may outlive the manager, and a file of a crashed shell goes.
    let (_, guard) = manager.take(CHROMIUM).unwrap();
    drop(manager);
    drop(guard);
    fs::write(rig.file(&format!("rules/{}.rules", "b".repeat(64))), "old").unwrap();
    fs::create_dir(rig.file("rules/.tmpold")).unwrap();
    let _manager = rig.open();
    assert_eq!(rig.names("rules").len(), 4);
    assert!(!rig.file("rules/.tmpold").exists() && webkit.is_file());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_refused_file_is_not_offered_again() {
    let rig = Rig::new().await;
    let manager = rig.open();
    manager.select(select(&["main"]));
    let first = manager.current(CHROMIUM).unwrap();
    rig.server
        .set("/main.txt", Reply::text(rules("second", 10)));
    manager.refresh();
    let second = manager.current(CHROMIUM).unwrap();
    manager.refuse(CHROMIUM, "0".repeat(64).as_str());
    assert_eq!(manager.current(CHROMIUM).unwrap(), second);

    let mut news = manager.subscribe();
    news.borrow_and_update();
    manager.refuse(CHROMIUM, &second.sha256);
    let back = manager.current(CHROMIUM).unwrap();
    assert_eq!(back.sha256, first.sha256);
    assert!(
        back.generation > second.generation,
        "helpers only move forward"
    );
    assert_eq!(*news.borrow_and_update(), back.generation);
    manager.settle();
    assert_eq!(manager.current(CHROMIUM).unwrap(), back);
    drop(manager);
    let manager = rig.open();
    manager.select(select(&["main"]));
    manager.settle();
    assert_eq!(manager.current(CHROMIUM).unwrap(), back);
    // Then the lists that came with the app, whatever is switched on.
    manager.refuse(CHROMIUM, &back.sha256);
    let shipped = manager.current(CHROMIUM).unwrap();
    assert!(manager.text(CHROMIUM).contains("||shipped-extra.test^"));
    // Nothing is left now. The caller learns that, instead of getting a file
    // that cannot work.
    manager.refuse(CHROMIUM, &shipped.sha256);
    assert!(manager.current(CHROMIUM).is_err());
    // New rules end it.
    rig.server.set("/main.txt", Reply::text(rules("third", 10)));
    manager.refresh();
    assert!(manager.text(CHROMIUM).contains("||third9.test^"));
}

#[tokio::test(flavor = "multi_thread")]
async fn webkit_gets_its_last_good_lists_at_once() {
    let rig = Rig::new().await;
    let manager = rig.open();
    manager.select(select(&["main"]));
    let (first, guard) = manager.webkit(WEBKIT, "@@||mine.test^").unwrap();
    // In the order of the compiler, and equal lists once.
    assert_eq!(first.lists.len(), 2);
    let read = |ready: &WebKitReady, n: usize| {
        let path = ready.dir.join(format!("{}.json", ready.lists[n]));
        let text = fs::read_to_string(path).unwrap();
        assert_eq!(digest(text.as_bytes()), ready.lists[n]);
        text
    };
    assert!(read(&first, 0).contains("shipped-main") && read(&first, 0).contains("@@||mine.test^"));
    assert!(read(&first, 1).contains("second"));
    let mut news = manager.subscribe();
    news.borrow_and_update();
    let (same, _) = manager.webkit(WEBKIT, "@@||changed.test^").unwrap();
    assert_eq!(same, first, "the caller never waits for a new set");
    wait("a generation", || news.has_changed().unwrap().then_some(()));
    let (second, _) = manager.webkit(WEBKIT, "@@||changed.test^").unwrap();
    assert!(second.generation > first.generation);
    assert!(read(&second, 0).contains("@@||changed.test^"));
    assert!(read(&first, 0).contains("@@||mine.test^"));
    drop(guard);

    let ladybird = Target {
        flavor: Flavor::Ladybird,
        mobile: false,
    };
    let (text, _guard) = manager.ladybird(ladybird).unwrap();
    assert_eq!(
        fs::read_to_string(&text.path).unwrap(),
        "||shipped-main.test^\n"
    );
    assert!(text.path.ends_with(format!("{}.txt", text.sha256)));
}

#[tokio::test(flavor = "multi_thread")]
async fn lists_are_refreshed_in_time() {
    let rig = Rig::new().await;
    let manager = rig.open_with(|setup| setup.first_check = Duration::ZERO);
    manager.select(select(&["main", "extra", "late"]));
    manager.text(CHROMIUM);
    // Only the list that did not come with the app.
    wait("the first check", || manager.one("late").updated);
    manager.settle();
    assert_eq!(rig.server.take(), ["/late.txt"]);
    // Due, but each at its own moment within half an hour.
    rig.later(5 * DAY - HOUR - 1);
    manager.update(false);
    manager.settle();
    assert_eq!(rig.server.take(), [""; 0]);
    rig.later(1);
    manager.update(false);
    let plans = wait("two plans", || {
        let shared = manager.inner.lock();
        let plans = shared.state.lists.iter();
        let plans: Vec<_> = plans
            .filter_map(|(id, list)| Some((id.clone(), list.planned?)))
            .collect();
        (plans.len() == 2).then_some(plans)
    });
    let now = rig.now.load(Ordering::SeqCst);
    assert!(
        plans
            .iter()
            .all(|(_, at)| (now..=now + HOUR / 2).contains(at))
    );
    // The browser closes before that. The plan still holds afterwards.
    drop(manager);
    rig.server.take();
    let manager = rig.open_with(|setup| setup.first_check = Duration::ZERO);
    rig.later(HOUR / 2);
    manager.select(select(&["main", "extra"]));
    manager.update(false);
    wait("the refresh", || {
        manager
            .one("main")
            .updated
            .and(manager.one("extra").updated)
    });
    manager.settle();

    // A metered network waits for a week, unless the owner asks.
    rig.server.take();
    manager.network(true, true);
    rig.later(6 * DAY);
    manager.update(false);
    manager.settle();
    assert_eq!(rig.server.take(), [""; 0]);
    manager.refresh();
    assert_eq!(rig.server.take().len(), 2);

    // After a failure, one hour. Then it may start within half an hour.
    manager.network(false, true);
    rig.server.set("/main.txt", Reply::status(503));
    manager.refresh();
    rig.server.take();
    rig.later(HOUR - 1);
    manager.update(false);
    manager.settle();
    assert_eq!(rig.server.take(), [""; 0]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_preview_describes_a_list_without_adding_it() {
    let rig = Rig::new().await;
    let manager = rig.open_with(|setup| setup.compiler = process());
    let list = format!(
        "! Title: A \u{202e}list\n! Homepage: https://lists.test/about\n{}\
         ##.ad\nmy.test##+js(set-constant)\nmy.test##+js(trusted-set-cookie)\nnot a rule\n",
        rules("ad", 30)
    );
    rig.server.set("/new.txt", Reply::text(list.clone()));
    let url = rig.server.url("lists.test", "/new.txt?key=1");
    rig.server.set("/new.txt?key=1", Reply::text(list.clone()));
    let preview = manager.preview(&url, Trust::Standard).await.unwrap();
    assert_eq!(
        (preview.url.as_str(), preview.title.as_str()),
        (url.as_str(), "A list")
    );
    assert_eq!(preview.home.as_deref(), Some("https://lists.test/about"));
    assert_eq!(preview.bytes, list.len() as u64);
    let found = &preview.summary;
    assert_eq!(
        (found.network, found.cosmetic, found.scriptlets),
        (30, 1, 1)
    );
    assert_eq!((found.needs_trust, found.unsupported), (1, 1));
    assert_eq!(preview.sample.len(), 20);
    assert_eq!(preview.sample[0], "||ad0.test^");
    let trusted = manager.preview(&url, Trust::Trusted).await.unwrap();
    assert_eq!(trusted.summary.needs_trust, 0);

    rig.server.set(
        "/plain.txt?key=1",
        Reply::text("! Homepage: javascript:1\n||ad.test^"),
    );
    let url = rig.server.url("lists.test", "/plain.txt?key=1");
    let plain = manager.preview(&url, Trust::Standard).await.unwrap();
    assert!(plain.title.ends_with("/plain.txt") && plain.home.is_none());
    for (url, error) in [
        ("http://lists.test/", FetchError::Address),
        ("lists.test", FetchError::Address),
        (
            &rig.server.url("lists.test", "/missing"),
            FetchError::Refused,
        ),
        ("https://missing.test/", FetchError::Offline),
    ] {
        let result = manager.preview(url, Trust::Standard).await;
        assert_eq!(result.err(), Some(error), "{url}");
    }
    assert_eq!(rig.names("lists"), [""; 0]);
    assert_eq!(manager.status().len(), ALL.len());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_list_with_includes_survives_a_restart() {
    let rig = Rig::new().await;
    let manager = rig.open();
    manager.select(select(&["main"]));
    let main = format!("{}!#include part.txt\n", rules("main", 10));
    rig.server.set(
        "/main.txt",
        Reply::text(main.clone()).header("ETag", "\"a\""),
    );
    rig.server.set(
        "/part.txt",
        Reply::text("||part.test^\n").header("ETag", "\"b\""),
    );
    manager.refresh();
    let want = rules("main", 10) + "||part.test^\n";
    assert_eq!(manager.text(CHROMIUM), want);
    let mut text = String::new();
    let file = fs::File::open(rig.file("lists/main.txt.gz")).unwrap();
    GzDecoder::new(file).read_to_string(&mut text).unwrap();
    assert_eq!(text, want);
    drop(manager);
    let manager = rig.open();
    manager.select(select(&["main"]));
    assert_eq!(manager.text(CHROMIUM), want);
    let ask = || {
        rig.server.take();
        let before = rig.server.seen().len();
        manager.refresh();
        let seen = rig.server.seen().split_off(before);
        seen.iter()
            .map(|one| one.header("if-none-match").map(str::to_owned))
            .collect::<Vec<_>>()
    };
    assert_eq!(ask(), [Some("\"a\"".into()), Some("\"b\"".into())]);
    // Only a part changed.
    rig.server.set(
        "/part.txt",
        Reply::text("||other.test^\n").header("ETag", "\"c\""),
    );
    ask();
    assert!(
        manager
            .text(CHROMIUM)
            .ends_with("||main9.test^\n||other.test^\n")
    );
    // Without the separate files every part is asked for in full.
    fs::remove_file(rig.file("lists/main.parts.gz")).unwrap();
    assert_eq!(ask(), [None, None]);
}

#[tokio::test]
async fn one_manager_owns_the_folder() {
    let rig = Rig::new().await;
    let _first = rig.open();
    let second = Manager::open_on_thread(rig.data.path(), rig.seed.path());
    let error = second.err().unwrap().to_string();
    assert!(error.contains("already open in Mellow Next"), "{error}");
    assert!(error.contains(rig.data.path().to_str().unwrap()));
    // No list would ever update in a program that forgot its first line.
    let other = tempdir().unwrap();
    let error = Manager::open(other.path(), rig.seed.path()).err().unwrap();
    assert!(error.to_string().contains("worker()"));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_dropped_manager_lets_go_of_the_folder_at_once() {
    let rig = Rig::new().await;
    for slow in ["||hang.test^\n", ""] {
        rig.server
            .set("/late.txt", Reply::text(rules("late", 10) + slow));
        let first = rig.open();
        first.select(select(&["late"]));
        first.update(true);
        // Drop it while it downloads, and while a thread that cannot be
        // stopped compiles.
        wait("a download", || rig.server.take().pop());
        let inner = first.inner.clone();
        drop(first);
        let second = rig.open();
        let old = fs::read(rig.file("state.json")).unwrap();
        std::thread::sleep(Duration::from_millis(300));
        assert_eq!(
            fs::read(rig.file("state.json")).unwrap(),
            old,
            "the old one still writes"
        );
        assert!(second.text(CHROMIUM).contains("||shipped-main.test^"));
        // Whatever part of the old one still runs cannot write.
        let file = store::pack(&rig.file("lists"), b"||old.test^\n").unwrap();
        assert!(inner.store.accept("late", file, None).is_err());
        assert!(inner.store.save(SETS, &Sets::default()).is_err());
        let dir = tempfile::tempdir_in(rig.file("rules")).unwrap();
        let name = format!("{}.rules", digest(b"old"));
        fs::write(dir.path().join(&name), "old").unwrap();
        assert!(
            inner
                .publish("chromium", &dir, std::slice::from_ref(&name), "".into())
                .is_err()
        );
        assert!(!rig.file("rules").join(name).exists());
    }
}

fn with_core(rig: &Rig) -> Arc<Manager> {
    rig.open_with(|setup| setup.compiler = Compiler::thread(Arc::new(worker::Core)))
}

fn compiled_policy(manager: &Manager) -> Arc<mellow_blocking::Policy> {
    use mellow_blocking::{Base, Library, Overlay, Policy};
    let ready = manager.current(CHROMIUM).unwrap();
    let base = Base::open(
        fs::read(ready.path).unwrap(),
        hex::decode(ready.sha256).unwrap().try_into().unwrap(),
    )
    .unwrap();
    let library = Library::open(include_bytes!("../../../resources/ublock/library.json")).unwrap();
    let policy = Policy::new(base, library, &Overlay::default()).unwrap();
    assert!(policy.self_check());
    policy
}

fn blocks(policy: &mellow_blocking::Policy, name: &str) -> bool {
    use mellow_blocking::{Kind, Query, Verdict};
    let url = format!("https://{name}.test/ad.js");
    policy.check(&Query {
        url: &url,
        top: "https://site.test/",
        source: "https://site.test/",
        kind: Kind::Script,
        method: "GET",
    }) == Verdict::Block
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn bad_directive_keeps_the_downloaded_copy_while_another_list_updates() {
    let rig = Rig::new().await;
    let manager = with_core(&rig);
    manager.select(select(&["main", "extra"]));
    manager.refresh();
    let before = compiled_policy(&manager);
    assert!(blocks(&before, "main9"));
    rig.server.set(
        "/main.txt",
        Reply::text("! header\n!#if (\n".to_string() + &rules("broken", 10)),
    );
    rig.server
        .set("/extra.txt", Reply::text(rules("fresh", 10)));
    manager.refresh();
    let after = compiled_policy(&manager);
    assert!(blocks(&after, "main9") && blocks(&after, "fresh9"));
    assert!(!blocks(&after, "broken9") && !blocks(&after, "extra9"));
    assert!(blocks(&before, "extra9"));
    assert_eq!(
        manager.one("main").error,
        Some(FetchError::Directive { line: 2 })
    );
    assert_eq!(manager.one("extra").error, None);
    drop(manager);
    let reopened = with_core(&rig);
    assert_eq!(
        reopened.one("main").error,
        Some(FetchError::Directive { line: 2 })
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_new_custom_list_with_a_bad_directive_is_left_out() {
    let rig = Rig::new().await;
    let manager = with_core(&rig);
    let id = Id::from_u128(7);
    rig.server.set(
        "/mine.txt",
        Reply::text("! custom\n||broken.test^\n!#endif\n"),
    );
    manager.select(Selection {
        sources: vec![(
            id,
            ListSource {
                url: rig.server.url("lists.test", "/mine.txt"),
                title: "Mine".into(),
                trusted: false,
                on: true,
            },
        )],
        ..select(&["main"])
    });
    manager.refresh();
    let status = manager.one(&id.to_string());
    assert_eq!(status.error, Some(FetchError::Directive { line: 3 }));
    assert_eq!((status.rules, status.updated), (0, None));
    let policy = compiled_policy(&manager);
    assert!(!blocks(&policy, "broken") && blocks(&policy, "main9"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn two_bad_directives_report_their_own_lines_in_one_update() {
    let rig = Rig::new().await;
    let manager = with_core(&rig);
    manager.select(select(&["main", "extra", "late"]));
    manager.refresh();
    let _ = compiled_policy(&manager);
    rig.server.set(
        "/main.txt",
        Reply::text("!#if env_mobile\n||changed.test^\n"),
    );
    rig.server.set(
        "/extra.txt",
        Reply::text("! header\n||changed.test^\n!#else\n"),
    );
    rig.server.set("/late.txt", Reply::text(rules("fresh", 10)));
    manager.refresh();
    assert_eq!(
        manager.one("main").error,
        Some(FetchError::Directive { line: 1 })
    );
    assert_eq!(
        manager.one("extra").error,
        Some(FetchError::Directive { line: 3 })
    );
    assert_eq!(manager.one("late").error, None);
    let after = compiled_policy(&manager);
    assert!(blocks(&after, "main9") && blocks(&after, "extra9") && blocks(&after, "fresh9"));
    assert!(!blocks(&after, "changed"));
}

#[tokio::test(flavor = "multi_thread")]
async fn old_formats_and_unused_engines_give_their_space_back() {
    let rig = Rig::new().await;
    let manager = rig.open();
    let chromium = manager.current(CHROMIUM).unwrap();
    manager.current(GECKO).unwrap();
    drop(manager.webkit(WEBKIT, "").unwrap());
    // Both engines have the same rules here, so they share one file.
    assert_eq!(rig.names("rules").len(), 3);
    drop(manager);
    // An update of the browser brought another compiler.
    let sets = fs::read_to_string(rig.file("current.json")).unwrap();
    let older = sets.replace(mellow_blocking::FORMAT, "Mellow-0");
    assert_ne!(sets, older);
    fs::write(rig.file("current.json"), older).unwrap();
    let manager = rig.open();
    assert_eq!(rig.names("rules"), [""; 0]);
    let again = manager.current(CHROMIUM).unwrap();
    assert!(again.path.is_file() && again.generation > chromium.generation);
    drop(manager.webkit(WEBKIT, "").unwrap());
    // Chromium stays in use, WebKit does not.
    for _ in 0..4 {
        rig.later(10 * DAY);
        manager.current(CHROMIUM).unwrap();
    }
    drop(manager);
    let manager = rig.open();
    assert_eq!(rig.names("rules"), [format!("{}.rules", again.sha256)]);
    assert_eq!(manager.current(CHROMIUM).unwrap(), again);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_unchanged_custom_list_is_compared_here() {
    let rig = Rig::new().await;
    let manager = rig.open();
    let id = Id::from_u128(11);
    let source = ListSource {
        url: rig.server.url("lists.test", "/mine.txt"),
        title: "Mine".into(),
        trusted: false,
        on: true,
    };
    let list = |name: &str| Reply::text(rules(name, 10)).header("ETag", "\"browser-7\"");
    rig.server.set("/mine.txt", list("mine"));
    manager.select(Selection {
        sources: vec![(id, source)],
        ..select(&["main"])
    });
    manager.current(CHROMIUM).unwrap();
    manager.refresh();
    let first = manager.current(CHROMIUM).unwrap();
    assert!(manager.text(CHROMIUM).contains("||mine9.test^"));
    let compiled = || {
        let state: State = manager.inner.store.load(STATE);
        state.compiled["chromium"].at
    };
    let before = compiled();
    let saved = fs::read_to_string(rig.file("state.json")).unwrap();
    assert!(!saved.contains("browser-7"), "{saved}");

    rig.server.take();
    rig.later(HOUR);
    let start = rig.server.seen().len();
    manager.refresh();
    let seen = rig.server.seen().split_off(start);
    let mine = seen.iter().find(|seen| seen.path == "/mine.txt").unwrap();
    assert_eq!(mine.header("if-none-match"), None);
    // Sent in full, found equal, and nothing was compiled for it.
    assert_eq!(manager.one(&id.to_string()).updated, Some(START + HOUR));
    assert_eq!(manager.current(CHROMIUM).unwrap(), first);
    assert_eq!(compiled(), before);

    rig.server.set("/mine.txt", list("changed"));
    manager.refresh();
    assert!(manager.text(CHROMIUM).contains("||changed9.test^"));
    assert_eq!(compiled(), START + HOUR);
}
