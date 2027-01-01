//! Same checks as Gecko. The ordinary CEF build must never claim success
//! just because its built-in block lists recognized the fixture.
use super::*;
use mellow_host::SiteData;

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
    #[cfg(not(target_os = "macos"))]
    use std::path::Path;
    use std::{
        fs,
        process::{Command, Stdio},
    };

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

    let listener = TcpListener::bind("127.0.0.1:0")?;
    listener.set_nonblocking(true)?;
    let mut child = Command::new(helper)
        .env_clear()
        .env("LD_LIBRARY_PATH", runtime)
        .env("MELLOW_HOST_HOME", scratch.path())
        .env(
            "MELLOW_MODE",
            format!("{}-ubo", mellow_surface::WEB_PROTOCOL),
        )
        .env("MELLOW_PROFILE", "1")
        .env("HOME", scratch.path())
        .args([
            "--ozone-platform=headless",
            "--disable-gpu",
            "--no-first-run",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let request = mellow_surface::ProfileCommand::Open {
        id: std::num::NonZeroU32::new(1).unwrap(),
        url: format!("http://{}/protection", listener.local_addr()?),
        size: Size::new(720, 460),
        shield: false,
        linked: false,
    };
    let _ = request.write(&mut child.stdin.take().unwrap());
    let result = child.wait_with_output()?;
    ensure!(!result.status.success());
    ensure!(String::from_utf8_lossy(&result.stderr).contains("uBlock Origin"));
    ensure!(result.stdout.is_empty());
    assert_eq!(
        listener.accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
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
#[cfg(unix)]
#[test]
#[ignore = "requires a separate CEF build with uBlock Origin"]
fn pages_that_must_stay_in_memory_leave_no_site_data_on_disk() -> Result<()> {
    const WRITE: &str = "Ready cookie local page index cache worker";
    let size = Size::new(720, 460);
    let binary = || env::var("MELLOW_CEF_UBO").map(std::path::PathBuf::from);
    // Long temporary paths, as on a Mac, don't fit Chromium's socket.
    let name = format!("mellow-next-{}", rustix::process::geteuid().as_raw());
    let on_disk = |text: &[u8]| -> Result<bool> {
        for folder in [env::temp_dir(), "/tmp".into()] {
            let folder = folder.join(&name);
            if folder.is_dir() && on_disk(&folder, text)? {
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
    drop((pages, ordinary, protected));
    ensure!(!on_disk(origin.as_bytes())?);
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
    use std::process::Command;
    let helper = std::fs::canonicalize(env::var("MELLOW_CEF_UBO")?)?;
    let home = tempfile::tempdir()?;
    let saved = tempfile::tempdir()?;
    let path = saved.path().to_str().unwrap();
    for (name, value) in [
        ("MELLOW_SITES", path),
        ("MELLOW_PROFILE", "1"),
        ("MELLOW_INSPECTABLE", "1"),
        ("MELLOW_PROBE", "1"),
    ] {
        let out = Command::new(&helper)
            .env_clear()
            .env("LD_LIBRARY_PATH", helper.parent().unwrap())
            .env("HOME", home.path())
            .env("MELLOW_HOST_HOME", home.path())
            .env(
                "MELLOW_MODE",
                format!("{}-ubo-compare", mellow_surface::WEB_PROTOCOL),
            )
            .env(name, value)
            .args([
                "--ozone-platform=headless",
                "--disable-gpu",
                "--no-first-run",
            ])
            .output()?;
        assert!(!out.status.success());
        assert!(out.stdout.is_empty());
        assert!(String::from_utf8_lossy(&out.stderr).contains("Start the Chromium helper"));
        assert!(saved.path().read_dir()?.next().is_none());
    }
    Ok(())
}
