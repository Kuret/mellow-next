//! Same origins and assertions as the shipping engines. Only run inside
//! the network and filesystem namespaces created by ladybird-lab.sh.
use super::*;
use mellow_host::SiteData;

fn launch(profile: &mut SiteData, url: String, size: Size) -> Result<Box<dyn Host>> {
    let host = profile.ladybird_probe(env::var("MELLOW_LADYBIRD")?.into(), url, size)?;
    assert!(!host.can_request_capture());
    assert!(!host.can_inspect());
    Ok(host)
}

#[test]
#[ignore = "Requires the offline Ladybird profile helper"]
fn ladybird_accessibility() -> Result<()> {
    let mut profile = SiteData::default();
    accessibility::check(|url| {
        let host = launch(&mut profile, url.into(), Size::new(720, 460))?;
        Ok(Tab { host, seen: vec![] })
    })
}

#[test]
#[ignore = "Requires the offline Ladybird profile helper"]
fn ladybird_downloads() -> Result<()> {
    downloads::exercise(launch)
}

#[test]
#[ignore = "Requires the offline Ladybird profile helper"]
fn ladybird_downloads_restricted() -> Result<()> {
    downloads::restricted(launch)
}

#[test]
#[ignore = "Requires the offline Ladybird profile helper"]
fn ladybird_partition() -> Result<()> {
    partitions::exercise(launch)
}

#[test]
#[ignore = "Requires the offline Ladybird profile helper"]
fn ladybird_stalled_restart_preserves_saved_data() -> Result<()> {
    partitions::stalled_restart(mellow_sites::Engine::LadybirdLab, launch)
}

#[test]
#[ignore = "Requires the offline Ladybird profile helper"]
fn ladybird_saved_profile() -> Result<()> {
    partitions::saved_profile(launch)
}

#[test]
#[ignore = "Requires the offline Ladybird profile helper"]
fn ladybird_keeps_sockets_out_of_deeply_nested_site_storage() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let site = Site::new(String::new())?;
    let data = dir.path().join("managed/".repeat(18));
    std::fs::create_dir_all(&data)?;
    let store = mellow_sites::Store::reserve(&data, mellow_model::Id::new_v4())?;
    let open = |path: &str, title: &str| -> Result<()> {
        let mut profile = SiteData::restricted(Some(store.clone()));
        let host = launch(
            &mut profile,
            format!("{}/{path}", site.origin),
            Size::new(720, 460),
        )?;
        Tab { host, seen: vec![] }.title(title)
    };
    open("write-saved", "Ready cookie local page index cache worker")?;
    open("read-state", "Ready cookie local - index cache worker")?;
    store.erase()
}

#[test]
fn profile_experiment_rejects_non_fixture_addresses_before_launch() {
    let mut profile = SiteData::default();
    for url in [
        "https://example.com/read-state",
        "http://127.0.0.1:8080/other",
        "http://127.0.0.1:0/read-state",
        "http://127.0.0.1:080/read-state",
        "http://127.0.0.1:8080/read-state#here",
        "http://127.0.0.1:8080/write-state?save",
        "http://127.0.0.1:8080/field-check",
        "http://127.0.0.1:8080/field-check?save",
        "https://127.0.0.1:8080/field-check?",
        "https://127.0.0.1:8080/field-check?save#x",
        "https://127.0.0.1:8080/field-check?save&x",
        "https://127.0.0.1:8080/write-state",
        "https://127.0.0.1:8080/uploads",
        "http://127.0.0.1:8080/uploads#x",
        "http://127.0.0.1:8080/uploads?next",
        "http://localhost:8080/uploads",
        "http://127.0.0.1:8080@host.invalid/uploads",
        "https://127.0.0.1:8080@host.invalid/field-check",
        "http://127.0.0.1:8080@somewhere.invalid/read-state",
    ] {
        let error = profile
            .ladybird_probe("/missing".into(), url.into(), Size::new(720, 460))
            .err()
            .expect("A non-fixture address must be rejected");
        assert_eq!(error.to_string(), "Ladybird requires a local test page.");
    }
    let url = "http://127.0.0.1:8080/read-filter";
    for (binary, reason) in [
        ("other", "Ladybird requires an absolute helper path."),
        (
            "/missing",
            "Ladybird profile tests need a separate lab store.",
        ),
    ] {
        let error = profile
            .ladybird_probe(binary.into(), url.into(), Size::new(720, 460))
            .err()
            .expect("Expected rejection before starting a process");
        assert_eq!(error.to_string(), reason);
    }
    assert!(!profile.in_use());
}
#[test]
fn picker_requires_a_temporary_unrestricted_test_profile() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let store = mellow_sites::Store::reserve(dir.path(), mellow_model::Id::new_v4())?;
    for mut profile in [
        SiteData::restricted(None),
        SiteData::restricted(Some(store.clone())),
        SiteData::saved(store),
    ] {
        let in_use = profile.in_use();
        let error = profile
            .ladybird_probe(
                "/missing".into(),
                "http://127.0.0.1:8080/uploads".into(),
                Size::new(720, 460),
            )
            .err()
            .unwrap();
        assert_eq!(
            error.to_string(),
            "The Ladybird file selection test needs a temporary profile outside any isolated Space."
        );
        assert_eq!(profile.in_use(), in_use);
    }
    Ok(())
}

#[test]
#[ignore = "Requires the offline Ladybird profile helper"]
fn ladybird_file_choice() -> Result<()> {
    let site = Site::new(String::new())?;
    let url = format!("{}/uploads", site.origin);
    let mut profile = SiteData::default();
    let mut open = || -> Result<Tab> {
        let host = launch(&mut profile, url.clone(), Size::new(720, 460))?;
        let mut tab = Tab { host, seen: vec![] };
        tab.address(&url, true)?;
        Ok(tab)
    };
    let mut tab = open()?;
    let mut sibling = open()?;
    for view in [&mut tab, &mut sibling] {
        view.title("Pick")?;
        view.painted([0xd0, 0x70, 0x14, 0xff])?;
    }
    uploads::selections(&mut tab, &mut sibling, &site.origin, false)?;
    uploads::late_reply(&mut open()?, &site.origin)?;

    let dir = tempfile::tempdir()?;
    let file = dir.path().join("Düne.txt");
    std::fs::write(&file, "ridge")?;
    for (y, title) in [(340., "Multiple"), (405., "Disabled")] {
        let mut view = open()?;
        view.title("Pick")?;
        view.painted([0xd0, 0x70, 0x14, 0xff])?;
        let ticket = uploads::ask(&mut view, 22., &site.origin, false)?;
        let selection = view
            .host
            .upload_target(ticket.id)
            .unwrap()
            .choose(vec![file.clone()])?
            .prepare()?;
        view.click_at(330., y, Button::Left);
        view.title(title)?;
        // An early withdrawal and a rejection on reply are both safe.
        view.host.answer_upload(ticket.id, Some(selection));
        uploads::closed(&mut view, ticket.id, false)?;
        view.click(225.);
        view.title("Responsive")?;
        assert!(
            !view
                .seen
                .iter()
                .any(|e| matches!(e, E::Edited | E::Upload(_)))
        );
    }
    Ok(())
}

#[test]
#[ignore = "Requires the offline Ladybird profile helper"]
fn ladybird_ordinary_and_two_isolated_profiles() -> Result<()> {
    partitions::ordinary_and_two_isolated_profiles(launch)
}
#[test]
#[ignore = "Requires the offline Ladybird profile helper"]
fn ladybird_losing_a_renderer_keeps_an_unsubmitted_draft_alive() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let site = Site::new(String::new())?;
    let store = mellow_sites::Store::reserve(dir.path(), mellow_model::Id::new_v4())?;
    let mut profile = SiteData::saved(store.clone());
    let mut open = |path: &str| -> Result<Tab> {
        let host = launch(
            &mut profile,
            format!("{}/{path}", site.origin),
            Size::new(720, 460),
        )?;
        Ok(Tab { host, seen: vec![] })
    };
    let mut draft = open("write-saved")?;
    draft.title("Ready cookie local page index cache worker")?;
    draft.host.web(A::Focus(true));
    draft.host.web(A::Text("sample".into()));
    draft.title("Typed sample")?;
    let mut lost = open("crash-view")?;
    lost.address(&format!("{}/crash-view", site.origin), true)?;
    let start = Instant::now();
    while lost.host.error().is_none() {
        ensure!(start.elapsed() < Duration::from_secs(8));
        thread::sleep(Duration::from_millis(8));
    }
    assert!(draft.host.error().is_none());
    draft.host.web(A::Focus(true));
    draft.host.web(A::Text(" draft".into()));
    draft.title("Typed sample draft")?;
    drop(lost);
    open("read-state")?.title("Ready cookie local - index cache worker")?;
    drop(profile.retire());
    assert!(draft.host.error().is_some());
    store.erase()?;
    Ok(())
}
pub(super) const FILTER_PAGE: &[u8] = br#"<!doctype html>
<title>Checking</title>
<div class="lighting-sample" id=card>Ad</div>
<script src="/lighting-sample.js"></script>
<script>
  let presses = 0;
  let releases = 0;
  onmousedown = () => presses++;
  onmouseup = () => releases++;
  setInterval(() => {
    const status = presses || releases ? 'input ' + presses + ' ' + releases : [
      window.promoted === true ? 'loaded' : 'blocked',
      getComputedStyle(document.getElementById('card')).display === 'none' ? 'hidden' : 'visible',
      window.mellowFilterMarker === true ? 'marked' : 'unmarked'
    ].join(' ');
    if (document.title !== status) document.title = status;
  }, 20);
</script>"#;

#[test]
#[ignore = "Requires the offline Ladybird profile helper"]
fn ladybird_filter_rules_follow_only_the_profile_that_saved_them() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let site = Site::new(String::new())?;
    let owner = mellow_model::Id::new_v4();
    let main = mellow_sites::Store::reserve(dir.path(), owner)?;
    let other = mellow_sites::Store::reserve(dir.path(), mellow_model::Id::new_v4())?;
    let open = |profile: &mut SiteData, path: &str| -> Result<Tab> {
        let host = launch(
            profile,
            format!("{}/{path}", site.origin),
            Size::new(720, 460),
        )?;
        Ok(Tab { host, seen: vec![] })
    };
    let mut regular = SiteData::saved(main.clone());
    let mut isolated = SiteData::restricted(Some(other.clone()));
    let mut seeded = open(&mut regular, "write-filter")?;
    seeded.title("blocked hidden marked")?;
    let mut clean = open(&mut isolated, "read-filter")?;
    clean.title("loaded visible unmarked")?;
    drop(regular.retire());
    assert!(seeded.host.error().is_some());
    regular = SiteData::saved(main.clone());
    open(&mut regular, "read-filter")?.title("blocked hidden marked")?;
    drop(regular.retire());
    main.erase()?;
    regular = SiteData::saved(mellow_sites::Store::reserve(dir.path(), owner)?);
    open(&mut regular, "read-filter")?.title("loaded visible unmarked")?;
    assert!(clean.host.error().is_none());
    // Give the clean profile time to finish loading its own lists.
    // A late cosmetic change or scriptlet would set another title.
    clean.seen.extend(clean.host.events());
    assert!(
        !clean.seen.iter().any(|e| matches!(e, E::Title { title, .. }
        if title.contains("hidden") || title.ends_with(" marked")))
    );
    drop(isolated.retire());
    other.erase()?;
    Ok(())
}
#[test]
#[ignore = "Requires the offline Ladybird profile helper"]
fn ladybird_permissions() -> Result<()> {
    let site = Site::new(String::new())?;
    let url = format!("{}/permissions", site.origin);
    let mut profile = SiteData::default();
    let host = launch(&mut profile, url.clone(), Size::new(720, 460))?;
    permissions::check(host, &url, false)
}

#[test]
#[ignore = "Requires the offline Ladybird profile helper"]
fn ladybird_ime() -> Result<()> {
    let mut profile = SiteData::default();
    composition::check(|url| {
        Ok(Tab {
            host: launch(&mut profile, url.to_owned(), Size::new(720, 460))?,
            seen: vec![],
        })
    })
}

// Run the same conversion with and without a long list below the form.
// Time a burst through the page's compositionend, including the IPC queue.
#[test]
#[ignore = "Requires the offline Ladybird profile helper"]
fn ladybird_ime_long_document() -> Result<()> {
    let site = Site::new(String::new())?;
    let mut profile = SiteData::default();
    let mut tab = history_page(&mut profile, &format!("{}/ime", site.origin))?;
    tab.title("Preedit")?;
    tab.painted([208, 112, 20, 255])?;
    for (index, rows) in [(1, 0), (2, 4000)] {
        if rows != 0 {
            tab.click(145.);
            tab.title("Rows ready")?;
        }
        tab.click(25.);
        tab.title("First field")?;
        let started = Instant::now();
        for n in 1..=24 {
            let text = "に".repeat(n);
            tab.host.web(A::Compose {
                text,
                start: n as u32,
                end: n as u32,
                initial: n == 1,
            });
        }
        tab.host.web(A::CommitComposition("日本".into()));
        tab.title(&format!("{index}/{index}:日本/"))?;
        let elapsed = started.elapsed();
        ensure!(!tab.seen.contains(&E::InputInterrupted));
        for n in 1..=24 {
            tab.title(&format!("{index}/{}:{}/", index - 1, "に".repeat(n)))?;
        }
        eprintln!(
            "Ladybird IME 24 updates, {rows} rows, {:.2} ms",
            elapsed.as_secs_f64() * 1000.
        );
    }
    Ok(())
}

fn history_page(profile: &mut SiteData, url: &str) -> Result<Tab> {
    Ok(Tab {
        host: launch(profile, url.to_owned(), Size::new(720, 460))?,
        seen: vec![],
    })
}

#[test]
#[ignore = "Requires the offline Ladybird profile helper"]
fn ladybird_viewport_return() -> Result<()> {
    let mut profile = SiteData::default();
    comparison::check_viewport_return(|url| history_page(&mut profile, url))
}

#[test]
#[ignore = "Requires the offline Ladybird profile helper"]
fn ladybird_history_document() -> Result<()> {
    let mut profile = SiteData::default();
    history::check(|url| history_page(&mut profile, url))
}

#[test]
#[ignore = "Requires the offline Ladybird profile helper"]
fn ladybird_history_address_bar() -> Result<()> {
    let mut profile = SiteData::default();
    history::address_bar_history(|url| history_page(&mut profile, url))
}

#[test]
#[ignore = "Requires the offline Ladybird profile helper"]
fn ladybird_history_streaming() -> Result<()> {
    let mut profile = SiteData::default();
    history::while_loading(|url| history_page(&mut profile, url))
}

#[test]
#[ignore = "Requires the offline Ladybird profile helper"]
fn ladybird_history_keeps_load_and_reload_on_the_test_site() -> Result<()> {
    let site = Site::new(String::new())?;
    let at = |path: &str| format!("{}{path}", site.origin);
    let mut profile = SiteData::default();
    let mut tab = history_page(&mut profile, &at("/corner"))?;
    tab.title("Corner")?;
    tab.address(&at("/corner"), true)?;
    for destination in [
        "https://example.test/corner".to_owned(),
        at("/editor"),
        at("/second?other"),
        at("/read-state"),
        at("/private-form"),
        at("/second#x"),
    ] {
        tab.host.web(A::Load(destination));
        tab.wait(|e| *e == E::Refused)?;
    }
    for fresh in [true, false] {
        tab.seen.clear();
        tab.host.web(A::Reload { fresh });
        tab.wait(|event| matches!(event, E::Address {url, share:true, same_document:false} if url == &at("/corner")))?;
        tab.title("Corner")?;
    }

    let mut form = history_page(&mut profile, &at("/editor"))?;
    form.title("Editor")?;
    form.painted([208, 112, 20, 255])?;
    form.click(125.);
    form.address(&at("/private-form"), false)?;
    form.title("Posted")?;
    for action in [A::Load(at("/corner")), A::Reload { fresh: true }] {
        form.host.web(action);
        form.wait(|e| *e == E::Refused)?;
    }
    tab.host.web(A::Load(at("/second")));
    tab.title("Cliffs")?;
    tab.host.web(A::Load(at("/stream-page")));
    tab.title("Streaming")?;
    tab.seen.clear();
    tab.host.web(A::Stop);
    tab.wait(|e| {
        matches!(
            e,
            E::Loading {
                running: false,
                back: true,
                ..
            }
        )
    })?;
    tab.seen.clear();
    tab.host.web(A::Back);
    tab.address(&at("/second"), true)?;
    Ok(())
}

fn expect_panel(tab: &mut Tab, mode: mellow_host::BlockerPanel, on: bool) -> Result<()> {
    tab.wait(|e| matches!(e, E::Protection {panel, enabled, ..} if *panel==mode && *enabled==on))
}

#[test]
#[ignore = "Requires the offline Ladybird profile helper"]
fn ladybird_popup_sees_only_current_profile_tabs() -> Result<()> {
    use mellow_host::BlockerPanel::{Closed, Controls};
    let dir = tempfile::tempdir()?;
    let first = Site::new(String::new())?;
    let second = Site::new(String::new())?;
    let store = || mellow_sites::Store::reserve(dir.path(), mellow_model::Id::new_v4());
    let mut regular = SiteData::saved(store()?);
    let mut isolated = SiteData::restricted(Some(store()?));
    let mut a = history_page(&mut regular, &format!("{}/write-filter", first.origin))?;
    a.title("blocked hidden marked")?;
    let mut b = history_page(&mut regular, &format!("{}/corner", second.origin))?;
    b.title("Corner")?;
    let mut c = history_page(&mut isolated, &format!("{}/read-filter", first.origin))?;
    c.title("loaded visible unmarked")?;
    let inspect = |tab: &mut Tab| -> Result<()> {
        tab.host.web(A::Focus(true));
        for mode in [Controls, Closed] {
            tab.host.web(A::Blocker(mode));
            expect_panel(tab, mode, true)?;
        }
        Ok(())
    };
    inspect(&mut a)?;
    b.host.web(A::Blocker(Controls));
    b.wait(|e| *e == E::Refused)?;
    inspect(&mut c)?;
    inspect(&mut b)?;
    drop(a);
    inspect(&mut b)?;
    drop(regular.retire());
    inspect(&mut c)?;
    Ok(())
}

#[test]
#[ignore = "Requires the offline Ladybird profile helper"]
fn ladybird_toolbar_switch() -> Result<()> {
    use mellow_host::BlockerPanel::{Closed, Controls};
    let dir = tempfile::tempdir()?;
    let site = Site::new(String::new())?;
    let store = mellow_sites::Store::reserve(dir.path(), mellow_model::Id::new_v4())?;
    let mut profile = SiteData::saved(store.clone());
    let mut a = history_page(&mut profile, &format!("{}/write-filter", site.origin))?;
    a.title("blocked hidden marked")?;
    a.host.web(A::Focus(true));
    a.host.web(A::Blocker(Controls));
    expect_panel(&mut a, Controls, true)?;
    a.wait_for_ubo_popup()?;
    a.click_at(594., 85., Button::Left);
    expect_panel(&mut a, Controls, false)?;
    a.host.web(A::Blocker(Closed));
    expect_panel(&mut a, Closed, false)?;
    drop(profile.retire());
    profile = SiteData::saved(store.clone());
    let mut b = history_page(&mut profile, &format!("{}/read-filter", site.origin))?;
    b.title("loaded visible unmarked")?;
    let mut isolated = SiteData::restricted(Some(mellow_sites::Store::reserve(
        dir.path(),
        mellow_model::Id::new_v4(),
    )?));
    let mut c = history_page(&mut isolated, &format!("{}/write-filter", site.origin))?;
    c.title("blocked hidden marked")?;
    let size = Size::new(720, 460).scaled(1.5);
    b.host.send(Input::Resize(size));
    b.host.web(A::Focus(true));
    b.host.web(A::Blocker(Controls));
    expect_panel(&mut b, Controls, false)?;
    // At 150% the disabled switch is a dark gray outline on a light panel.
    // Wait for that shape at the physical coordinates of this logical button.
    b.paint(|frame| {
        size.accepts(frame.size)
            && (70..220)
                .filter(|y| {
                    (820..960).any(|x| {
                        let i = (1080 * y + x) * 4;
                        frame.pixels[i] < 170 && frame.pixels[i + 2] < 150
                    })
                })
                .count()
                > 100
    })?;
    b.click_at(594., 85., Button::Left);
    expect_panel(&mut b, Controls, true)?;
    b.click_at(200., 120., Button::Left);
    expect_panel(&mut b, Closed, true)?;
    b.paint(|frame| size.accepts(frame.size) && frame.pixels[(1080 * 120 + 835) * 4 + 2] > 250)?;
    // Only the second click outside the popup can reach the page.
    b.click_at(200., 120., Button::Left);
    b.title("input 1 1")?;
    drop(profile.retire());
    profile = SiteData::saved(store);
    history_page(&mut profile, &format!("{}/read-filter", site.origin))?
        .title("blocked hidden marked")?;
    Ok(())
}

#[test]
#[ignore = "Requires the offline Ladybird profile helper"]
fn ladybird_picker() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let site = Site::new(String::new())?;
    let store = mellow_sites::Store::reserve(dir.path(), mellow_model::Id::new_v4())?;
    let url = format!("{}/picker", site.origin);
    let mut profile = SiteData::saved(store.clone());
    let host = launch(&mut profile, url.clone(), Size::new(720, 900))?;
    host.web(A::Focus(true));
    apply_picker(Tab { host, seen: vec![] }, &url)?;
    drop(profile.retire());
    profile = SiteData::saved(store);
    history_page(&mut profile, &url)?.title("Target hidden")?;
    Ok(())
}

#[test]
#[ignore = "Requires the offline Ladybird profile helper"]
fn ladybird_dashboard_logger() -> Result<()> {
    exercise_tools(false)
}

#[test]
#[ignore = "Requires the offline Ladybird profile helper"]
fn ladybird_popup_opens_extension_tools() -> Result<()> {
    exercise_tools(true)
}

#[test]
#[ignore = "Requires the offline Ladybird profile helper"]
fn ladybird_dashboard_edits() -> Result<()> {
    use mellow_host::BlockerPanel::*;
    let dir = tempfile::tempdir()?;
    let site = Site::new(String::new())?;
    let store = mellow_sites::Store::reserve(dir.path(), mellow_model::Id::new_v4())?;
    let mut profile = SiteData::saved(store.clone());
    let host = launch(
        &mut profile,
        format!("{}/write-filter", site.origin),
        Size::new(720, 780),
    )?;
    let mut tab = Tab { host, seen: vec![] };
    tab.host.web(A::Focus(true));
    tab.title("blocked hidden marked")?;
    tab.host.web(A::Blocker(Dashboard));
    expect_panel(&mut tab, Dashboard, true)?;
    partitions::edit_rule(&mut tab, true, "127.0.0.1##.lighting-sample")?;
    tab.host.web(A::Blocker(Closed));
    expect_panel(&mut tab, Closed, true)?;
    drop(profile.retire());
    profile = SiteData::saved(store);
    history_page(&mut profile, &format!("{}/read-filter", site.origin))?
        .title("loaded hidden unmarked")?;
    Ok(())
}

fn exercise_tools(popup: bool) -> Result<()> {
    use mellow_host::BlockerPanel::*;
    let dir = tempfile::tempdir()?;
    let site = Site::new(String::new())?;
    let store = mellow_sites::Store::reserve(dir.path(), mellow_model::Id::new_v4())?;
    let mut profile = SiteData::saved(store);
    let url = format!("{}/write-filter", site.origin);
    let host = launch(&mut profile, url.clone(), Size::new(720, 780))?;
    let mut tab = Tab { host, seen: vec![] };
    tab.host.web(A::Focus(true));
    let title = "blocked hidden marked";
    tab.title(title)?;
    tab.seen.clear();
    for (x, panel) in [(696., Dashboard), (645., Logger)] {
        if popup {
            tab.host.web(A::Blocker(Controls));
            expect_panel(&mut tab, Controls, true)?;
            let y = tab.wait_for_ubo_popup()?;
            tab.click_at(x, y, Button::Left);
        } else {
            tab.host.web(A::Blocker(panel));
        }
        expect_panel(&mut tab, panel, true)?;
        // The popup can close before its background task opens the tab.
        tab.seen
            .retain(|e| !matches!(e, E::Protection { panel: Closed, .. }));
        if panel == Logger {
            inspect_logger(&mut tab, title)?;
        }
        tab.host.web(A::Blocker(Closed));
        expect_panel(&mut tab, Closed, true)?;
        tab.painted([0xff; 4])?;
    }
    tab.seen.extend(tab.host.events());
    ensure!(tab.seen.iter().all(|e| match e {
        E::Refused | E::Open { .. } | E::Failure { .. } | E::Edited => false,
        E::Address { url: current, .. } | E::Title { url: current, .. } => current == &url,
        _ => true,
    }));
    Ok(())
}

#[test]
#[ignore = "Requires both offline Ladybird extension builds"]
fn ladybird_extension_upgrade() -> Result<()> {
    use mellow_model::Id;
    use mellow_sites::Store;

    // One network namespace per run. Keep the port so the origin is
    // identical, including for IndexedDB and service worker registration.
    let site = Site::at_port(String::new(), 17682)?;
    let dir = std::path::Path::new("/tmp/extension-upgrade");
    let record = dir.join("profile.json");
    let picker = format!("{}/picker", site.origin);
    let read = format!("{}/read-filter", site.origin);
    let state = format!("{}/read-state", site.origin);
    let stage = env::var("MELLOW_EXTENSION_UPGRADE")?;
    if stage == "prior" {
        let owner = Id::new_v4();
        let store = Store::reserve(dir, owner)?;
        let mut profile = SiteData::saved(store.clone());
        history_page(&mut profile, &format!("{}/write-filter", site.origin))?
            .title("blocked hidden marked")?;
        history_page(&mut profile, &format!("{}/write-saved", site.origin))?
            .title("Ready cookie local page index cache worker")?;
        drop(profile.retire());

        profile = SiteData::saved(store.clone());
        let host = launch(&mut profile, picker.clone(), Size::new(720, 900))?;
        host.web(A::Focus(true));
        apply_picker(Tab { host, seen: vec![] }, &picker)?;
        drop(profile.retire());
        let file = std::fs::File::create_new(record)?;
        serde_json::to_writer(file, &(owner, store.id()))?;
        return Ok(());
    }

    // Only the saved profile and this record cross the upgrade. No
    // dashboard writes after switching to the new package.
    ensure!(stage == "current");
    let (owner, id): (Id, Id) = serde_json::from_slice(&std::fs::read(record)?)?;
    let store = Store::recorded(dir, owner, id)?;
    let mut profile = SiteData::saved(store.clone());
    history_page(&mut profile, &read)?.title("blocked hidden marked")?;
    history_page(&mut profile, &state)?.title("Ready cookie local - index cache worker")?;
    drop(profile.retire());
    profile = SiteData::saved(store);
    history_page(&mut profile, &picker)?.title("Target hidden")?;

    let mut isolated = SiteData::restricted(Some(Store::reserve(dir, Id::new_v4())?));
    history_page(&mut isolated, &read)?.title("loaded visible unmarked")?;
    history_page(&mut isolated, &state)?.title("Ready guest - - - - -")?;
    Ok(())
}

#[path = "ladybird_process.rs"]
mod process;
#[test]
#[ignore = "Requires the offline Ladybird profile helper"]
fn ladybird_sibling_scale() -> Result<()> {
    partitions::sibling_scale(launch)
}

#[test]
#[ignore = "Requires the offline Ladybird profile helper"]
fn ladybird_display_scale() -> Result<()> {
    let a = Site::new(String::new())?;
    let mut profile = SiteData::default();
    let mut tab = Tab {
        host: launch(
            &mut profile,
            format!("{}/screen", a.origin),
            Size::new(720, 460),
        )?,
        seen: vec![],
    };
    let neighbors = [(721, 461, 1.25), (720, 460, 1.25)];
    for (width, height, scale) in [(720, 460, 1.), (810, 500, 1.5)]
        .into_iter()
        .chain(neighbors.into_iter().cycle().take(24))
        // Same physical pixels, different logical viewport.
        .chain([
            (720, 460, 2.),
            (960, 613, 1.5),
            (1440, 920, 1.),
            (720, 460, 1.),
        ])
    {
        let size = Size::new(width, height).scaled(scale);
        tab.host.send(Input::Resize(size));
        let frame = tab.paint(|p| p.pixels.ends_with(&[0xd0, 0x70, 0x14, 0xff]))?;
        ensure!(size.accepts(frame.size));
        tab.click(128.);
        tab.title(&format!("click {scale} {width} {height}"))?;
    }
    Ok(())
}

#[test]
#[ignore = "Requires the offline Ladybird profile helper"]
fn ladybird_ime_change_focus_during_composition() -> Result<()> {
    let mut profile = SiteData::default();
    for candidate in ["now", "otp"] {
        composition::change_focus(
            |url| {
                Ok(Tab {
                    host: launch(&mut profile, url.to_owned(), Size::new(720, 460))?,
                    seen: vec![],
                })
            },
            candidate,
        )?;
    }
    Ok(())
}

#[test]
#[ignore = "Requires the offline Ladybird profile helper"]
fn ladybird_ime_focus_after_update() -> Result<()> {
    let site = Site::new(String::new())?;
    let mut profile = SiteData::default();
    for candidate in ["jump", "return"] {
        let mut tab = history_page(&mut profile, &format!("{}/ime", site.origin))?;
        tab.title("Preedit")?;
        tab.painted([208, 112, 20, 255])?;
        tab.click(25.);
        tab.title("First field")?;
        let preedit = |text: &str, initial| A::Compose {
            text: text.into(),
            initial,
            start: 0,
            end: 0,
        };
        tab.host.web(preedit(candidate, true));
        // A timer moves focus after the composition event. It can even
        // move back to the original input during the same task.
        tab.title("Focus moved")?;
        tab.host.web(preedit("stale", false));
        tab.host.web(A::CommitComposition("late".into()));
        tab.host.web(A::Text("ok".into()));
        tab.title("Next ok")?;
        ensure!(!tab.seen.iter().any(|e| matches!(e, E::Title {title,..}
            if title.contains("stale") || title.contains("late"))));
    }
    Ok(())
}

#[test]
#[ignore = "Requires the offline Ladybird profile helper"]
fn ladybird_ime_burst_composition() -> Result<()> {
    let mut profile = SiteData::default();
    composition::burst(|url| {
        Ok(Tab {
            host: launch(&mut profile, url.to_owned(), Size::new(720, 460))?,
            seen: vec![],
        })
    })
}
#[test]
#[ignore = "Requires the offline Ladybird profile helper"]
fn ladybird_responds_around_a_busy_renderer() -> Result<()> {
    let mut profile = SiteData::default();
    check_pulse(|url| {
        Ok(Tab {
            host: launch(&mut profile, url.to_owned(), Size::new(720, 460))?,
            seen: vec![],
        })
    })
}

#[test]
#[ignore = "Requires the offline Ladybird profile helper"]
fn ladybird_keeps_sibling_views_alive_after_an_unsupported_shortcut() -> Result<()> {
    let site = Site::new(String::new())?;
    let mut profile = SiteData::default();
    let mut open = || -> Result<Tab> {
        let host = launch(
            &mut profile,
            format!("{}/ime", site.origin),
            Size::new(720, 460),
        )?;
        let mut tab = Tab { host, seen: vec![] };
        tab.title("Preedit")?;
        Ok(tab)
    };
    let mut editor = open()?;
    let mut second = open()?;
    let unsupported = |down| A::Key {
        code: 124,
        modifiers: 0,
        text: String::new(),
        down,
    };
    second.host.web(unsupported(false));
    second.host.web(A::Leave);
    second.host.web(A::Mute(true));
    second.host.web(A::Zoom(125));
    for action in [
        unsupported(true),
        A::Click {
            button: Button::Middle,
            down: true,
            count: 1,
            modifiers: 0,
        },
        A::Load(format!("{}/another", site.origin)),
        A::Back,
    ] {
        second.host.web(action);
        second.wait(|e| *e == E::Refused)?;
    }
    second.host.web(A::Zoom(100));
    second.click(25.);
    second.title("First field")?;
    editor.host.web(A::Focus(true));
    editor.click(25.);
    editor.title("First field")?;
    Ok(())
}

#[test]
#[ignore = "Requires the offline Ladybird profile helper"]
fn ladybird_video_fullscreen() -> Result<()> {
    check_fullscreen(launch)
}

#[test]
#[ignore = "Requires the offline Ladybird profile helper"]
fn ladybird_video_playback() -> Result<()> {
    video::playback(launch)
}

#[test]
#[ignore = "Requires the offline Ladybird profile helper"]
fn ladybird_video_embedded_playback() -> Result<()> {
    video::embedded_playback(launch)
}

#[test]
#[ignore = "Requires the offline Ladybird profile helper"]
fn ladybird_character_input_uses_the_printable_value_and_key_position() -> Result<()> {
    let site = Site::new(String::new())?;
    let mut profile = SiteData::default();
    let host = launch(
        &mut profile,
        format!("{}/ime", site.origin),
        Size::new(720, 460),
    )?;
    let mut tab = Tab { host, seen: vec![] };
    tab.title("Preedit")?;
    tab.painted([0xd0, 0x70, 0x14, 0xff])?;
    tab.click(25.);
    tab.title("First field")?;
    for (code, flags, text) in [
        (65, 0, "a"),
        (53, 2, "%"),
        (190, 0, "."),
        (0, 0, "é"),
        (0, 0, "🗾"),
    ] {
        tab.type_key(code, flags, text);
    }
    tab.title("0/0:a%.é🗾/")?;
    tab.type_key(37, 0, "");
    tab.type_key(8, 0, "");
    tab.title("0/0:a%.🗾/")?;
    tab.type_key(9, 0, "");
    tab.type_key(66, 2, "B");
    tab.title("0/0:a%.🗾/B")
}
#[test]
#[ignore = "Requires the offline Ladybird profile helper"]
fn ladybird_filter_list() -> Result<()> {
    filter_list::check(launch)
}

#[test]
#[ignore = "Requires the offline Ladybird profile helper"]
fn ladybird_dynamic_rule() -> Result<()> {
    let source = Site::new(String::new())?;
    let site = Site::new(source.origin.replace("127.0.0.1", "localhost"))?;
    let control = Site::new(source.origin.clone())?;
    let dir = tempfile::tempdir()?;
    let store = || mellow_sites::Store::reserve(dir.path(), mellow_model::Id::new_v4());
    let saved = store()?;
    let open = |owner: &mut SiteData, page: &Site| -> Result<Tab> {
        let host = launch(
            owner,
            format!("{}/dynamic", page.origin),
            Size::new(1152, 1180),
        )?;
        let tab = Tab { host, seen: vec![] };
        tab.host.web(A::Focus(true));
        Ok(tab)
    };
    {
        let mut profile = SiteData::saved(saved.clone());
        let mut tab = open(&mut profile, &site)?;
        tab.title("Badge loaded")?;
        tab.painted([0xd0, 0x70, 0x14, 0xff])?;
        dynamic::set_rule(&mut tab, "127.0.0.1 localhost * block\n")?;
        tab.host.web(A::Reload { fresh: true });
        tab.title("Badge blocked")?;
    }
    open(&mut SiteData::saved(saved.clone()), &site)?.title("Badge blocked")?;
    // The control requests the very same file using a different hostname.
    open(&mut SiteData::saved(saved), &control)?.title("Badge loaded")?;
    open(&mut SiteData::restricted(Some(store()?)), &site)?.title("Badge loaded")?;
    Ok(())
}
