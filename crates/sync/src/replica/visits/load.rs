//! A made-up profile with a long history. It prints timings for comparison
//! and only fails on wrong results, never on a slow machine.
use super::*;
use crate::{Binding, Client, Key, Profile};
use mellow_model::{Command, HOME, Placement};
use mellow_wire::Stream;
use serde_json::{Value, json};
use std::{
    path::Path,
    sync::{
        Barrier,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

const VISITS: usize = 100_000;
/// Each address is visited five times, spread over the whole timeline.
const PAGES: usize = 20_000;
const TABS: usize = 200;
const START: i64 = 1_600_000_000_000_000;
const STEP: i64 = 1_000_000_000;
const ROUNDS: usize = 30;
/// Time between two sidebar edits, and a cap for a very slow search.
const PAUSE: Duration = Duration::from_millis(5);
const EDITS: usize = 1_000;

const OLDEST: &str = "  harbour   CEDAR quiet ";
const REPEAT: &str = "notes  PAGE-00017";
const MISSING: &str = "quiet zinnia";

fn micros(n: usize) -> i64 {
    START + n as i64 * STEP
}

fn us(time: Duration) -> u64 {
    time.as_micros() as u64
}

fn spread(mut times: Vec<Duration>) -> Value {
    times.sort_unstable();
    let at = |pct: usize| us(times[(times.len() * pct).div_ceil(100) - 1]);
    if times.is_empty() {
        return json!({"count": 0});
    }
    json!({"count": times.len(), "p50_us": at(50), "p95_us": at(95), "worst_us": at(100)})
}

/// Resident memory of the whole test process, where Linux reports it.
fn resident_kb() -> Option<u64> {
    let status = std::fs::read_to_string("/proc/self/status").ok()?;
    let line = status.lines().find(|line| line.starts_with("VmRSS:"))?;
    line.split_whitespace().nth(1)?.parse().ok()
}

/// Seal every row like a real visit, but share transactions between them.
/// Returns the oldest visit and the repeats of one address, newest first.
fn seed(db: &mut Replica) -> Result<(Id, Vec<Id>)> {
    let mut oldest = Id::nil();
    let mut repeats = Vec::new();
    for first in (0..VISITS).step_by(5_000) {
        db.visit_write(|db, progress| {
            for n in first..(first + 5_000).min(VISITS) {
                let page = n % PAGES;
                let mut item = VisitRecord {
                    id: Id::new_v4(),
                    micros: progress.record(micros(n))?,
                    url: format!("https://orchard.test/articles/page-{page:05}?from=reading-list"),
                    title: format!("Field notes from the northern orchard, part {page}"),
                };
                if n == 0 {
                    item.url = "https://harbour.test/boats".into();
                    item.title = "Cedar boats on a quiet morning".into();
                    oldest = item.id;
                } else if page == 17 {
                    repeats.insert(0, item.id);
                }
                db.put_visit(&item, false, 0)?;
            }
            Ok(())
        })?;
    }
    Ok((oldest, repeats))
}

struct Edit {
    /// Until the writer lock was free, and until the edit was published.
    waited: Duration,
    saved: Duration,
}

fn edits(list: &[Edit]) -> Value {
    json!({
        "lock_wait": spread(list.iter().map(|e| e.waited).collect()),
        "saved": spread(list.iter().map(|e| e.saved).collect()),
    })
}

struct Sidebar<'a> {
    client: &'a Client,
    tab: Id,
    revision: Id,
    count: usize,
}

impl<'a> Sidebar<'a> {
    fn new(client: &'a Client) -> Result<Self> {
        let tab = Id::new_v4();
        let revision = client.edit_batch(|_, push| {
            for n in 0..TABS {
                push(Command::Open {
                    id: if n + 1 == TABS { tab } else { Id::new_v4() },
                    at: Placement::end(HOME),
                    title: format!("Tab {n}"),
                    url: format!("https://tabs.test/{n}"),
                });
            }
            Ok(())
        })?;
        Ok(Self {
            client,
            tab,
            revision,
            count: 0,
        })
    }

    fn title(&self) -> String {
        format!("Renamed {} times", self.count)
    }

    /// An ordinary rename through the same commit as the browser's sidebar.
    fn edit(&mut self) -> Result<Edit> {
        self.count += 1;
        let command = Command::Rename {
            id: self.tab,
            prior: self.revision,
            title: self.title(),
        };
        let mut waited = Duration::ZERO;
        let start = Instant::now();
        self.revision = self.client.edit_batch(|_, push| {
            waited = start.elapsed();
            push(command);
            Ok(())
        })?;
        let saved = start.elapsed();
        ensure!(self.client.snapshot().last_edit == Some(self.revision));
        Ok(Edit { waited, saved })
    }

    /// Rename the tab repeatedly while another thread searches. Every edit
    /// listed here started before the search returned.
    fn during<T: Send>(
        &mut self,
        search: impl FnOnce() -> Result<T> + Send,
    ) -> Result<(T, Duration, Vec<Edit>)> {
        let gate = Barrier::new(2);
        let done = AtomicBool::new(false);
        thread::scope(|scope| {
            let reader = scope.spawn(|| {
                gate.wait();
                let start = Instant::now();
                let result = search();
                let elapsed = start.elapsed();
                done.store(true, Ordering::Release);
                (result, elapsed)
            });
            gate.wait();
            let mut list = Vec::new();
            let mut outcome = Ok(());
            while list.len() < EDITS {
                thread::sleep(PAUSE);
                if done.load(Ordering::Acquire) {
                    break;
                }
                match self.edit() {
                    Ok(edit) => list.push(edit),
                    Err(error) => {
                        outcome = Err(error);
                        break;
                    }
                }
            }
            let (result, elapsed) = reader.join().expect("The search panicked.");
            outcome?;
            Ok((result?, elapsed, list))
        })
    }
}

fn assert_sealed(dir: &Path) -> Result<()> {
    for file in std::fs::read_dir(dir)? {
        let bytes = std::fs::read(file?.path())?;
        for marker in ["orchard.test", "harbour.test", "Field notes", "Cedar boats"] {
            assert!(!bytes.windows(marker.len()).any(|w| w == marker.as_bytes()));
        }
    }
    Ok(())
}

#[test]
#[ignore = "Run the 100,000-visit search comparison in release mode"]
fn long_history_search() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("store.sqlite");
    let key = Key::generate().encode();
    let binding = Binding {
        device: Id::new_v4(),
        stream: Stream {
            server: Id::new_v4(),
            scope: Id::new_v4(),
            epoch: Id::new_v4(),
        },
    };
    let open = || Replica::open(&path, binding, Key::decode(&key)?);

    let mut db = open()?;
    let start = Instant::now();
    let (oldest, repeats) = seed(&mut db)?;
    let seeded = start.elapsed();
    assert_eq!(repeats.len(), VISITS / PAGES);
    let rows: usize = db
        .db
        .query_row("SELECT count(*) FROM visits", [], |r| r.get(0))?;
    assert_eq!(rows, VISITS);
    drop(db);

    // Without another thread, one call is exactly one hold of the writer
    // lock. The last call also searches the finished index.
    let mut db = open()?;
    let query = VisitQuery::new(OLDEST);
    let mut slices = Vec::new();
    let found = loop {
        let start = Instant::now();
        let page = db.visit_page(&query, None, 81, false)?;
        slices.push(start.elapsed());
        if let Some(page) = page {
            break page;
        }
    };
    assert_eq!(found.iter().map(|v| v.id).collect::<Vec<_>>(), [oldest]);
    assert_eq!(slices.len(), VISITS / SLICE + 1);
    let alone: Duration = slices.iter().sum();
    let last = slices.pop().context("No slices.")?;
    drop(db);

    // This client stays offline, so it never dials the address.
    let runtime = tokio::runtime::Runtime::new()?;
    let guard = runtime.enter();
    let profile = Profile {
        endpoint: "ws://127.0.0.1:9/v1/live".into(),
        token: Key::generate().encode(),
        binding,
        key: key.clone(),
    };
    let start = Instant::now();
    let client = Client::start_with_network(&path, profile, false)?;
    let opened = start.elapsed();
    let mut sidebar = Sidebar::new(&client)?;
    let mut idle = Vec::new();
    for _ in 0..ROUNDS {
        thread::sleep(PAUSE);
        idle.push(sidebar.edit()?);
    }

    let before = resident_kb();
    let (found, cold, busy) = sidebar.during(|| client.visits(&query, None, 81, false))?;
    assert_eq!(found.iter().map(|v| v.id).collect::<Vec<_>>(), [oldest]);
    let after = resident_kb();
    let text: usize = {
        let db = client.shared.db.lock().unwrap();
        let index = &db.state.as_ref().context("Locked.")?.visits;
        assert_eq!(index.records.len(), VISITS);
        index
            .records
            .values()
            .map(|(item, text, _)| item.url.capacity() + item.title.capacity() + text.capacity())
            .sum()
    };

    let mut warm = serde_json::Map::new();
    let deep = Some((micros(100), Id::nil()));
    for (name, text, before, limit, distinct, expected) in [
        ("newest_page", "", None, 81, false, 81),
        ("older_page", "", deep, 81, false, 81),
        ("repeat_visits", REPEAT, None, 81, false, VISITS / PAGES),
        ("repeat_address", REPEAT, None, 13, true, 1),
        ("oldest_visit", OLDEST, None, 81, false, 1),
        ("no_match", MISSING, None, 81, false, 0),
        ("recent_addresses", "", None, 250, true, 250),
    ] {
        let query = VisitQuery::new(text);
        let mut times = Vec::new();
        for _ in 0..ROUNDS {
            let start = Instant::now();
            let page = client.visits(&query, before, limit, distinct)?;
            times.push(start.elapsed());
            assert_eq!(page.len(), expected, "{name}");
            assert!(page.windows(2).all(|pair| pair[0].micros > pair[1].micros));
            if name == "repeat_visits" {
                assert!(page.iter().map(|v| v.id).eq(repeats.iter().copied()));
            }
        }
        warm.insert(name.into(), spread(times));
    }

    // Each search reads the whole index under one hold of the writer lock.
    // They follow each other directly, unlike a person typing.
    let missing = VisitQuery::new(MISSING);
    let ((), _, scanning) = sidebar.during(|| {
        for _ in 0..ROUNDS {
            ensure!(client.visits(&missing, None, 81, false)?.is_empty());
        }
        Ok(())
    })?;

    assert_sealed(dir.path())?;
    let (tab, title, count) = (sidebar.tab, sidebar.title(), sidebar.count);
    let start = Instant::now();
    client.lock()?;
    let locked = start.elapsed();
    assert!(client.visits(&query, None, 81, false).is_err());
    drop(client);
    drop(guard);
    drop(runtime);
    let db = open()?;
    assert_eq!(db.pending_count()?, TABS + count);
    assert_eq!(
        db.view().context("Locked.")?.label(tab),
        Some(title.as_str())
    );
    drop(db);
    assert_sealed(dir.path())?;

    println!(
        "{}",
        serde_json::to_string_pretty(&json!({
            "metric": "long_history_search",
            "optimized": !cfg!(debug_assertions),
            "visits": VISITS,
            "addresses": PAGES,
            "tabs": TABS,
            "seed_us": us(seeded),
            "open_us": us(opened),
            "cold_alone": {
                "total_us": us(alone),
                "lock_holds": spread(slices),
                "last_hold_with_search_us": us(last),
            },
            "cold_with_edits_us": us(cold),
            "warm": warm,
            "edits_idle": edits(&idle),
            "edits_during_cold_search": edits(&busy),
            "edits_during_warm_scans": edits(&scanning),
            "index_text_bytes": text,
            "resident_kb": {"before_search": before, "after_search": after},
            "lock_vault_us": us(locked),
        }))?
    );
    Ok(())
}
