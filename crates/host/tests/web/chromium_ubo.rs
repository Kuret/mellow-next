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
    partitions::stalled_restart(mellow_sites::Engine::ChromiumUblock, launch)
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
    use std::{
        fs,
        path::Path,
        process::{Command, Stdio},
    };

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
    let helper = scratch.path().join(binary.file_name().unwrap());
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
    let package = scratch.path().join("mellow-ublock");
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
        let host = mellow_host::compare_chromium_ubo(url.into(), size)?;
        assert!(!host.can_request_capture());
        assert!(!host.can_inspect());
        Ok(Tab { host, seen: vec![] })
    })?;
    let mut space = SiteData::default();
    check_ubo_blocking(|url, size| {
        let host = space.compare("Chromium + uBO", url.into(), size)?;
        assert!(!host.can_request_capture());
        assert!(!host.can_inspect());
        Ok(Tab { host, seen: vec![] })
    })
}

#[test]
#[ignore = "requires a separate CEF build with uBlock Origin"]
fn stock_and_extension_tabs_have_distinct_live_profiles() -> Result<()> {
    let site = Site::new(String::new())?;
    let size = Size::new(720, 460);
    let url = |route: &str| format!("{}/{route}", site.origin);
    let stock = |profile: &mut SiteData| -> Result<Tab> {
        let host = profile.chromium(
            env::var("MELLOW_CEF_OSR")?.into(),
            url("read-state"),
            size,
            true,
        )?;
        Ok(Tab { host, seen: vec![] })
    };
    let mut profile = SiteData::default();
    let mut normal = stock(&mut profile)?;
    normal.title("Ready guest - - - - -")?;
    let mut extension = tab(&mut profile, &url("write-state"), size)?;
    extension.title("Ready cookie local page index cache worker")?;
    stock(&mut profile)?.title("Ready guest - - - - -")?;
    tab(&mut profile, &url("read-state"), size)?
        .title("Ready cookie local - index cache worker")?;
    ensure!(normal.host.error().is_none() && extension.host.error().is_none());
    Ok(())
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
    let host = profile.compare("Chromium + uBO", load("read-state"), size)?;
    let mut pane = Tab { host, seen: vec![] };
    pane.title("Ready cookie local - index cache worker")?;
    // A protected Space still compares in a profile that disappears.
    let host = mellow_host::compare_chromium_ubo(load("read-state"), size)?;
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
        assert!(
            String::from_utf8_lossy(&out.stderr).contains("Start the experimental Chromium helper")
        );
        assert!(saved.path().read_dir()?.next().is_none());
    }
    Ok(())
}
