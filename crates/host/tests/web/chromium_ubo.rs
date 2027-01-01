//! Same checks as Gecko. The ordinary CEF build must never claim success
//! just because its built-in block lists recognized the fixture.
use super::*;
use std::path::Path;

fn launch(owner: &mut SiteData, url: String, size: Size) -> Result<Box<dyn Host>> {
    owner.chromium_ubo(env::var("MELLOW_CEF_UBO")?.into(), url, size)
}

fn tab(owner: &mut SiteData, url: &str, size: Size) -> Result<Tab> {
    Ok(Tab {
        host: launch(owner, url.into(), size)?,
        seen: vec![],
    })
}

#[test]
#[ignore = "requires a separate CEF build with uBlock Origin"]
fn cold_start() -> Result<()> {
    let mut profile = SiteData::default();
    check_ubo_blocking(|url, size| tab(&mut profile, url, size))
}

#[test]
#[ignore = "requires a separate CEF build with uBlock Origin"]
fn navigation_under_the_dashboard() -> Result<()> {
    let mut profile = SiteData::default();
    check_ubo_behind_controls(|url, size| tab(&mut profile, url, size))
}

#[test]
#[ignore = "requires a separate CEF build with uBlock Origin"]
fn logger() -> Result<()> {
    let mut profile = SiteData::default();
    check_ubo_logger(|url, size| tab(&mut profile, url, size))
}

#[test]
#[ignore = "requires a separate CEF build with uBlock Origin"]
fn picker() -> Result<()> {
    let mut profile = SiteData::default();
    check_ubo_picker(|url, size| tab(&mut profile, url, size))
}

#[test]
#[ignore = "requires a separate CEF build with uBlock Origin"]
fn partition() -> Result<()> {
    partitions::exercise(launch)
}

#[test]
#[ignore = "requires a separate CEF build with uBlock Origin"]
fn picker_rules_stay_in_one_partition() -> Result<()> {
    partitions::partition_picker(launch)
}

#[test]
#[ignore = "requires a separate CEF build with uBlock Origin"]
fn stalled_restart_preserves_saved_data() -> Result<()> {
    partitions::stalled_restart(mellow_sites::Engine::Chromium, launch)
}

#[test]
#[ignore = "requires a separate CEF build with uBlock Origin"]
fn saved_profile() -> Result<()> {
    partitions::saved_profile(launch)
}

#[test]
#[ignore = "requires a separate CEF build with uBlock Origin"]
fn typed_rule() -> Result<()> {
    partitions::typed_rule(launch)
}

#[test]
#[ignore = "requires a separate CEF build with uBlock Origin"]
fn saved_filter() -> Result<()> {
    partitions::saved_filter(launch)
}
#[test]
#[ignore = "requires two staged locations for the verified Chromium helper"]
fn saved_filter_after_update() -> Result<()> {
    let old = env::var("MELLOW_CEF_UBO")?;
    let new = env::var("MELLOW_CEF_REPLACEMENT")?;
    ensure!(old != new);
    let initial = std::cell::Cell::new(true);
    partitions::saved_filter(|owner, url, size| {
        let path = if initial.replace(false) { &old } else { &new };
        owner.chromium_ubo(path.into(), url, size)
    })
}

#[test]
#[ignore = "requires a separate CEF build with uBlock Origin"]
fn modified_extension_cannot_load_a_tab() -> Result<()> {
    use std::fs;
    #[cfg(target_os = "macos")]
    use std::process::Command;

    #[cfg(not(target_os = "macos"))]
    fn copy_tree(from: &Path, to: &Path) -> Result<()> {
        fs::create_dir(to)?;
        for entry in fs::read_dir(from)? {
            let entry = entry?;
            let dest = to.join(entry.file_name());
            if entry.file_type()?.is_dir() {
                copy_tree(&entry.path(), &dest)?;
            } else {
                fs::copy(entry.path(), dest)?;
            }
        }
        Ok(())
    }

    let binary = fs::canonicalize(env::var("MELLOW_CEF_UBO")?)?;
    #[cfg(not(target_os = "macos"))]
    let runtime = binary.parent().unwrap();
    let scratch = tempfile::tempdir()?;
    // The helper finds its files through this path, so it has no links.
    let root = scratch.path().canonicalize()?;
    #[cfg(target_os = "macos")]
    let (helper, package) = {
        let app = binary.ancestors().nth(3).unwrap();
        let copied = Command::new("/usr/bin/ditto")
            .arg(app)
            .arg(root.join("mellowcef.app"))
            .status()?;
        ensure!(copied.success());
        let contents = root.join("mellowcef.app/Contents");
        (
            contents.join("MacOS/mellowcef"),
            contents.join("Resources/mellow-ublock"),
        )
    };
    #[cfg(not(target_os = "macos"))]
    let helper = root.join(binary.file_name().unwrap());
    #[cfg(not(target_os = "macos"))]
    fs::copy(&binary, &helper)?;
    #[cfg(windows)]
    for name in [
        "mellowcef.exe.manifest",
        "mellowcef.dll",
        "libcef.dll",
        "chrome_elf.dll",
        "icudtl.dat",
    ] {
        fs::copy(runtime.join(name), scratch.path().join(name))?;
    }
    #[cfg(not(target_os = "macos"))]
    let package = root.join("mellow-ublock");
    #[cfg(not(target_os = "macos"))]
    copy_tree(&runtime.join("mellow-ublock"), &package)?;
    // A one-byte change preserves the expected file lengths and inventory.
    let script = package.join("js/start.js");
    let mut bytes = fs::read(&script)?;
    bytes[0] ^= 1;
    fs::write(script, bytes)?;

    // Every refusal names uBlock Origin. Only this one is about its files.
    let reason = refusal(helper.to_str().unwrap(), "-ubo", &[("MELLOW_PROFILE", "1")])?;
    ensure!(
        reason.contains("Expected the official uBlock Origin"),
        "{reason}"
    );
    Ok(())
}

#[test]
#[ignore = "requires a separate CEF build with uBlock Origin"]
fn chromium_filter_list() -> Result<()> {
    filter_list::check(launch)
}
#[test]
#[ignore = "requires a separate CEF build with uBlock Origin"]
fn chromium_dynamic_rule() -> Result<()> {
    dynamic::check(launch)
}
#[test]
#[ignore = "requires a separate CEF build with uBlock Origin"]
fn comparison_blocks_on_first_load() -> Result<()> {
    check_ubo_blocking(|url, size| {
        let host = mellow_host::compare_chromium(url.into(), size, false)?;
        assert!(!host.can_request_capture());
        assert!(!host.can_inspect());
        Ok(Tab { host, seen: vec![] })
    })?;
    let mut space = SiteData::default();
    check_ubo_blocking(|url, size| {
        let host = space.compare("Chromium", url.into(), size)?;
        assert!(!host.can_request_capture());
        assert!(!host.can_inspect());
        Ok(Tab { host, seen: vec![] })
    })
}

/// Before the two Chromium engines became one, a Space could keep its site
/// data in a stock profile. The patched runtime opens the same folder and
/// installs the extension there. The unused profile never changes.
#[test]
#[ignore = "requires a separate CEF build with uBlock Origin"]
fn a_stock_profile_keeps_its_sign_ins_and_gains_ublock() -> Result<()> {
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
    assert!(!host.has_ublock());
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
        assert!(page.host.has_ublock());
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

fn on_disk(root: &std::path::Path, text: &[u8]) -> Result<bool> {
    for entry in std::fs::read_dir(root)?.flatten() {
        // Chromium replaces and removes its own files while this runs.
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        if kind.is_dir() {
            if on_disk(&entry.path(), text).unwrap_or(false) {
                return Ok(true);
            }
        } else if kind.is_file()
            && let Ok(bytes) = std::fs::read(entry.path())
            && bytes.windows(text.len()).any(|part| part == text)
        {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Chromium loads an unpacked extension only into a profile with a folder.
/// Preview and a protected Space that keeps no site data stay in memory
/// instead, in the same runtime with Mellow's own blocker.
#[test]
#[ignore = "requires a separate CEF build with uBlock Origin"]
fn pages_that_must_stay_in_memory_leave_no_site_data_on_disk() -> Result<()> {
    const WRITE: &str = "Ready cookie local page index cache worker";
    let size = Size::new(720, 460);
    let binary = || env::var("MELLOW_CEF_UBO").map(std::path::PathBuf::from);
    #[cfg(unix)]
    let folders = {
        // Long temporary paths, as on a Mac, don't fit Chromium's socket.
        let name = format!("mellow-next-{}", rustix::process::geteuid().as_raw());
        [env::temp_dir().join(&name), Path::new("/tmp").join(name)]
    };
    // A helper that ignored its own folders would use one of these.
    #[cfg(windows)]
    let folders = [
        env::temp_dir(),
        env::var_os("LOCALAPPDATA").unwrap_or_default().into(),
    ];
    let on_disk = |text: &[u8]| -> Result<bool> {
        for folder in &folders {
            if folder.is_dir() && on_disk(folder, text)? {
                return Ok(true);
            }
        }
        Ok(false)
    };
    let mut ordinary = SiteData::default();
    let mut protected = SiteData::restricted(None);
    // Each site has its own port, so a file names exactly one of them.
    let mut pages = Vec::new();
    for (name, ublock) in [("ordinary", true), ("protected", false), ("preview", false)] {
        let site = Site::new(String::new())?;
        let url = format!("{}/write-state", site.origin);
        let host = match name {
            "ordinary" => launch(&mut ordinary, url, size)?,
            "protected" => launch(&mut protected, url, size)?,
            _ => mellow_host::browse(binary()?, url, size, true)?,
        };
        assert_eq!(host.has_ublock(), ublock, "{name}");
        assert!(ublock || !host.can_inspect() && !host.can_request_capture());
        let mut page = Tab { host, seen: vec![] };
        page.title(WRITE)?;
        pages.push((name, ublock, site, page));
    }
    let start = Instant::now();
    let origin = pages[0].2.origin.clone();
    // The ordinary page proves that this search can find site data.
    while !on_disk(origin.as_bytes())? {
        ensure!(start.elapsed() < Duration::from_secs(45), "Nothing saved.");
        thread::sleep(Duration::from_millis(250));
    }
    thread::sleep(Duration::from_secs(3));
    for (name, ublock, site, page) in &pages {
        ensure!(page.host.error().is_none(), "{name}");
        let found = on_disk(site.origin.as_bytes())?;
        println!("{name}: uBlock Origin {ublock}, site data on disk {found}");
        ensure!(found == *ublock, "{name}");
    }
    let origins: Vec<_> = pages.iter().map(|page| page.2.origin.clone()).collect();
    drop((pages, ordinary, protected));
    for origin in origins {
        ensure!(!on_disk(origin.as_bytes())?, "Left after closing.");
    }
    Ok(())
}

/// A Space that keeps no site data still has it on disk while it is open.
/// The browser puts it in its own data folder, and a browser that crashed
/// leaves it there. The next launch has to delete it before its first page.
#[test]
#[ignore = "requires a separate CEF build with uBlock Origin"]
fn a_crash_leaves_temporary_site_data_only_until_the_next_launch() -> Result<()> {
    const DATA: &str = "MELLOW_TEST_DATA";
    const SITE: &str = "MELLOW_TEST_SITE";
    let size = Size::new(720, 460);
    if let (Some(data), Ok(origin)) = (env::var_os(DATA), env::var(SITE)) {
        let root = Path::new(&data).join("temporary-sites");
        let found = mellow_host::keep_temporary_sites_in(data.as_ref())?;
        assert_eq!(std::fs::read_dir(&root)?.count(), 0);
        let mut space = SiteData::default();
        let mut page = tab(&mut space, &format!("{origin}/write-state"), size)?;
        page.title("Ready cookie local page index cache worker")?;
        let start = Instant::now();
        while !on_disk(&root, origin.as_bytes())? {
            ensure!(start.elapsed() < Duration::from_secs(45), "Nothing saved.");
            thread::sleep(Duration::from_millis(100));
        }
        if found == 0 {
            std::process::abort();
        }
        return Ok(());
    }
    let data = tempfile::tempdir()?;
    let site = Site::new(String::new())?;
    let root = data.path().join("temporary-sites");
    let launch = || {
        std::process::Command::new(env::current_exe()?)
            .args(["--ignored", "--exact", "--test-threads", "1"])
            .arg("chromium_ubo::a_crash_leaves_temporary_site_data_only_until_the_next_launch")
            .env(DATA, data.path())
            .env(SITE, &site.origin)
            .output()
    };
    let crashed = launch()?;
    ensure!(!crashed.status.success());
    ensure!(on_disk(&root, site.origin.as_bytes())?, "{crashed:?}");
    // Its helper notices that the browser is gone and lets go of the files.
    thread::sleep(Duration::from_secs(1));
    let next = launch()?;
    ensure!(next.status.success(), "{next:?}");
    assert_eq!(std::fs::read_dir(&root)?.count(), 0);
    Ok(())
}

/// Chromium makes a whole profile before the first page. Only a page that
/// opens may settle which profile a Space keeps, and a folder in which none
/// ever did must lose to the one with the sign-ins, however new it is.
#[test]
#[ignore = "requires a separate CEF build with uBlock Origin"]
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
        ensure!(host.error().is_none() && start.elapsed() < Duration::from_secs(20));
        thread::sleep(Duration::from_millis(10));
    }
    thread::sleep(Duration::from_millis(500));
    drop((host, space));
    assert!(!record.exists());
    assert!(folder.join("Default/Cookies").is_file());
    std::fs::rename(&folder, folder.with_file_name("chromium-ubo"))?;
    std::fs::rename(&used, &folder)?;
    assert_eq!(claim()?.path(), folder);
    Ok(())
}

/// The mode without the extension exists only for pages in memory. It must
/// never open a Space's saved sign-ins without uBlock Origin.
#[test]
#[ignore = "requires a separate CEF build with uBlock Origin"]
fn a_saved_profile_never_opens_without_the_extension() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let store = mellow_sites::Store::reserve(dir.path(), mellow_model::Id::new_v4())?;
    partitions::rejected_store(store.clone(), |profile, url, size| {
        profile.chromium(env::var("MELLOW_CEF_UBO")?.into(), url, size, true)
    })?;
    let lease = store.claim(mellow_sites::Engine::Chromium)?;
    assert!(lease.path().read_dir()?.next().is_none());
    assert!(!lease.path().with_file_name("chromium.choice").exists());
    let vars = [
        ("MELLOW_PROFILE", "1"),
        ("MELLOW_SITES", lease.path().to_str().unwrap()),
    ];
    let reason = refusal(&env::var("MELLOW_CEF_UBO")?, "", &vars)?;
    ensure!(reason.contains("Start the Chromium helper"), "{reason}");
    Ok(())
}

#[test]
#[ignore = "requires a separate CEF build with uBlock Origin"]
fn a_private_comparison_runs_without_the_extension() -> Result<()> {
    let site = Site::new(String::new())?;
    let url = format!("{}/long-reader", site.origin);
    let host = mellow_host::compare_chromium(url, Size::new(720, 460), true)?;
    assert!(!host.has_ublock());
    Tab { host, seen: vec![] }.title("Gazetteer")
}

/// Same runtime, other blocker. An ad request still never leaves.
#[test]
#[ignore = "requires a separate CEF build with uBlock Origin"]
fn preview_uses_the_built_in_blocker() -> Result<()> {
    check_built_in_blocking(|url, size| {
        let host = browse(env::var("MELLOW_CEF_UBO")?.into(), url.into(), size, true)?;
        assert!(!host.has_ublock());
        Ok(Tab { host, seen: vec![] })
    })
}

#[test]
#[ignore = "requires a separate CEF build with uBlock Origin"]
fn ordinary_isolated_and_protected_profiles() -> Result<()> {
    partitions::ordinary_and_two_isolated_profiles(|profile, url, size| {
        let host = launch(profile, url, size)?;
        assert!(host.has_ublock());
        Ok(host)
    })
}

#[test]
#[ignore = "requires a separate CEF build with uBlock Origin"]
fn protected_downloads_stay_blocked() -> Result<()> {
    downloads::restricted(launch)
}

#[test]
#[ignore = "requires a separate CEF build with uBlock Origin"]
fn protected_file_choices_stay_blocked() -> Result<()> {
    uploads::restricted(launch)
}

#[test]
#[ignore = "requires a separate CEF build with uBlock Origin"]
fn a_linked_pane_shares_the_extension_profile_of_its_space() -> Result<()> {
    let source = Site::new(String::new())?;
    let size = Size::new(720, 460);
    let load = |route: &str| format!("{}/{route}", source.origin);
    let mut profile = SiteData::default();
    let mut ordinary = tab(&mut profile, &load("write-state"), size)?;
    ordinary.title("Ready cookie local page index cache worker")?;
    let host = profile.compare("Chromium", load("read-state"), size)?;
    assert!(host.has_ublock());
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
#[ignore = "requires a separate CEF build with uBlock Origin"]
fn a_helper_of_its_own_refuses_the_profile_that_tabs_use() -> Result<()> {
    // Linked panes join the process that already owns a profile. A second
    // writer would corrupt it, so the standalone mode still takes none.
    let saved = tempfile::tempdir()?;
    let path = saved.path().to_str().unwrap();
    for var in [
        ("MELLOW_SITES", path),
        ("MELLOW_PROFILE", "1"),
        ("MELLOW_INSPECTABLE", "1"),
        ("MELLOW_PROBE", "1"),
    ] {
        let reason = refusal(&env::var("MELLOW_CEF_UBO")?, "-ubo-compare", &[var])?;
        ensure!(reason.contains("Start the Chromium helper"), "{reason}");
        assert!(saved.path().read_dir()?.next().is_none());
    }
    Ok(())
}
