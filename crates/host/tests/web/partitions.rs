//! Local synthetic sign-in. Test web platform behavior from a real origin.
//! No external site, credentials or profile files are involved.
use super::*;
use mellow_host::SiteData;

pub(super) fn page(write: bool) -> Vec<u8> {
    let template = r#"<!doctype html><meta charset="utf-8">
    <style>body{background:#1470d0}input{width:128px}</style>
    <input autofocus oninput="document.title='Typed '+this.value">
    <script>
    // A storage failure can leave a promise pending indefinitely. Include
    // the stalled operation in the tab's diagnostic events on timeout.
    let pending = 'same-origin fetch';
    const report = setInterval(() => {document.title='Waiting for '+pending;}, 1500);
    async function check() {
      const write = WRITE;
      // A Strict cookie may be withheld on a new top-level navigation.
      // Test a same-origin request instead of weakening the cookie.
      const authenticated = await fetch('/signed-in').then(r=>r.text());
      pending='IndexedDB open';
      const db = await new Promise((ok,fail) => {
        const open = indexedDB.open('notes',1);
        open.onupgradeneeded = () => open.result.createObjectStore('log');
        open.onsuccess = () => ok(open.result);
        open.onerror = () => fail(open.error);
      });
      pending='cache open';
      const cache = await caches.open('log');
      if (write) {
        localStorage.setItem('sign','local');
        sessionStorage.setItem('state','page');
        pending='worker registration';
        const reg=await navigator.serviceWorker.register('/scope/sw.js');
        const worker=reg.active||reg.waiting||reg.installing;
        if(worker.state!=='activated'){
          pending='worker activation';
          await new Promise((ok,fail) => {
            worker.onstatechange = () => {
              if(worker.state==='activated') ok();
              if(worker.state==='redundant') fail(new Error());
            };
          });
        }
        pending='cache write';
        await cache.put('/entry',new Response('cache'));
        pending='IndexedDB write';
        await new Promise((ok,fail) => {
          const t = db.transaction('log','readwrite');
          t.objectStore('log').put('index','entry');
          t.oncomplete=ok;
          t.onabort=fail;
        });
      }
      pending='IndexedDB read';
      const entry = await new Promise((ok,fail)=>{
        const request=db.transaction('log').objectStore('log').get('entry');
        request.onsuccess = () => ok(request.result);
        request.onerror = () => fail(request.error);
      });
      db.close();
      pending='cache read';
      const item = await cache.match('/entry');
      pending='worker lookup';
      const registration = await navigator.serviceWorker.getRegistration('/scope/current');
      pending='cache body';
      document.title=['Ready',authenticated,localStorage.getItem('sign')||'-',
        sessionStorage.getItem('state')||'-',entry||'-',item ? await item.text() : '-',registration?.active?'worker':'-'].join(' ');
    }
    check().catch(e=>{document.title='Failed '+e.name}).finally(()=>clearInterval(report));
    </script>"#;
    template.replace("WRITE", &write.to_string()).into_bytes()
}

#[test]
#[ignore = "requires the Chromium helper"]
fn browser_partition() -> Result<()> {
    let binary = env::var("MELLOW_CEF_OSR")?;
    exercise(|profile, url, size| profile.chromium(binary.clone().into(), url, size, true))
}

#[test]
#[ignore = "requires the Gecko helper"]
fn gecko_partition() -> Result<()> {
    let binary = env::var("MELLOW_GECKO")?;
    exercise(|profile, url, size| profile.gecko(binary.clone().into(), url, size))
}

pub(super) fn exercise(
    launch: impl Fn(&mut SiteData, String, Size) -> Result<Box<dyn Host>>,
) -> Result<()> {
    let site = Site::new(String::new())?;
    let open = |owner: &mut SiteData, path: &str| -> Result<Tab> {
        let host = launch(
            owner,
            format!("{}/{path}", site.origin),
            Size::new(720, 460),
        )?;
        Ok(Tab { host, seen: vec![] })
    };
    let mut main = SiteData::default();
    let mut other = SiteData::default();
    let mut first = open(&mut main, "write-state")?;
    first.title("Ready cookie local page index cache worker")?;
    first.painted([0xd0, 0x70, 0x14, 0xff])?;
    let pulse = std::num::NonZeroU32::new(89).unwrap();
    first.host.pulse(pulse, true);
    first.wait(|e| *e == E::Pulse(pulse))?;
    assert!(!first.host.restart_stalled());
    first.host.freeze(true);
    let mut sibling = open(&mut main, "read-state")?;
    sibling.title("Ready cookie local - index cache worker")?;
    sibling.painted([0xd0, 0x70, 0x14, 0xff])?;
    let mut isolated = open(&mut other, "read-state")?;
    isolated.title("Ready guest - - - - -")?;
    isolated.painted([0xd0, 0x70, 0x14, 0xff])?;
    // Input, frames and focus must reach just the requested view.
    sibling.host.web(A::Focus(true));
    sibling.host.web(A::Text("one".into()));
    sibling.title("Typed one")?;
    first.host.freeze(false);
    first.host.web(A::Focus(true));
    first.host.web(A::Text("two".into()));
    first.title("Typed two")?;
    first.host.send(Input::Resize(Size::new(604, 304)));
    first.paint(|frame| frame.size == Size::new(604, 304))?;
    assert!(
        !sibling
            .seen
            .iter()
            .any(|e| matches!(e, E::Title{title,..} if title=="Typed two"))
    );
    drop(first);
    sibling.host.web(A::Focus(true));
    sibling.host.web(A::Text("more".into()));
    sibling.title("Typed onemore")?;
    drop(sibling);
    // Closing every tab keeps this temporary session alive until the
    // partition itself closes. A new owner always gets a new profile.
    let mut next = open(&mut main, "read-state")?;
    next.title("Ready cookie local - index cache worker")?;
    drop(main);
    assert!(next.host.error().is_some());
    let mut reset = SiteData::default();
    let mut fresh = open(&mut reset, "read-state")?;
    fresh.title("Ready guest - - - - -")?;
    Ok(())
}
#[test]
#[ignore = "Requires a Gecko build with the signed extension"]
fn gecko_partition_picker() -> Result<()> {
    partition_picker(|owner, url, size| owner.gecko(env::var("MELLOW_GECKO")?.into(), url, size))
}

pub(super) fn partition_picker(
    launch: impl Fn(&mut SiteData, String, Size) -> Result<Box<dyn Host>>,
) -> Result<()> {
    let a = Site::new(String::new())?;
    let origin = a.origin.replace("127.0.0.1", "rules.localhost");
    let url = format!("{origin}/picker");
    let mut profile = SiteData::default();
    let mut other = SiteData::default();
    let open = |owner: &mut SiteData| -> Result<Tab> {
        let host = launch(owner, url.clone(), Size::new(720, 900))?;
        Ok(Tab { host, seen: vec![] })
    };
    let mut existing = open(&mut profile)?;
    existing.title("Target visible")?;
    apply_picker(open(&mut profile)?, &url)?;
    existing.host.web(A::Reload { fresh: true });
    existing.title("Target hidden")?;
    let mut new_tab = open(&mut profile)?;
    new_tab.title("Target hidden")?;
    let mut isolated = open(&mut other)?;
    isolated.title("Target visible")?;
    isolated.paint(|f| f.pixels[(720 * 110 + 85) * 4..][..4] == [16, 106, 208, 255])?;
    Ok(())
}
#[test]
#[ignore = "Requires a Gecko build with the Mellow chrome module"]
fn gecko_partition_sizes() -> Result<()> {
    let a = Site::new(String::new())?;
    let mut profile = SiteData::default();
    let mut open = |size| -> Result<Tab> {
        let host = profile.gecko(
            env::var("MELLOW_GECKO")?.into(),
            format!("{}/screen", a.origin),
            size,
        )?;
        Ok(Tab { host, seen: vec![] })
    };
    let mut left = open(Size::new(720, 460))?;
    let mut right = open(Size::new(460, 380).scaled(1.5))?;
    for page in [&mut left, &mut right] {
        page.address(&format!("{}/screen", a.origin), true)?;
    }
    let mut check = |l: Size, r: Size| -> Result<()> {
        for (page, size) in [(&mut left, l), (&mut right, r)] {
            page.host.send(Input::Resize(size));
        }
        for page in [&mut left, &mut right] {
            page.painted([0xd0, 0x70, 0x14, 0xff])?;
        }
        for (page, size) in [(&mut right, r), (&mut left, l)] {
            page.click(128.);
            page.title(&format!(
                "click {} {} {}",
                size.factor(),
                size.width(),
                size.height()
            ))?;
        }
        Ok(())
    };
    check(Size::new(720, 460), Size::new(460, 380).scaled(1.5))?;
    check(
        Size::new(721, 461).scaled(1.25),
        Size::new(470, 320).scaled(2.),
    )?;
    check(Size::new(720, 460).scaled(2.), Size::new(370, 350))?;
    Ok(())
}
#[test]
#[ignore = "Requires a Gecko build with the Mellow chrome module"]
fn gecko_partition_zoom() -> Result<()> {
    let a = Site::new(String::new())?;
    let url = format!("{}/zoom", a.origin);
    let mut profile = SiteData::default();
    let host = profile.gecko(
        env::var("MELLOW_GECKO")?.into(),
        url.clone(),
        Size::new(720, 460),
    )?;
    check_gecko_zoom(Tab { host, seen: vec![] }, &url)
}
fn rejected_chromium_store(store: mellow_sites::Store) -> Result<()> {
    rejected_store(store, |profile, url, size| {
        profile.chromium(env::var("MELLOW_CEF_OSR")?.into(), url, size, true)
    })?;
    Ok(())
}

pub(super) fn rejected_store(
    store: mellow_sites::Store,
    launch: impl FnOnce(&mut SiteData, String, Size) -> Result<Box<dyn Host>>,
) -> Result<String> {
    let observer = TcpListener::bind("127.0.0.1:0")?;
    observer.set_nonblocking(true)?;
    let mut profile = SiteData::saved(store);
    let host = launch(
        &mut profile,
        format!("http://{}/private", observer.local_addr()?),
        Size::new(720, 460),
    )?;
    let start = Instant::now();
    let reason = loop {
        if let Some(reason) = host.error() {
            break reason;
        }
        ensure!(
            start.elapsed() < Duration::from_secs(8),
            "The engine did not reject the profile."
        );
        thread::sleep(Duration::from_millis(8));
    };
    drop((host, profile));
    assert_eq!(
        observer.accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
    Ok(reason)
}

#[test]
#[ignore = "requires the Chromium helper"]
fn browser_refuses_an_invalid_default_profile_before_loading() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let store = mellow_sites::Store::reserve(dir.path(), mellow_model::Id::new_v4())?;
    let folder = store.claim(mellow_sites::Engine::Chromium)?;
    let path = folder.path().join("Default");
    std::fs::write(&path, "unrelated")?;
    drop(folder);
    rejected_chromium_store(store)?;
    assert_eq!(std::fs::read_to_string(path)?, "unrelated");
    Ok(())
}

#[cfg(windows)]
#[test]
#[ignore = "requires the Chromium helper"]
fn browser_refuses_a_long_windows_path_before_loading() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let long = dir.path().join("profile".repeat(26));
    std::fs::create_dir(&long)?;
    let store = mellow_sites::Store::reserve(&long, mellow_model::Id::new_v4())?;
    rejected_chromium_store(store)
}

fn incompatible_profile(
    engine: mellow_sites::Engine,
    name: &str,
    marker: &str,
    reason: &str,
    launch: impl Fn(&mut SiteData, String, Size) -> Result<Box<dyn Host>>,
) -> Result<()> {
    let home = tempfile::tempdir()?;
    let store = mellow_sites::Store::reserve(home.path(), mellow_model::Id::new_v4())?;
    let lease = store.claim(engine)?;
    let path = lease.path().join(name);
    std::fs::write(&path, marker)?;
    drop(lease);
    let actual = rejected_store(store.clone(), &launch)?;
    ensure!(actual.contains(reason), "{actual}");
    assert_eq!(std::fs::read_to_string(&path)?, marker);
    assert_eq!(std::fs::read_dir(path.parent().unwrap())?.count(), 1);
    std::fs::remove_file(path)?;
    // No requests and no automatic fallback. A compatible build can
    // still open the same profile.
    let site = Site::new(String::new())?;
    let mut owner = SiteData::saved(store);
    let host = launch(
        &mut owner,
        format!("{}/read-state", site.origin),
        Size::new(720, 460),
    )?;
    Tab { host, seen: vec![] }.title("Ready guest - - - - -")?;
    Ok(())
}

#[test]
#[ignore = "requires the Chromium helper"]
fn browser_refuses_a_newer_profile_before_loading() -> Result<()> {
    incompatible_profile(
        mellow_sites::Engine::Chromium,
        "Mellow Chromium Version",
        "999.0.1.1\n",
        "newer Chromium",
        |profile, url, size| profile.chromium(env::var("MELLOW_CEF_OSR")?.into(), url, size, true),
    )
}

#[test]
#[ignore = "requires the Chromium helper"]
fn browser_refuses_a_damaged_profile_version_before_loading() -> Result<()> {
    incompatible_profile(
        mellow_sites::Engine::Chromium,
        "Mellow Chromium Version",
        "158.",
        "check the Chromium version",
        |profile, url, size| profile.chromium(env::var("MELLOW_CEF_OSR")?.into(), url, size, true),
    )
}

#[test]
#[ignore = "requires the Gecko helper"]
fn gecko_refuses_a_newer_profile_before_loading() -> Result<()> {
    incompatible_profile(
        mellow_sites::Engine::Gecko,
        "compatibility.ini",
        "[Compatibility]\nLastVersion=999.0.1_123/123\n",
        "newer Gecko",
        |profile, url, size| profile.gecko(env::var("MELLOW_GECKO")?.into(), url, size),
    )
}

#[test]
#[ignore = "requires the Chromium helper"]
fn browser_saved_profile() -> Result<()> {
    let binary = env::var("MELLOW_CEF_OSR")?;
    saved_profile(|profile, url, size| profile.chromium(binary.clone().into(), url, size, true))
}

#[test]
#[ignore = "requires the Gecko helper"]
fn gecko_saved_profile() -> Result<()> {
    let binary = env::var("MELLOW_GECKO")?;
    saved_profile(|profile, url, size| profile.gecko(binary.clone().into(), url, size))
}

#[test]
#[ignore = "requires the Chromium helper"]
fn browser_stalled_restart_preserves_saved_data() -> Result<()> {
    let binary = env::var("MELLOW_CEF_OSR")?;
    stalled_restart(mellow_sites::Engine::Chromium, |profile, url, size| {
        profile.chromium(binary.clone().into(), url, size, true)
    })
}

#[test]
#[ignore = "requires the Gecko helper"]
fn gecko_stalled_restart_preserves_saved_data() -> Result<()> {
    let binary = env::var("MELLOW_GECKO")?;
    stalled_restart(mellow_sites::Engine::Gecko, |profile, url, size| {
        profile.gecko(binary.clone().into(), url, size)
    })
}

pub(super) fn stalled_restart(
    engine: mellow_sites::Engine,
    launch: impl Fn(&mut SiteData, String, Size) -> Result<Box<dyn Host>>,
) -> Result<()> {
    let site = Site::new(String::new())?;
    let home = tempfile::tempdir()?;
    let store = mellow_sites::Store::reserve(home.path(), mellow_model::Id::new_v4())?;
    let open = |owner: &mut SiteData, path: &str| -> Result<Tab> {
        let host = launch(
            owner,
            format!("{}/{path}", site.origin),
            Size::new(720, 460),
        )?;
        Ok(Tab { host, seen: vec![] })
    };
    {
        let mut profile = SiteData::saved(store.clone());
        open(&mut profile, "write-saved")?.title("Ready cookie local page index cache worker")?;
    }
    {
        // Keep the new helper waiting on a real, exclusive engine lease.
        // Confirm Restart before the only tab can send its URL. The new
        // process must wait too, without falling back to an empty store.
        let lease = store.claim(engine)?;
        let mut profile = SiteData::saved(store.clone());
        let blocked = open(&mut profile, "write-state")?;
        assert_eq!(
            blocked.host.opening_status(),
            Some(mellow_host::OpeningStatus::Queued)
        );
        assert!(!blocked.host.restart_stalled());
        blocked.host.stop();
        let mut retry = open(&mut profile, "read-state")?;
        thread::sleep(Duration::from_millis(150));
        assert_eq!(
            retry.host.opening_status(),
            Some(mellow_host::OpeningStatus::Queued)
        );
        drop(lease);
        retry.title("Ready cookie local - index cache worker")?;
    }
    for resume in [false, true] {
        // A second tab owns the profile too. Confirm a fresh start for
        // just one tab, then let its sibling recover or close. Later tabs
        // must find the saved sign-in without reloading the fresh tab.
        let lease = store.claim(engine)?;
        let mut profile = SiteData::saved(store.clone());
        let blocked = open(&mut profile, "write-state")?;
        let mut sibling = open(&mut profile, "read-state")?;
        assert!(blocked.host.restart_stalled());
        blocked.host.stop();
        let mut retry = open(&mut profile, "read-state")?;
        if !resume {
            sibling.host.stop();
        }
        drop(lease);
        assert!(!retry.host.uses_saved_site_data());
        retry.title("Ready guest - - - - -")?;
        // The title can precede autofocus on the restored document.
        retry.painted([0xd0, 0x70, 0x14, 0xff])?;
        retry.host.web(A::Focus(true));
        retry.host.web(A::Text("one".into()));
        retry.title("Typed one")?;
        if resume {
            sibling.title("Ready cookie local - index cache worker")?;
            let pulse = std::num::NonZeroU32::new(89).unwrap();
            sibling.host.pulse(pulse, true);
            sibling.wait(|e| *e == E::Pulse(pulse))?;
        }
        let mut next = open(&mut profile, "read-state")?;
        assert!(next.host.uses_saved_site_data());
        next.title("Ready cookie local - index cache worker")?;
        assert!(!retry.host.uses_saved_site_data());
        retry.host.web(A::Focus(true));
        retry.host.web(A::Text("more".into()));
        retry.title("Typed onemore")?;
    }
    store.erase()?;
    Ok(())
}

pub(super) fn saved_profile(
    launch: impl Fn(&mut SiteData, String, Size) -> Result<Box<dyn Host>>,
) -> Result<()> {
    let site = Site::new(String::new())?;
    let dir = tempfile::Builder::new()
        .prefix("browser with spaces ")
        .tempdir()?;
    let owner = mellow_model::Id::new_v4();
    let store = mellow_sites::Store::reserve(dir.path(), owner)?;
    let open = |owner: &mut SiteData, path: &str| -> Result<Tab> {
        let host = launch(
            owner,
            format!("{}/{path}", site.origin),
            Size::new(720, 460),
        )?;
        Ok(Tab { host, seen: vec![] })
    };
    {
        let mut profile = SiteData::saved(store.clone());
        assert_eq!(profile.generation(), Some(store.id()));
        open(&mut profile, "write-saved")?.title("Ready cookie local page index cache worker")?;
        assert!(store.erase().is_err());
    }
    {
        // Always start a brand new browser process. No grace period for
        // pending IDB, service worker registrations or cookie writes.
        let mut profile = SiteData::saved(store.clone());
        open(&mut profile, "read-state")?.title("Ready cookie local - index cache worker")?;
        // Replace the saved sign-in with a session cookie.
        open(&mut profile, "write-state")?.title("Ready cookie local page index cache worker")?;
    }
    {
        let mut profile = SiteData::saved(store.clone());
        open(&mut profile, "read-state")?.title("Ready guest local - index cache worker")?;
    }
    store.erase()?;
    let mut profile = SiteData::saved(mellow_sites::Store::reserve(dir.path(), owner)?);
    open(&mut profile, "read-state")?.title("Ready guest - - - - -")?;
    Ok(())
}
#[test]
#[ignore = "requires Gecko with the signed extension"]
fn gecko_reuses_the_verified_blocker_on_restart() -> Result<()> {
    let a = Site::new(String::new())?;
    let origin = a.origin.replace("127.0.0.1", "rules.localhost");
    let dir = tempfile::Builder::new()
        .prefix("saved browser #1 ")
        .tempdir()?;
    let store = mellow_sites::Store::reserve(dir.path(), mellow_model::Id::new_v4())?;
    let check = || -> Result<()> {
        let mut profile = SiteData::saved(store.clone());
        let host = profile.gecko(
            env::var("MELLOW_GECKO")?.into(),
            format!("{origin}/protection"),
            Size::new(720, 460),
        )?;
        let mut tab = Tab { host, seen: vec![] };
        tab.title("blocked hidden")?;
        tab.wait(|e| {
            matches!(e, E::Protection { enabled: true, badge, .. }
            if badge.parse::<u32>().is_ok_and(|n| n >= 1))
        })
    };
    check()?;
    // Keep the installed file open so a reinstall cannot reuse its inode.
    // On Windows a sharing violation could itself affect the second launch.
    #[cfg(unix)]
    let installed = || -> Result<std::fs::File> {
        let lease = store.claim(mellow_sites::Engine::Gecko)?;
        Ok(std::fs::File::open(
            lease.path().join("extensions/uBlock0@raymondhill.net.xpi"),
        )?)
    };
    #[cfg(unix)]
    let first = installed()?;
    check()?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        assert_eq!(first.metadata()?.ino(), installed()?.metadata()?.ino());
    }
    store.erase()?;
    Ok(())
}

#[test]
#[ignore = "requires Gecko with the signed extension"]
fn gecko_saved_filter() -> Result<()> {
    saved_filter(|owner, url, size| owner.gecko(env::var("MELLOW_GECKO")?.into(), url, size))
}

pub(super) fn edit_rule(tab: &mut Tab, replace: bool, rule: &str) -> Result<()> {
    // At 720px, a horizontal scrollbar can move the iframe down by
    // 15–17px. Find the first two blue checkmarks on Settings.
    let color = |f: &mellow_host::Frame, x: usize, y: usize| {
        let i = (720 * y + x) * 4;
        [f.pixels[i], f.pixels[i + 1], f.pixels[i + 2]]
    };
    let blue = |p: [u8; 3]| p[0] > 145 && p[1] < 135 && p[2] < 70;
    tab.paint(|f| {
        color(f, 620, 76).iter().all(|v| *v >= 220)
            && (57..85).any(|y| blue(color(f, 15, y)) && blue(color(f, 15, y + 31)))
    })?;
    tab.click_at(267., 18., Button::Left);
    // CodeMirror paints an empty buffer before the saved filters arrive.
    // Wait for readUserFilters to check "Enable my custom filters". A seeded
    // profile also has several lines of rules which Ctrl+A will replace.
    let active = |f: &mellow_host::Frame| blue(color(f, 18, 77));
    tab.paint(|f| {
        !active(f)
            && (139..161).any(|y| blue(color(f, 10, y)))
            && color(f, 80, 380) == [255; 3]
            && (242..293).any(|y| color(f, 21, y)[2] < 145)
            && (!replace
                || (273..322).any(|y| (65..335).filter(|&x| color(f, x, y)[2] < 105).count() > 28))
    })?;
    tab.click_at(112., 280., Button::Left);
    if replace {
        tab.type_key(65, 4, "");
    }
    for c in rule.chars() {
        let (code, flags) = match c {
            '#' => (51, 2),
            '-' => (189, 0),
            '.' => (190, 0),
            _ => (c.to_ascii_uppercase() as u16, 0),
        };
        tab.type_key(code, flags, &c.to_string());
    }
    tab.paint(active)?;
    tab.click_at(78., 78., Button::Left);
    tab.paint(|f| !active(f))?;
    Ok(())
}

#[test]
#[ignore = "requires Gecko with the signed extension"]
fn gecko_typed_rule() -> Result<()> {
    typed_rule(|owner, url, size| owner.gecko(env::var("MELLOW_GECKO")?.into(), url, size))
}

pub(super) fn typed_rule(
    launch: impl Fn(&mut SiteData, String, Size) -> Result<Box<dyn Host>>,
) -> Result<()> {
    use mellow_host::BlockerPanel::*;
    let a = Site::new(String::new())?;
    let origin = a.origin.replace("127.0.0.1", "rules.localhost");
    let url = format!("{origin}/picker");
    let dir = tempfile::Builder::new().prefix("mellow-rules-").tempdir()?;
    let store = mellow_sites::Store::reserve(dir.path(), mellow_model::Id::new_v4())?;
    let open = |owner: &mut SiteData| -> Result<Tab> {
        let host = launch(owner, url.clone(), Size::new(720, 780))?;
        Ok(Tab { host, seen: vec![] })
    };
    {
        let mut profile = SiteData::saved(store.clone());
        let mut tab = open(&mut profile)?;
        tab.title("Target visible")?;
        tab.host.web(A::Focus(true));
        tab.host.web(A::Blocker(Dashboard));
        tab.wait(|e| {
            matches!(
                e,
                E::Protection {
                    panel: Dashboard,
                    ..
                }
            )
        })?;
        edit_rule(&mut tab, false, "rules.localhost###target")?;
        tab.host.web(A::Blocker(Closed));
        tab.wait(|e| matches!(e, E::Protection { panel: Closed, .. }))?;
        tab.seen.extend(tab.host.events());
        ensure!(tab.seen.iter().all(|e| match e {
            E::Refused | E::Open { .. } | E::Failure { .. } | E::Edited => false,
            E::Address { url: current, .. } | E::Title { url: current, .. } => current == &url,
            _ => true,
        }));
    }
    {
        let mut next = SiteData::saved(store.clone());
        let mut first = open(&mut next)?;
        first.title("Target hidden")?;
        first.paint(|f| f.pixels[(720 * 110 + 85) * 4..][..4] == [208, 112, 20, 255])?;
        open(&mut SiteData::default())?.title("Target visible")?;
    }
    store.erase()?;
    Ok(())
}

pub(super) fn saved_filter(
    launch: impl Fn(&mut SiteData, String, Size) -> Result<Box<dyn Host>>,
) -> Result<()> {
    let a = Site::new(String::new())?;
    let origin = a.origin.replace("127.0.0.1", "rules.localhost");
    let url = format!("{origin}/picker");
    let dir = tempfile::Builder::new().prefix("mellow-rules-").tempdir()?;
    let store = mellow_sites::Store::reserve(dir.path(), mellow_model::Id::new_v4())?;
    let open = |owner: &mut SiteData| -> Result<Tab> {
        let host = launch(owner, url.clone(), Size::new(720, 900))?;
        Ok(Tab { host, seen: vec![] })
    };
    {
        let mut profile = SiteData::saved(store.clone());
        apply_picker(open(&mut profile)?, &url)?;
    }
    {
        let mut next = SiteData::saved(store.clone());
        let mut first = open(&mut next)?;
        first.title("Target hidden")?;
        first.paint(|f| f.pixels[(720 * 110 + 85) * 4..][..4] == [208, 112, 20, 255])?;
        open(&mut SiteData::default())?.title("Target visible")?;
    }
    store.erase()?;
    Ok(())
}
#[test]
#[ignore = "Requires the Chromium helper"]
fn browser_mute() -> Result<()> {
    let binary = env::var("MELLOW_CEF_OSR")?;
    mute(|profile, url, size| profile.chromium(binary.clone().into(), url, size, true))
}

#[test]
#[ignore = "Requires the Gecko helper"]
fn gecko_mute() -> Result<()> {
    let binary = env::var("MELLOW_GECKO")?;
    mute(|profile, url, size| profile.gecko(binary.clone().into(), url, size))
}

// No audio device or sound playback required. The helper reads the native
// browser's mute state after each change. Exercise two views of one profile.
pub(super) fn mute(
    launch: impl Fn(&mut SiteData, String, Size) -> Result<Box<dyn Host>>,
) -> Result<()> {
    fn check(tab: &mut Tab, requested: bool, hidden: bool) -> Result<()> {
        tab.wait(|e| {
            *e == E::Sound {
                requested,
                hidden,
                muted: requested || hidden,
            }
        })
    }
    let site = Site::new(String::new())?;
    let mut profile = SiteData::default();
    let mut open = || -> Result<Tab> {
        let host = launch(
            &mut profile,
            format!("{}/", site.origin),
            Size::new(720, 460),
        )?;
        let mut tab = Tab { host, seen: vec![] };
        tab.title("Seabirds")?;
        Ok(tab)
    };
    let mut left = open()?;
    let mut right = open()?;
    left.host.web(A::Mute(true));
    check(&mut left, true, false)?;
    right.host.freeze(true);
    check(&mut right, false, true)?;
    right.host.freeze(false);
    check(&mut right, false, false)?;
    left.host.freeze(true);
    check(&mut left, true, true)?;
    left.host.freeze(false);
    check(&mut left, true, false)?;
    let next = format!("{}/permissions", site.origin);
    left.host.web(A::Load(next.clone()));
    left.address(&next, true)?;
    left.title("Permissions")?;
    left.host.web(A::Mute(true));
    check(&mut left, true, false)?;
    left.host.freeze(true);
    check(&mut left, true, true)?;
    left.host.web(A::Mute(false));
    check(&mut left, false, true)?;
    left.host.freeze(false);
    check(&mut left, false, false)?;
    Ok(())
}
#[test]
#[ignore = "requires the Chromium helper"]
fn browser_ordinary_and_two_isolated_profiles() -> Result<()> {
    let binary = env::var("MELLOW_CEF_OSR")?;
    ordinary_and_two_isolated_profiles(|profile, url, size| {
        profile.chromium(binary.clone().into(), url, size, true)
    })
}

#[test]
#[ignore = "requires the Gecko helper"]
fn gecko_ordinary_and_two_isolated_profiles() -> Result<()> {
    let binary = env::var("MELLOW_GECKO")?;
    ordinary_and_two_isolated_profiles(|profile, url, size| {
        profile.gecko(binary.clone().into(), url, size)
    })
}

pub(super) fn ordinary_and_two_isolated_profiles(
    launch: impl Fn(&mut SiteData, String, Size) -> Result<Box<dyn Host>>,
) -> Result<()> {
    let dir = tempfile::tempdir()?;
    let site = Site::new(String::new())?;
    let reserve = || mellow_sites::Store::reserve(dir.path(), mellow_model::Id::new_v4());
    let ordinary = reserve()?;
    let isolated = reserve()?;
    let protected = reserve()?;
    let mut regular = SiteData::saved(ordinary.clone());
    let mut first = SiteData::saved(isolated.clone());
    let mut second = SiteData::restricted(Some(protected.clone()));
    let mut visit = 0;
    let mut open = |profile: &mut SiteData, write: bool, expected: &str| -> Result<()> {
        visit += 1;
        let path = if write { "write-saved" } else { "read-state" };
        let host = launch(
            profile,
            format!("{}/{path}", site.origin),
            Size::new(720, 460),
        )?;
        if profile.is_restricted() {
            assert!(!host.can_request_capture());
            assert!(!host.can_inspect());
        }
        let mut tab = Tab { host, seen: vec![] };
        tab.title(expected).map_err(|error| {
            error.context(format!("Visit {visit} to /{path}, expected {expected}"))
        })
    };
    const NEW: &str = "Ready guest - - - - -";
    const WRITE: &str = "Ready cookie local page index cache worker";
    const SIGNED_IN: &str = "Ready cookie local - index cache worker";
    open(&mut regular, true, WRITE)?;
    open(&mut regular, false, SIGNED_IN)?;
    open(&mut first, false, NEW)?;
    open(&mut first, true, WRITE)?;
    open(&mut first, false, SIGNED_IN)?;
    open(&mut second, false, NEW)?;
    open(&mut second, true, WRITE)?;
    drop(first.retire());
    drop(second.retire());
    first = SiteData::saved(isolated.clone());
    second = SiteData::restricted(Some(protected.clone()));
    open(&mut first, false, SIGNED_IN)?;
    open(&mut second, false, SIGNED_IN)?;
    drop(first.retire());
    isolated.erase()?;
    first = SiteData::saved(reserve()?);
    open(&mut first, false, NEW)?;
    open(&mut second, false, SIGNED_IN)?;
    open(&mut regular, false, SIGNED_IN)?;
    drop((first, second, regular));
    ordinary.erase()?;
    protected.erase()?;
    Ok(())
}
#[cfg(all(
    target_os = "linux",
    any(feature = "webkit-tests", feature = "ladybird-profiles")
))]
pub(super) fn sibling_scale(
    launch: impl Fn(&mut SiteData, String, Size) -> Result<Box<dyn Host>>,
) -> Result<()> {
    let a = Site::new(String::new())?;
    let mut profile = SiteData::default();
    let mut live = vec![];
    for scale in [1., 1., 1.5, 1.25] {
        let size = Size::new(720, 460).scaled(scale);
        let mut tab = Tab {
            host: launch(&mut profile, format!("{}/screen", a.origin), size)?,
            seen: vec![],
        };
        tab.painted([0xd0, 0x70, 0x14, 0xff])?;
        tab.click(128.);
        tab.wait(|e| {
            if let E::Title { title, .. } = e
                && title.starts_with("click ")
            {
                assert_eq!(title, &format!("click {scale} 720 460"));
                true
            } else {
                false
            }
        })?;
        live.push(tab);
    }
    Ok(())
}
