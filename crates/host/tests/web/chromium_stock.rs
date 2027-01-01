use super::installed as launch;
use super::*;
fn tab(owner: &mut SiteData, url: &str, size: Size) -> Result<Tab> {
    Ok(Tab {
        host: launch(owner, url.into(), size)?,
        seen: vec![],
    })
}

#[test]
#[ignore = "requires the stock Chromium helper"]
fn a_stock_profile_keeps_its_sign_ins_beside_a_former_profile() -> Result<()> {
    const WRITE: &str = "Ready cookie local page index cache worker";
    const SIGNED_IN: &str = "Ready cookie local - index cache worker";
    let dir = tempfile::tempdir()?;
    let store = mellow_sites::Store::reserve(dir.path(), mellow_model::Id::new_v4())?;
    let site = Site::new(String::new())?;
    let size = Size::new(720, 460);
    let url = |route: &str| format!("{}/{route}", site.origin);
    let mut profile = SiteData::saved(store.clone());
    let binary = env::var("MELLOW_CEF_OSR")?;
    let host = profile.chromium(binary.into(), url("write-saved"), size, true)?;
    Tab { host, seen: vec![] }.title(WRITE)?;
    drop(profile.retire());
    let root = store
        .claim(mellow_sites::Engine::Chromium)?
        .path()
        .to_owned();
    assert!(root.ends_with("chromium"));
    // The other engine's folder, last used long before this one.
    let former = root.with_file_name("chromium-ubo");
    std::fs::create_dir(&former)?;
    let record = former.join("Local State");
    std::fs::write(&record, "unused")?;
    let long_ago = std::time::SystemTime::now() - Duration::from_secs(90_000);
    let times = std::fs::FileTimes::new().set_modified(long_ago);
    std::fs::File::options()
        .write(true)
        .open(&record)?
        .set_times(times)?;
    let mut folder = std::fs::File::options();
    #[cfg(unix)]
    folder.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        const FILE_WRITE_ATTRIBUTES: u32 = 0x100;
        const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x200_0000;
        folder
            .access_mode(FILE_WRITE_ATTRIBUTES)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS);
    }
    folder.open(&former)?.set_times(times)?;
    for _ in 0..2 {
        profile = SiteData::saved(store.clone());
        let mut page = tab(&mut profile, &url("read-state"), size)?;
        page.title(SIGNED_IN)?;
        let origin = site.origin.replace("127.0.0.1", "rules.localhost");
        tab(&mut profile, &format!("{origin}/protection"), size)?.title("blocked hidden")?;
        drop(page);
        drop(profile.retire());
        assert_eq!(std::fs::read_dir(&former)?.count(), 1);
        assert_eq!(std::fs::read_to_string(&record)?, "unused");
    }
    store.erase()?;
    assert!(!root.exists() && !former.exists());
    Ok(())
}

#[test]
#[ignore = "requires the stock Chromium helper"]
fn a_protected_space_with_a_stuck_profile_falls_back_to_memory() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let store = mellow_sites::Store::reserve(dir.path(), mellow_model::Id::new_v4())?;
    let site = Site::new(String::new())?;
    let size = Size::new(720, 460);
    let url = format!("{}/read-state", site.origin);
    let lease = store.claim(mellow_sites::Engine::Chromium)?;
    let mut space = SiteData::restricted(Some(store.clone()));
    let stuck = launch(&mut space, url.clone(), size)?;
    let sibling = launch(&mut space, url.clone(), size)?;
    assert!(stuck.restart_stalled());
    stuck.stop();
    let mut retry = tab(&mut space, &url, size)?;
    assert!(!retry.host.uses_saved_site_data());
    retry.title("Ready guest - - - - -")?;
    sibling.stop();
    drop(lease);
    // The next tab finds the saved profile again.
    let mut next = tab(&mut space, &url, size)?;
    assert!(next.host.uses_saved_site_data());
    next.title("Ready guest - - - - -")
}
#[test]
#[ignore = "requires the stock Chromium helper"]
fn only_a_page_that_opened_settles_the_profile_of_a_space() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let store = mellow_sites::Store::reserve(dir.path(), mellow_model::Id::new_v4())?;
    let site = Site::new(String::new())?;
    let size = Size::new(720, 460);
    let claim = || store.claim(mellow_sites::Engine::Chromium);
    let folder = claim()?.path().to_owned();
    let record = folder.with_file_name("chromium.choice");

    let mut space = SiteData::saved(store.clone());
    let mut page = tab(&mut space, &format!("{}/write-saved", site.origin), size)?;
    page.title("Ready cookie local page index cache worker")?;
    drop((page, space));
    assert_eq!(std::fs::read_to_string(&record)?, "chromium\n");

    // The same Space before that record existed, next to a second engine
    // that started once but never got an answer from its first site.
    let used = folder.with_file_name("used");
    std::fs::rename(&folder, &used)?;
    std::fs::remove_file(&record)?;
    let silent = TcpListener::bind("127.0.0.1:0")?;
    let mut space = SiteData::saved(store.clone());
    let host = launch(
        &mut space,
        format!("http://{}/", silent.local_addr()?),
        size,
    )?;
    let start = Instant::now();
    while host.opening_status() != Some(mellow_host::OpeningStatus::Dispatched) {
        ensure!(host.error().is_none() && start.elapsed() < Duration::from_secs(12));
        thread::sleep(Duration::from_millis(10));
    }
    thread::sleep(Duration::from_millis(500));
    drop((host, space));
    assert!(!record.exists());
    let cookies = ["Default/Cookies", "Default/Network/Cookies"];
    assert!(cookies.iter().any(|file| folder.join(file).is_file()));
    std::fs::rename(&folder, folder.with_file_name("chromium-ubo"))?;
    std::fs::rename(&used, &folder)?;
    assert_eq!(claim()?.path(), folder);
    Ok(())
}

/// The questions travel inside the process. Chromium can also serve the same
/// protocol on a port, where any program could use it.
#[cfg(target_os = "linux")]
#[test]
#[ignore = "requires the stock Chromium helper"]
fn no_page_opens_a_debugging_port() -> Result<()> {
    use std::{collections::BTreeSet, fs, process};
    /// The processes below this one.
    fn family() -> BTreeSet<u32> {
        let parents: Vec<(u32, u32)> = fs::read_dir("/proc")
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|entry| {
                let pid = entry.file_name().to_str()?.parse().ok()?;
                let stat = fs::read_to_string(entry.path().join("stat")).ok()?;
                let parent = stat.rsplit_once(") ")?.1.split(' ').nth(1)?.parse().ok()?;
                Some((pid, parent))
            })
            .collect();
        let mut found = BTreeSet::from([process::id()]);
        while parents
            .iter()
            .any(|(pid, parent)| found.contains(parent) && found.insert(*pid))
        {}
        found.remove(&process::id());
        found
    }
    let site = Site::new(String::new())?;
    let url = format!("{}/long-reader", site.origin);
    let size = Size::new(720, 460);
    let (mut ordinary, mut protected) = (SiteData::default(), SiteData::restricted(None));
    let binary = std::path::PathBuf::from(env::var("MELLOW_CEF_OSR")?);
    let hosts = [
        launch(&mut ordinary, url.clone(), size)?,
        ordinary.compare("Chromium", url.clone(), size)?,
        launch(&mut protected, url.clone(), size)?,
        mellow_host::compare_chromium(url.clone(), size, true)?,
        browse(binary, url, size, true)?,
    ];
    let mut pages = hosts.map(|host| Tab { host, seen: vec![] });
    for page in &mut pages {
        page.title("Gazetteer")?;
    }
    let mut listening = BTreeSet::new();
    for table in ["/proc/net/tcp", "/proc/net/tcp6"] {
        for row in fs::read_to_string(table)?.lines().skip(1) {
            let row: Vec<_> = row.split_whitespace().collect();
            if row[3] == "0A" {
                listening.insert(format!("socket:[{}]", row[9]));
            }
        }
    }
    // The port of the test page is one of them, and it is ours.
    ensure!(!listening.is_empty());
    let helpers = family();
    ensure!(helpers.len() >= 8, "{helpers:?}");
    for pid in helpers {
        let Ok(files) = fs::read_dir(format!("/proc/{pid}/fd")) else {
            continue;
        };
        for file in files.flatten() {
            if let Ok(target) = fs::read_link(file.path()) {
                let target = target.to_string_lossy();
                ensure!(!listening.contains(&*target), "{pid} listens");
            }
        }
    }
    Ok(())
}

#[test]
#[ignore = "requires the stock Chromium helper"]
fn protected_downloads_stay_blocked() -> Result<()> {
    downloads::restricted(launch)
}

#[test]
#[ignore = "requires the stock Chromium helper"]
fn protected_file_choices_stay_blocked() -> Result<()> {
    uploads::restricted(launch)
}

#[test]
#[ignore = "requires the stock Chromium helper"]
fn a_linked_pane_shares_the_profile_of_its_space() -> Result<()> {
    let source = Site::new(String::new())?;
    let size = Size::new(720, 460);
    let load = |route: &str| format!("{}/{route}", source.origin);
    let mut profile = SiteData::default();
    let mut ordinary = tab(&mut profile, &load("write-state"), size)?;
    ordinary.title("Ready cookie local page index cache worker")?;
    let host = profile.compare("Chromium", load("read-state"), size)?;
    let mut pane = Tab { host, seen: vec![] };
    pane.title("Ready cookie local - index cache worker")?;
    // A protected Space still compares in a profile that disappears.
    let host = mellow_host::compare_chromium(load("read-state"), size, true)?;
    let mut apart = Tab { host, seen: vec![] };
    apart.title("Ready guest - - - - -")?;
    drop((pane, apart));
    tab(&mut profile, &load("read-state"), size)?
        .title("Ready cookie local - index cache worker")?;
    Ok(())
}

#[test]
#[ignore = "Requires stock Chromium"]
fn confirmed_escape_is_disposable_and_refuses_navigation() -> Result<()> {
    let site = Site::new(String::new())?;
    let size = Size::new(720, 460);
    let load =
        |path: &str| mellow_host::browse_unfiltered_once(format!("{}/{path}", site.origin), size);
    let mut tab = Tab {
        host: load("write-state")?,
        seen: vec![],
    };
    assert_eq!(tab.host.engine(), Some(mellow_host::Engine::Chromium));
    assert!(tab.host.unfiltered_once());
    assert!(
        !tab.host.can_inspect()
            && !tab.host.can_request_capture()
            && !tab.host.uses_saved_site_data()
    );
    tab.title("Ready cookie local page index cache worker")?;
    assert!(!tab.seen.iter().any(|e| matches!(e, E::RulesApplied(_))));
    drop(tab);
    let mut next = Tab {
        host: load("read-state")?,
        seen: vec![],
    };
    next.title("Ready guest - - - - -")?;
    drop(next);
    let mut one = Tab {
        host: load("once")?,
        seen: vec![],
    };
    one.title("One page")?;
    one.seen.clear();
    for y in [20., 60., 100., 140., 180., 220.] {
        one.click(y);
        thread::sleep(Duration::from_millis(100));
    }
    for action in [
        A::Load(format!("{}/across", site.origin)),
        A::Reload { fresh: true },
        A::Back,
        A::Forward,
    ] {
        one.host.web(action);
    }
    thread::sleep(Duration::from_millis(400));
    one.seen.extend(one.host.events());
    assert!(one.host.error().is_none());
    assert!(
        !one.seen.iter().any(|e| matches!(
            e,
            E::RulesApplied(_)
                | E::Address { .. }
                | E::Open { .. }
                | E::Upload(_)
                | E::Download(_)
                | E::Capture(_)
        )),
        "{:?}",
        one.seen
    );
    Ok(())
}
