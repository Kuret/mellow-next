//! The budgets of the blocker's design, section 8, and how to measure them.
use anyhow::{Context, Result, ensure};
use std::{fmt, fs, time::Duration};

/// Times of one thing. Percentiles are of the samples themselves.
#[derive(Clone, Debug, Default)]
pub struct Samples(Vec<Duration>);

impl Samples {
    pub fn add(&mut self, time: Duration) {
        self.0.push(time);
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// The smallest sample that at least `percent` of all samples don't exceed.
    pub fn percentile(&self, percent: usize) -> Duration {
        let mut times = self.0.clone();
        times.sort_unstable();
        let rank = (times.len() * percent).div_ceil(100).max(1);
        times.get(rank - 1).copied().unwrap_or_default()
    }
}

/// A limit on a percentile of some samples.
#[derive(Clone, Copy, Debug)]
pub struct Budget {
    pub name: &'static str,
    pub percent: usize,
    pub limit: Duration,
    /// Fewer samples than this prove nothing.
    pub least: usize,
}

const fn budget(name: &'static str, percent: usize, micros: u64, least: usize) -> Budget {
    Budget {
        name,
        percent,
        limit: Duration::from_micros(micros),
        least,
    }
}

pub const RULES_READY: Budget = budget("rules ready", 95, 30_000, 20);
pub const RULES_READY_PHONE: Budget = budget("rules ready, phone", 95, 80_000, 20);
pub const CHROMIUM_FIRST_REQUEST: Budget = budget("launch to first request", 95, 700_000, 20);
pub const GECKO_ADDED: Budget = budget("added at start", 95, 250_000, 20);
pub const CHECK_MEDIAN: Budget = budget("one request check", 50, 50, 1000);
pub const CHECK_SLOW: Budget = budget("one request check", 99, 300, 1000);
pub const HOLD: Budget = budget("holding a document", 95, 5_000, 20);
pub const SETTINGS: Budget = budget("settings change to an open tab", 95, 150_000, 20);
pub const LADYBIRD_ADDED: Budget = budget("added at start", 95, 1_200_000, 20);

/// Extra private memory of a helper with the default lists, in KiB.
pub const MEMORY_KIB: u64 = 6 * 1024;
pub const MEMORY_GECKO_KIB: u64 = 25 * 1024;

impl Budget {
    /// Print the result, and fail if it is over or rests on too few samples.
    pub fn check(&self, samples: &Samples) -> Result<()> {
        let got = samples.percentile(self.percent);
        println!(
            "Budget {}: p{} {got:?} of {:?}, {} samples",
            self.name,
            self.percent,
            self.limit,
            samples.len()
        );
        ensure!(
            samples.len() >= self.least,
            "{}: {} samples, {} needed",
            self.name,
            samples.len(),
            self.least
        );
        ensure!(
            got <= self.limit,
            "{} is over its budget: {got:?}",
            self.name
        );
        Ok(())
    }
}

/// A process and everything it started, from `/proc`. Linux only.
#[derive(Clone, Debug)]
pub struct Tree(Vec<u32>);

/// The fields of `/proc/<pid>/stat` after the name, which can hold spaces.
fn stat(pid: u32) -> Option<Vec<String>> {
    let text = fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let (_, rest) = text.rsplit_once(')')?;
    Some(rest.split_whitespace().map(str::to_owned).collect())
}

impl Tree {
    pub fn of(root: u32) -> Result<Self> {
        let mut parents = Vec::new();
        for entry in fs::read_dir("/proc")? {
            let name = entry?.file_name();
            let Some(pid) = name.to_str().and_then(|n| n.parse::<u32>().ok()) else {
                continue;
            };
            // A process can end while this reads the list.
            if let Some(parent) = stat(pid).and_then(|s| s.get(1)?.parse::<u32>().ok()) {
                parents.push((pid, parent));
            }
        }
        let mut tree = vec![root];
        let mut next = 0;
        while let Some(&pid) = tree.get(next) {
            tree.extend(parents.iter().filter(|(_, p)| *p == pid).map(|(p, _)| *p));
            next += 1;
        }
        Ok(Self(tree))
    }

    /// The processes this test has started, without the test itself.
    pub fn helpers() -> Result<Self> {
        let mut tree = Self::of(std::process::id())?;
        tree.0.remove(0);
        ensure!(!tree.0.is_empty(), "no helper is running");
        Ok(tree)
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Memory that only these processes use. A rules file that helpers map
    /// together doesn't count, as in the budget.
    pub fn private_kib(&self) -> Result<u64> {
        let mut total = 0;
        for pid in &self.0 {
            // Gone, or a zombie without memory.
            let Ok(text) = fs::read_to_string(format!("/proc/{pid}/smaps_rollup")) else {
                continue;
            };
            total += private(&text);
        }
        ensure!(total > 0, "no memory could be read");
        Ok(total)
    }

    /// How long ago the oldest process started, in steps of 10 ms.
    pub fn age(&self) -> Result<Duration> {
        let uptime = fs::read_to_string("/proc/uptime")?;
        let uptime: f64 = uptime
            .split_whitespace()
            .next()
            .context("uptime")?
            .parse()?;
        // Linux has reported these in units of 1/100 s for decades.
        let started = |pid: &u32| stat(*pid)?.get(19)?.parse::<f64>().ok();
        let first = self.0.iter().filter_map(started).reduce(f64::min);
        let first = first.context("no process is left")? / 100.;
        Ok(Duration::from_secs_f64((uptime - first).max(0.)))
    }
}

fn private(rollup: &str) -> u64 {
    rollup
        .lines()
        .filter(|l| l.starts_with("Private_Clean:") || l.starts_with("Private_Dirty:"))
        .filter_map(|l| l.split_whitespace().nth(1)?.parse::<u64>().ok())
        .sum()
}

/// Extra memory with the default lists, compared with a run that has nearly
/// none.
pub struct Memory {
    pub without: u64,
    pub with: u64,
}

impl fmt::Display for Memory {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mib = |kib: u64| kib as f64 / 1024.;
        write!(
            f,
            "private memory {:.1} MiB, {:.1} MiB without the lists",
            mib(self.with),
            mib(self.without)
        )
    }
}

impl Memory {
    pub fn check(&self, limit_kib: u64) -> Result<()> {
        println!(
            "Budget memory: {self}, {} MiB more allowed",
            limit_kib / 1024
        );
        let extra = self.with.saturating_sub(self.without);
        ensure!(
            extra <= limit_kib,
            "{extra} KiB more than without the lists"
        );
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn samples(millis: impl IntoIterator<Item = u64>) -> Samples {
        Samples(millis.into_iter().map(Duration::from_millis).collect())
    }

    #[test]
    fn a_percentile_is_one_of_the_samples() {
        let twenty = samples((1..=20).rev());
        assert_eq!(twenty.percentile(50), Duration::from_millis(10));
        assert_eq!(twenty.percentile(95), Duration::from_millis(19));
        assert_eq!(twenty.percentile(100), Duration::from_millis(20));
        assert_eq!(samples([7]).percentile(95), Duration::from_millis(7));
        assert_eq!(samples([]).percentile(95), Duration::ZERO);
    }

    #[test]
    fn too_slow_or_too_few_samples_fail_a_budget() {
        assert!(RULES_READY.check(&samples([30; 20])).is_ok());
        assert!(RULES_READY.check(&samples([31; 20])).is_err());
        assert!(RULES_READY.check(&samples([1; 19])).is_err());
        // One slow start in twenty is within p95, two are not.
        let slow = |n| samples((0..20).map(|i| if i < n { 900 } else { 10 }));
        assert!(RULES_READY.check(&slow(1)).is_ok());
        assert!(RULES_READY.check(&slow(2)).is_err());
    }

    #[test]
    fn private_memory_leaves_out_shared_pages() {
        let text =
            "Rss: 900 kB\nShared_Clean: 700 kB\nPrivate_Clean: 20 kB\nPrivate_Dirty: 80 kB\n";
        assert_eq!(private(text), 100);
        assert!(
            Memory {
                without: 1000,
                with: 1100
            }
            .check(100)
            .is_ok()
        );
        assert!(
            Memory {
                without: 1000,
                with: 1101
            }
            .check(100)
            .is_err()
        );
        // Less memory than before is fine.
        assert!(
            Memory {
                without: 1000,
                with: 900
            }
            .check(0)
            .is_ok()
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn the_tree_finds_a_child_its_memory_and_its_age() {
        let mut child = std::process::Command::new("sleep")
            .arg("5")
            .spawn()
            .unwrap();
        std::thread::sleep(Duration::from_millis(60));
        let tree = Tree::of(child.id()).unwrap();
        assert_eq!(tree.len(), 1);
        assert!(tree.private_kib().unwrap() > 0);
        let age = tree.age().unwrap();
        assert!(
            age >= Duration::from_millis(40) && age < Duration::from_secs(5),
            "{age:?}"
        );
        let helpers = Tree::helpers().unwrap();
        assert!(helpers.0.contains(&child.id()) && !helpers.0.contains(&std::process::id()));
        child.kill().unwrap();
        child.wait().unwrap();
    }
}
