//! Use one long-lived Gecko parent. Restarting it between samples would
//! hide references to the browser windows that backed the closed tabs.
use super::*;
use anyhow::Context;
use std::{
    fs,
    path::{Path, PathBuf},
};

fn helper() -> Result<PathBuf> {
    let path = PathBuf::from(
        env::var_os("MELLOW_GECKO").context("Set MELLOW_GECKO to the packaged gecko/firefox.")?,
    );
    let launcher = path.canonicalize()?;
    let binary = path.with_file_name("firefox-bin").canonicalize().ok();
    // A worker thread launches the helper. Look only at this test's
    // immediate children and reject an ambiguous result.
    let mut found = Vec::new();
    for task in fs::read_dir("/proc/self/task")? {
        let Ok(children) = fs::read_to_string(task?.path().join("children")) else {
            continue;
        };
        for child in children.split_ascii_whitespace() {
            let dir = PathBuf::from("/proc").join(child);
            if let Ok(exe) = dir.join("exe").read_link()
                && (exe == launcher || Some(&exe) == binary.as_ref())
            {
                found.push(dir);
            }
        }
    }
    ensure!(
        found.len() == 1,
        "Expected one Gecko parent. Run this test on its own."
    );
    Ok(found.remove(0))
}

#[derive(Debug)]
struct Usage {
    resident_kib: u64,
    descriptors: usize,
}

impl Usage {
    fn sample(parent: &Path) -> Result<Self> {
        ensure!(helper()? == parent, "Gecko restarted during the test.");
        let status = fs::read_to_string(parent.join("status"))?;
        let resident_kib = status
            .lines()
            .find_map(|line| line.strip_prefix("VmRSS:"))
            .and_then(|line| line.split_ascii_whitespace().next())
            .context("Missing VmRSS")?
            .parse()?;
        let descriptors = fs::read_dir(parent.join("fd"))?.count();
        Ok(Self {
            resident_kib,
            descriptors,
        })
    }
}

#[tokio::test]
#[ignore = "requires Linux procfs and a packaged Gecko helper"]
async fn gecko_releases_closed_windows() -> Result<()> {
    let rounds: usize = env::var("MELLOW_TEST_BURSTS")
        .unwrap_or_else(|_| "1".into())
        .parse()?;
    ensure!((1..=20).contains(&rounds));
    let site = Probe::start().await?;
    let mut data = SiteData::default();
    let launch: Launch = |profile, url, size| {
        profile
            .unwrap()
            .gecko(env::var("MELLOW_GECKO")?.into(), url, size)
    };
    ensure!(attempt(&site, 0, Some(&mut data), launch).await?);
    let parent = helper()?;
    let initial = Usage::sample(&parent)?;
    println!("After warmup {initial:?}");
    for round in 0..rounds {
        for i in 1..=100 {
            ensure!(attempt(&site, round * 100 + i, Some(&mut data), launch).await?);
            site.clear();
        }
        // Normal cyclic collection takes more than one pass. Allow for
        // caches and allocator slack, but catch a whole window per close.
        let start = Instant::now();
        loop {
            let used = Usage::sample(&parent)?;
            println!(
                "Burst {} after {} s {used:?}",
                round + 1,
                start.elapsed().as_secs()
            );
            if used.resident_kib <= initial.resident_kib + 256 * 1024
                && used.descriptors <= initial.descriptors + 32
            {
                break;
            }
            ensure!(
                start.elapsed() < Duration::from_secs(60),
                "Gecko kept resources from closed tabs."
            );
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
    }
    // Prove the same parent can still load a fresh document.
    ensure!(attempt(&site, 100 * rounds + 1, Some(&mut data), launch).await?);
    Ok(())
}
