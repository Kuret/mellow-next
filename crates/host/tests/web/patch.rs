//! Open the synthetic site with a previous engine patch, then only with
//! the newer engine from the archive saved by the desktop update menu.
use super::*;
use mellow_host::SiteData;
use std::path::PathBuf;

#[test]
#[ignore = "run with scripts/test-browser-update.py --prior-cef"]
fn chromium_profile_patch() -> Result<()> {
    // Earlier packages used stock CEF for ordinary tabs. The update opens the
    // same profile in the patched runtime and adds uBlock Origin to it.
    let prior = PathBuf::from(env::var("MELLOW_CEF_PRIOR")?);
    profile_patch(
        "Chromium",
        ("MELLOW_CEF_PRIOR", "158.0.8127.89"),
        ("MELLOW_CEF_UBO", "158.0.8127.108"),
        |profile, binary, url, size| {
            if binary == prior {
                profile.chromium(binary, url, size, true)
            } else {
                profile.chromium_ubo(binary, url, size)
            }
        },
    )
}

#[test]
#[ignore = "run with scripts/test-browser-update.py --prior-gecko"]
fn gecko_profile_patch() -> Result<()> {
    let before = "MELLOW_GECKO_PRIOR";
    let after = "MELLOW_GECKO";
    profile_patch(
        "Gecko",
        (before, "162.0.1"),
        (after, "162.0.2"),
        SiteData::gecko,
    )?;
    // Save an element filter through the actual extension UI. The
    // post-upgrade profile should keep it while a different one has none.
    let first = std::cell::Cell::new(true);
    partitions::saved_filter(|owner, url, size| {
        let key = if first.replace(false) { before } else { after };
        owner.gecko(env::var(key)?.into(), url, size)
    })
}

#[cfg(feature = "extension-tests")]
#[test]
#[ignore = "run with scripts/test-browser-update.py --prior-ubo"]
fn ubo_profile_patch() -> Result<()> {
    let before = "MELLOW_CEF_PRIOR";
    let after = "MELLOW_CEF_UBO";
    let chromium = "158.0.8127.108";
    // Only the pinned extension changes in this pair. Both helpers check
    // the full package and require a working blocker on the first request.
    profile_patch(
        "Chromium with uBlock Origin",
        (before, chromium),
        (after, chromium),
        SiteData::chromium_ubo,
    )?;
    let first = std::cell::Cell::new(true);
    partitions::saved_filter(|owner, url, size| {
        let key = if first.replace(false) { before } else { after };
        owner.chromium_ubo(env::var(key)?.into(), url, size)
    })
}

fn profile_patch(
    engine: &str,
    before: (&str, &str),
    after: (&str, &str),
    launch: impl Fn(&mut SiteData, PathBuf, String, Size) -> Result<Box<dyn Host>>,
) -> Result<()> {
    // Serve only the fixture in our own network namespace. The driver
    // provides the two runtimes as read-only mounts in a disposable home.
    ensure!(env::var("HOME")? == "/tmp");
    let devices = std::fs::read_to_string("/proc/net/dev")?;
    let mut names = devices
        .lines()
        .filter_map(|line| line.split_once(':').map(|(name, _)| name.trim()));
    ensure!(names.next() == Some("lo") && names.next().is_none());
    let site = Site::new(String::new())?;
    let dir = tempfile::tempdir()?;
    let regular = mellow_sites::Store::reserve(dir.path(), mellow_model::Id::new_v4())?;
    let isolated = mellow_sites::Store::reserve(dir.path(), mellow_model::Id::new_v4())?;
    let run = |store: &mellow_sites::Store, prior: bool, path: &str, title: &str| -> Result<()> {
        let (key, version) = if prior { before } else { after };
        let mut profile = SiteData::saved(store.clone());
        let host = launch(
            &mut profile,
            env::var(key)?.into(),
            format!("{}/{path}", site.origin),
            Size::new(720, 460),
        )?;
        let mut tab = Tab { host, seen: vec![] };
        tab.wait(|e| matches!(e,E::Version(v) if v==version))?;
        tab.title(title)?;
        println!("{engine} {version} · {path} · {title}");
        Ok(())
    };
    run(
        &regular,
        true,
        "write-saved",
        "Ready cookie local page index cache worker",
    )?;
    run(
        &regular,
        false,
        "read-state",
        "Ready cookie local - index cache worker",
    )?;
    if before.1 != after.1 {
        let refusal = partitions::rejected_store(regular.clone(), |profile, url, size| {
            launch(profile, env::var(before.0)?.into(), url, size)
        })?;
        ensure!(refusal.contains(&format!("newer {engine}")), "{refusal}");
        println!("{engine} {} refused the profile from {}", before.1, after.1);
        run(
            &regular,
            false,
            "read-state",
            "Ready cookie local - index cache worker",
        )?;
    }
    run(&isolated, false, "read-state", "Ready guest - - - - -")?;
    run(
        &isolated,
        false,
        "write-saved",
        "Ready cookie local page index cache worker",
    )?;
    regular.erase()?;
    run(
        &isolated,
        false,
        "read-state",
        "Ready cookie local - index cache worker",
    )?;
    isolated.erase()?;
    Ok(())
}
