//! Read only the helper tree in the single-test lab's private PID namespace.
//! A memory sample counts each shared page in proportion to this process's use.
use anyhow::{Context, Result, ensure};
use std::{collections::BTreeMap, fs, time::Instant};

pub struct Processes {
    at: Instant,
    ticks: BTreeMap<u32, u64>,
    pss_kib: u64,
}

impl Processes {
    pub fn snapshot() -> Result<Self> {
        ensure!(std::process::id() == 2 && fs::read_to_string("/proc/1/comm")?.trim() == "bwrap");
        let mut ticks = BTreeMap::new();
        let mut pss_kib = 0;
        for entry in fs::read_dir("/proc")? {
            let entry = entry?;
            let Ok(pid) = entry.file_name().to_string_lossy().parse::<u32>() else {
                continue;
            };
            if pid <= 2 {
                continue;
            }
            // Fields 14 and 15 are CPU ticks for the process. The preceding
            // command name in parentheses can include spaces and parentheses.
            let stat = fs::read_to_string(entry.path().join("stat"))?;
            let mut fields = stat
                .rsplit_once(')')
                .context("Could not parse /proc/pid/stat")?
                .1
                .split_whitespace();
            let user: u64 = fields.nth(11).context("No user CPU time")?.parse()?;
            let kernel: u64 = fields.next().context("No kernel CPU time")?.parse()?;
            ticks.insert(pid, user + kernel);
            let memory = fs::read_to_string(entry.path().join("smaps_rollup"))?;
            pss_kib += memory
                .lines()
                .find_map(|s| s.strip_prefix("Pss:"))
                .and_then(|s| s.split_whitespace().next())
                .context("No PSS sample")?
                .parse::<u64>()?;
        }
        ensure!(!ticks.is_empty());
        Ok(Self {
            at: Instant::now(),
            ticks,
            pss_kib,
        })
    }

    pub fn report(&self, frames: usize) -> Result<()> {
        let end = Self::snapshot()?;
        ensure!(
            self.ticks.keys().eq(end.ticks.keys()),
            "Helper process set changed during measurement"
        );
        let ticks = end.ticks.values().sum::<u64>() - self.ticks.values().sum::<u64>();
        let cpu = ticks as f64 / rustix::param::clock_ticks_per_second() as f64;
        let elapsed = (end.at - self.at).as_secs_f64();
        eprintln!(
            "{} processes | {:.1}% of one CPU | {:.2} CPU ms/frame | {:.1} MiB PSS",
            self.ticks.len(),
            100. * cpu / elapsed,
            1000. * cpu / frames as f64,
            end.pss_kib as f64 / 1024.
        );
        Ok(())
    }
}
