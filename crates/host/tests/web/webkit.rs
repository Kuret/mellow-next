use super::*;
use mellow_host::SiteData;

fn launch(profile: &mut SiteData, url: String, size: Size) -> Result<Box<dyn Host>> {
    let host = profile.webkit(env::var("MELLOW_WEBKIT")?.into(), url, size, true)?;
    assert!(!host.can_request_capture());
    assert_eq!(host.can_inspect(), !profile.is_restricted());
    Ok(host)
}

#[test]
#[ignore = "Requires WebKitGTK and the Mellow helper"]
fn webkit_available() -> Result<()> {
    ensure!(
        mellow_host::webkit_helper().as_deref()
            == Some(std::path::Path::new(&env::var("MELLOW_WEBKIT")?))
    );
    Ok(())
}

#[test]
#[ignore = "Requires WebKitGTK and the Mellow helper"]
fn webkit_partition() -> Result<()> {
    partitions::exercise(launch)
}

#[test]
#[ignore = "Requires WebKitGTK and the Mellow helper"]
fn webkit_stalled_restart_preserves_saved_data() -> Result<()> {
    partitions::stalled_restart(mellow_sites::Engine::WebKit, launch)
}

#[test]
#[ignore = "Requires WebKitGTK and the Mellow helper"]
fn webkit_saved_profile() -> Result<()> {
    partitions::saved_profile(launch)
}

pub(super) const LAST_WRITE: &str = r#"<!doctype html><script>
    const previous = localStorage.getItem('trail') ?? 'empty';
    const step = location.hash.slice(1);
    if (step === 'erase') localStorage.removeItem('trail');
    else if (step !== 'read') localStorage.setItem('trail', step);
    document.title = 'Previous ' + previous;
</script>"#;

#[test]
#[ignore = "Requires WebKitGTK and the Mellow helper"]
fn webkit_last_local_write_survives_shutdown() -> Result<()> {
    let site = Site::new(String::new())?;
    let dir = tempfile::tempdir()?;
    let store = mellow_sites::Store::reserve(dir.path(), mellow_model::Id::new_v4())?;
    for (step, before) in [
        ("lake", "empty"),
        ("hill", "lake"),
        ("erase", "hill"),
        ("read", "empty"),
    ] {
        let mut profile = SiteData::saved(store.clone());
        let host = launch(
            &mut profile,
            format!("{}/last-write#{step}", site.origin),
            Size::new(720, 460),
        )?;
        // Tear down the whole profile immediately after the synchronous
        // change. No further page work should be needed to save it.
        Tab { host, seen: vec![] }.title(&format!("Previous {before}"))?;
    }
    store.erase()?;
    Ok(())
}

#[test]
#[ignore = "Requires WebKitGTK and the Mellow helper"]
fn webkit_page() -> Result<()> {
    let a = Site::new(String::new())?;
    let root = format!("{}/wheel", a.origin);
    let mut profile = SiteData::restricted(None);
    let size = Size::new(720, 460);
    let host = launch(&mut profile, root.clone(), size)?;
    let mut tab = Tab { host, seen: vec![] };
    tab.address(&root, true)?;
    tab.title("Trail")?;
    tab.painted([0xd0, 0x70, 0x14, 0xff])?;
    let id = std::num::NonZeroU32::new(12).unwrap();
    tab.host.pulse(id, true);
    tab.wait(|e| *e == E::Pulse(id))?;
    let url = format!("{}/edit", a.origin);
    tab.host.web(A::Load(url.clone()));
    tab.address(&url, true)?;
    tab.title("Unchanged")?;
    tab.host.web(A::Back);
    tab.title("Trail")?;
    Ok(())
}
#[test]
#[ignore = "Requires WebKitGTK and the Mellow helper"]
fn webkit_ordinary_and_two_isolated_profiles() -> Result<()> {
    partitions::ordinary_and_two_isolated_profiles(launch)
}
#[test]
#[ignore = "Requires WebKitGTK and the Mellow helper"]
fn webkit_fullscreen() -> Result<()> {
    check_fullscreen(launch)
}
#[test]
#[ignore = "Requires WebKitGTK and the Mellow helper"]
fn webkit_wheel() -> Result<()> {
    check_wheel(launch)
}

#[test]
#[ignore = "Requires WebKitGTK and the Mellow helper"]
fn webkit_routes_clicks_to_the_requested_view() -> Result<()> {
    let site = Site::new(String::new())?;
    let mut profile = SiteData::default();
    let mut make = || -> Result<Tab> {
        let host = launch(
            &mut profile,
            format!("{}/edit", site.origin),
            Size::new(720, 460).scaled(1.5),
        )?;
        let mut tab = Tab { host, seen: vec![] };
        tab.title("Unchanged")?;
        tab.painted([208, 112, 20, 255])?;
        assert!(!tab.seen.contains(&E::Edited));
        Ok(tab)
    };
    let mut first = make()?;
    let mut second = make()?;
    first.click(20.);
    first.title("On")?;
    first.wait(|e| *e == E::Edited)?;
    second.click(20.);
    second.title("On")?;
    first.host.freeze(true);
    first.click(20.);
    second.click(20.);
    second.title("Off")?;
    first.host.freeze(false);
    first.click(20.);
    first.title("Off")?;
    Ok(())
}

#[test]
#[ignore = "Requires WebKitGTK and the Mellow helper"]
fn webkit_keeps_keyboard_focus_in_one_view() -> Result<()> {
    let site = Site::new(String::new())?;
    let mut profile = SiteData::default();
    let mut make = || -> Result<Tab> {
        let host = launch(
            &mut profile,
            format!("{}/read-state", site.origin),
            Size::new(720, 460),
        )?;
        let mut tab = Tab { host, seen: vec![] };
        tab.title("Ready guest - - - - -")?;
        tab.painted([208, 112, 20, 255])?;
        Ok(tab)
    };
    let mut first = make()?;
    let mut second = make()?;
    let type_key = |tab: &Tab, code, text: &str| {
        for down in [true, false] {
            tab.host.web(A::Key {
                code,
                modifiers: 0,
                text: text.into(),
                down,
            });
        }
    };
    type_key(&first, 65, "a");
    type_key(&second, 66, "B");
    second.title("Typed B")?;
    type_key(&second, 53, "%");
    second.title("Typed B%")?;
    first.host.web(A::Focus(true));
    type_key(&first, 67, "c");
    first.title("Typed c")?;
    type_key(&first, 69, "é");
    first.title("Typed cé")?;
    first.key(8);
    first.title("Typed c")?;
    Ok(())
}
fn private(url: &str) -> Result<Tab> {
    let host = mellow_host::browse_webkit(
        env::var("MELLOW_WEBKIT")?.into(),
        url.into(),
        Size::new(720, 460),
    )?;
    assert!(!host.can_request_capture());
    assert!(!host.can_inspect());
    Ok(Tab { host, seen: vec![] })
}

#[test]
#[ignore = "Requires WebKitGTK and the Mellow helper"]
fn webkit_viewport_return() -> Result<()> {
    comparison::check_viewport_return(private)
}

#[test]
#[ignore = "Requires WebKitGTK and the Mellow helper"]
fn webkit_accessibility() -> Result<()> {
    accessibility::check(private)
}

#[test]
#[ignore = "Requires WebKitGTK and the Mellow helper"]
fn webkit_accessibility_preserves_the_held_click() -> Result<()> {
    for restore in [false, true] {
        held_click("watch-click", restore, |tab| {
            tab.host.web(A::Accessibility(101));
            tab.wait(|e| {
                matches!(e, E::Accessibility(doc) if doc.generation==101 &&
                doc.nodes.iter().any(|n| n.label=="Full screen"))
            })?;
            tab.host.web(A::Accessibility(0));
            Ok(())
        })?;
    }
    Ok(())
}

#[test]
#[ignore = "Requires WebKitGTK and the Mellow helper"]
fn webkit_accessibility_ignores_retired_controls() -> Result<()> {
    use mellow_surface::{PageNode as N, PageRole as R};
    let site = Site::new(String::new())?;
    let address = format!("{}/read-controls", site.origin);
    let mut tab = private(&address)?;
    tab.title("Routes")?;
    tab.host.web(A::Focus(true));
    tab.host.web(A::Accessibility(52));

    let target = |tab: &mut Tab, label: &str, old: u32| -> Result<u32> {
        let first = std::cell::Cell::new(0);
        tab.wait(|e| {
            let E::Accessibility(tree) = e else {
                return false;
            };
            if tree.nodes.is_empty() {
                return false;
            }
            assert!(
                tree.nodes
                    .iter()
                    .all(|n| !n.label.contains("DoNotReadThis")),
                "{tree:?}"
            );
            let has =
                |role: R, name: &str| tree.nodes.iter().any(|n| n.role == role && n.label == name);
            assert!(has(R::Heading, "Walking trails"), "{tree:?}");
            assert!(has(R::TextField, "Route name"));
            assert!(has(R::Password, "Passphrase"));
            assert!(has(R::TextField, "Safe label"));
            assert!(has(R::TextField, "Closed label"));
            assert!(
                tree.nodes
                    .iter()
                    .any(|n| n.label == "More routes" && n.flags & N::COLLAPSED != 0)
            );
            assert!(has(R::Multiline, "Trail notes"));
            assert!(has(R::Multiline, "Draft"));
            assert!(has(R::ComboBox, "Options"));
            assert!(
                tree.nodes
                    .iter()
                    .any(|n| n.label == "Clear" && n.flags & N::DISABLED != 0 && !n.can_focus())
            );
            if let Some(node) = tree
                .nodes
                .iter()
                .find(|n| n.label == label && n.id != old && n.can_activate())
            {
                first.set(node.id);
                return true;
            }
            false
        })?;
        Ok(first.get())
    };
    let click = |id| A::Assist {
        generation: 52,
        id,
        activate: true,
    };
    let first = target(&mut tab, "Keep route", 0)?;
    tab.key(65);
    tab.title("Renamed")?;
    tab.host.web(click(first));
    let second = target(&mut tab, "Discard route", first)?;
    tab.key(66);
    tab.title("Replaced")?;
    tab.host.web(click(second));
    let third = target(&mut tab, "Discard route", second)?;
    tab.key(67);
    tab.title("Disabled")?;
    tab.host.web(click(third));
    tab.key(68);
    tab.title("Clicks 0")?;

    tab.host.web(A::Load(format!("{}/corner", site.origin)));
    tab.title("Corner")?;
    tab.seen.clear();
    tab.host.web(A::Back);
    tab.address(&address, true)?;
    tab.host.web(A::Reload { fresh: true });
    tab.title("Routes")?;
    let active = target(&mut tab, "Keep route", first)?;
    tab.host.web(click(first));
    tab.key(68);
    tab.title("Clicks 0")?;
    tab.host.web(click(active));
    tab.title("Saved")?;
    tab.key(68);
    tab.title("Clicks 1")
}

#[test]
#[ignore = "Requires WebKitGTK and the Mellow helper"]
fn webkit_preview() -> Result<()> {
    let a = Site::new(String::new())?;
    let read = format!("{}/read-state", a.origin);
    let mut first = private(&format!("{}/write-saved", a.origin))?;
    first.title("Ready cookie local page index cache worker")?;
    let mut other = private(&read)?;
    other.title("Ready guest - - - - -")?;
    drop((first, other));
    let mut fresh = private(&read)?;
    fresh.title("Ready guest - - - - -")?;
    Ok(())
}

#[test]
#[ignore = "Requires WebKitGTK and the Mellow helper"]
fn webkit_history() -> Result<()> {
    history::check(private)
}

#[test]
#[ignore = "Requires WebKitGTK and the Mellow helper"]
fn webkit_bfcache_edited() -> Result<()> {
    history::restored_draft(private)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "Requires WebKitGTK and the Mellow helper"]
async fn webkit_form_check() -> Result<()> {
    history::form_check(private).await
}

#[test]
#[ignore = "Requires WebKitGTK and the Mellow helper"]
fn webkit_post_redirect() -> Result<()> {
    history::post_redirect(private)
}

#[test]
#[ignore = "Requires WebKitGTK and the Mellow helper"]
fn webkit_address_bar_history() -> Result<()> {
    history::address_bar_history(private)
}

#[test]
#[ignore = "Requires WebKitGTK and the Mellow helper"]
fn webkit_history_while_loading() -> Result<()> {
    history::while_loading(private)
}

#[test]
#[ignore = "Requires WebKitGTK and the Mellow helper"]
fn webkit_mute() -> Result<()> {
    partitions::mute(launch)
}

#[test]
#[ignore = "Requires WebKitGTK and the Mellow helper"]
fn webkit_playback() -> Result<()> {
    video::playback(launch)
}

#[test]
#[ignore = "Requires WebKitGTK and the Mellow helper"]
fn webkit_embedded_playback() -> Result<()> {
    video::embedded_playback(launch)
}
#[test]
#[ignore = "Requires WebKitGTK and the Mellow helper"]
fn webkit_find() -> Result<()> {
    check_find(private)
}

#[test]
#[ignore = "Requires WebKitGTK and the Mellow helper"]
fn webkit_find_burst() -> Result<()> {
    check_find_burst(private)
}

#[test]
#[ignore = "Requires WebKitGTK and the Mellow helper"]
fn webkit_links() -> Result<()> {
    check_links(private)
}

#[test]
#[ignore = "Requires WebKitGTK and the Mellow helper"]
fn webkit_permissions() -> Result<()> {
    let site = Site::new(String::new())?;
    let url = format!("{}/permissions", site.origin);
    let mut profile = SiteData::default();
    let host = launch(&mut profile, url.clone(), Size::new(720, 460))?;
    permissions::check(host, &url, false)
}

#[test]
#[ignore = "Requires WebKitGTK and the Mellow helper"]
fn webkit_restrictions() -> Result<()> {
    check_restrictions(private)
}
#[test]
#[ignore = "Requires WebKitGTK and the Mellow helper"]
fn webkit_rapid_input() -> Result<()> {
    input_order::type_between_fields("fields", private)
}

#[test]
#[ignore = "Requires WebKitGTK and the Mellow helper"]
fn webkit_queued_clicks_precede_edits() -> Result<()> {
    input_order::type_between_fields("lagged-fields", private)
}

#[test]
#[ignore = "Requires WebKitGTK and the Mellow helper"]
fn webkit_protection() -> Result<()> {
    let a = Site::new(String::new())?;
    // The pinned list exempts literal loopback from generic cosmetic filters.
    let origin = a.origin.replace("127.0.0.1", "rules.localhost");
    let mut tab = private(&format!("{origin}/protection"))?;
    tab.title("blocked hidden")?;
    tab.seen.clear();
    tab.host.web(A::Shield(false));
    tab.title("allowed visible")?;
    tab.seen.clear();
    tab.host.web(A::Shield(true));
    tab.title("blocked hidden")?;
    let main = format!("{origin}/ads/cbr.js");
    tab.host.web(A::Load(main.clone()));
    tab.address(&main, true)?;
    Ok(())
}

#[test]
#[ignore = "Requires WebKitGTK and the Mellow helper"]
fn webkit_protection_keeps_drafts() -> Result<()> {
    let site = Site::new(String::new())?;
    let mut tab = private(&format!("{}/editor", site.origin))?;
    tab.title("Editor")?;
    tab.painted([208, 112, 20, 255])?;
    tab.click(25.);
    tab.host.web(A::Text("x".into()));
    tab.wait(|e| matches!(e, E::Edited))?;
    tab.title("Draft x")?;
    tab.host.web(A::Shield(false));
    tab.click(75.);
    tab.title("Review x")?;
    tab.click(125.);
    tab.address(&format!("{}/private-form", site.origin), false)?;
    tab.title("Posted")?;
    tab.painted([129, 202, 179, 255])?;
    tab.seen.clear();
    tab.host.web(A::Shield(true));
    tab.click(25.);
    tab.title("Hidden")?;
    ensure!(!tab.seen.iter().any(|e| matches!(
        e,
        E::Address {
            same_document: false,
            ..
        }
    )));
    Ok(())
}
#[test]
#[ignore = "Requires WebKitGTK and the Mellow helper"]
fn webkit_dropdown() -> Result<()> {
    check_dropdown(|url, size| {
        let host = mellow_host::browse_webkit(env::var("MELLOW_WEBKIT")?.into(), url.into(), size)?;
        Ok(Tab { host, seen: vec![] })
    })
}
#[test]
#[ignore = "Requires WebKitGTK and the WebKit helper"]
fn webkit_dropdown_cancel() -> Result<()> {
    let a = Site::new(String::new())?;
    let mut tab = private(&format!("{}/select", a.origin))?;
    tab.title("Pick")?;
    let menu = |frame: &mellow_host::Frame| {
        let at = ((frame.size.width() * 106 + 40) * 4) as usize;
        frame.pixels[at..at + 4] != [0xd0, 0x70, 0x14, 0xff]
    };
    tab.painted([0xd0, 0x70, 0x14, 0xff])?;
    for way in 0..3 {
        tab.click(18.);
        tab.paint(menu)?;
        tab.key(40);
        match way {
            0 => tab.key(27),
            1 => tab.click_at(380., 97., Button::Left),
            _ => tab.host.web(A::Focus(false)),
        }
        tab.paint(|f| !menu(f))?;
        tab.host.web(A::Focus(true));
    }
    tab.click(18.);
    tab.paint(menu)?;
    tab.key(40);
    tab.key(13);
    tab.title("Chosen Guillemot")?;
    tab.paint(|f| !menu(f))?;
    tab.click(286.);
    tab.host.web(A::Text("puffin".into()));
    tab.title("Typed puffin")?;
    ensure!(
        !tab.seen
            .iter()
            .any(|e| matches!(e,E::Title{title,..} if title.starts_with("Chosen ")))
    );
    Ok(())
}
#[test]
#[ignore = "Requires WebKitGTK and the WebKit helper"]
fn webkit_composition() -> Result<()> {
    composition::check(private)
}
#[test]
#[ignore = "Requires WebKitGTK and the Mellow helper"]
fn webkit_downloads() -> Result<()> {
    downloads::exercise(launch)
}

#[test]
#[ignore = "Requires WebKitGTK and the Mellow helper"]
fn webkit_protected_downloads() -> Result<()> {
    downloads::restricted(launch)
}
#[test]
#[ignore = "Requires WebKitGTK and the Mellow helper"]
fn webkit_saved_downloads() -> Result<()> {
    downloads::saved(launch)
}

#[test]
#[ignore = "Requires WebKitGTK and the Mellow helper"]
fn webkit_download_limits() -> Result<()> {
    use mellow_host::{DownloadCommand as Command, DownloadEvent as Event};
    let site = Site::new(String::new())?;
    let mut profile = SiteData::default();
    let mut page = Tab {
        host: launch(
            &mut profile,
            format!("{}/files", site.origin),
            Size::new(720, 460),
        )?,
        seen: vec![],
    };
    page.title("Transfers")?;
    page.painted([0xd0, 0x70, 0x14, 0xff])?;
    page.seen.clear();
    page.host
        .web(A::Load(format!("{}/oversize-file", site.origin)));
    page.wait(|e| *e == E::Refused)?;
    assert!(!page.seen.iter().any(|e| matches!(e, E::Download(_))));
    page.click(22.);
    let ticket = downloads::offer(&mut page)?;
    page.host.freeze(true);
    page.wait(|e| matches!(e,E::Download(Event::Failed{id,..}) if *id==ticket.id))?;
    page.host.freeze(false);
    assert!(!page.host.download(Command::Accept(ticket.id)));
    page.host
        .web(A::Load(format!("{}/incomplete-file", site.origin)));
    let ticket = downloads::offer(&mut page)?;
    assert_eq!(ticket.bytes, Some(262144));
    assert!(page.host.download(Command::Accept(ticket.id)));
    page.wait(|e| matches!(e,E::Download(Event::Failed{id,..}) if *id==ticket.id))?;
    assert!(page.host.take_download(ticket.id).is_err());
    page.host
        .web(A::Load(format!("{}/streamed-file", site.origin)));
    let ticket = downloads::offer(&mut page)?;
    assert_eq!(ticket.bytes, None);
    assert_eq!(ticket.name, "notes.bin");
    assert!(page.host.download(Command::Accept(ticket.id)));
    page.wait(|e| matches!(e,E::Download(Event::Complete{id,received:65536}) if *id==ticket.id))?;
    let file = page.host.take_download(ticket.id)?;
    assert_eq!(file.metadata()?.len(), 65536);
    assert!(!page.seen.iter().any(|e| matches!(
        e,
        E::Download(Event::Complete { .. }) | E::Address { .. } | E::Failure { .. }
    )));
    Ok(())
}

#[test]
#[ignore = "Requires WebKitGTK and the Mellow helper"]
fn webkit_uploads() -> Result<()> {
    uploads::exercise(launch, private)
}

#[test]
#[ignore = "Requires WebKitGTK and the Mellow helper"]
fn webkit_protected_uploads() -> Result<()> {
    uploads::restricted(launch)
}

#[test]
#[ignore = "Requires WebKitGTK and the Mellow helper"]
fn webkit_sibling_scale() -> Result<()> {
    partitions::sibling_scale(launch)
}

#[test]
#[ignore = "Requires WebKitGTK and the Mellow helper"]
fn webkit_rechecks_the_file_input_before_sharing() -> Result<()> {
    let site = Site::new(String::new())?;
    let mut profile = SiteData::default();
    let mut tab = Tab {
        host: launch(
            &mut profile,
            format!("{}/uploads", site.origin),
            Size::new(720, 460),
        )?,
        seen: vec![],
    };
    uploads::late_reply(&mut tab, &site.origin)
}

#[test]
#[ignore = "Requires WebKitGTK and the Mellow helper"]
fn webkit_queued_clicks_inside_a_frame() -> Result<()> {
    input_order::type_between_fields("fields-frame", private)
}

#[test]
#[ignore = "Requires WebKitGTK and the Mellow helper"]
fn webkit_edits_never_overtake_a_pending_press() -> Result<()> {
    let a = Site::new(String::new())?;
    let mut tab = private(&format!("{}/busy-fields", a.origin))?;
    tab.title("Fields")?;
    tab.painted([0xd0, 0x70, 0x14, 0xff])?;
    tab.click(75.);
    tab.host.web(A::Paste("must stay local".into()));
    tab.wait(|e| *e == E::InputInterrupted)?;
    tab.title("Settled")?;
    tab.host.web(A::Text("safe".into()));
    tab.title("/safe")?;
    Ok(())
}

#[test]
#[ignore = "Requires WebKitGTK and the Mellow helper"]
fn webkit_edits_follow_tab_focus() -> Result<()> {
    let a = Site::new(String::new())?;
    let mut tab = private(&format!("{}/key-fields", a.origin))?;
    tab.title("Fields")?;
    tab.painted([0xd0, 0x70, 0x14, 0xff])?;
    tab.click(25.);
    tab.host.web(A::Text("first".into()));
    tab.key(9);
    tab.host.web(A::Paste("second".into()));
    tab.title("first/second")?;
    Ok(())
}
#[test]
#[ignore = "Requires WebKitGTK and the Mellow helper"]
fn webkit_edits_after_a_disabled_field() -> Result<()> {
    let a = Site::new(String::new())?;
    let mut tab = private(&format!("{}/lagged-fields", a.origin))?;
    tab.title("Fields")?;
    tab.painted([0xd0, 0x70, 0x14, 0xff])?;
    tab.click(25.);
    tab.host.web(A::Text("one".into()));
    tab.click(125.);
    tab.click(75.);
    tab.host.web(A::Paste("two".into()));
    tab.title("one/two")?;
    Ok(())
}
#[test]
#[ignore = "Requires WebKitGTK and the Mellow helper"]
fn webkit_queued_clicks_precede_keyboard_input() -> Result<()> {
    let a = Site::new(String::new())?;
    let mut tab = private(&format!("{}/lagged-fields", a.origin))?;
    tab.title("Fields")?;
    tab.painted([0xd0, 0x70, 0x14, 0xff])?;
    tab.click(25.);
    tab.host.web(A::Text("one".into()));
    tab.title("one/")?;
    tab.click(75.);
    for down in [true, false] {
        tab.host.web(A::Key {
            code: 65,
            modifiers: 0,
            text: "a".into(),
            down,
        });
    }
    tab.title("one/a")?;
    Ok(())
}
#[test]
#[ignore = "Requires WebKitGTK and the Mellow helper"]
fn webkit_queued_keys_precede_a_focus_change() -> Result<()> {
    let a = Site::new(String::new())?;
    let mut tab = private(&format!("{}/key-fields", a.origin))?;
    tab.title("Fields")?;
    tab.painted([0xd0, 0x70, 0x14, 0xff])?;
    tab.click(25.);
    tab.host.web(A::Text("one".into()));
    tab.title("one/")?;
    tab.key(65);
    tab.key(66);
    tab.click(75.);
    tab.host.web(A::Paste("two".into()));
    tab.title("oneab/two")?;
    Ok(())
}

#[test]
#[ignore = "Requires WebKitGTK and the Mellow helper"]
fn webkit_queued_keys_precede_an_edit() -> Result<()> {
    let a = Site::new(String::new())?;
    let mut tab = private(&format!("{}/key-fields", a.origin))?;
    tab.title("Fields")?;
    tab.painted([0xd0, 0x70, 0x14, 0xff])?;
    tab.click(25.);
    tab.host.web(A::Text("one".into()));
    tab.title("one/")?;
    tab.key(65);
    tab.key(9);
    tab.host.web(A::Paste("two".into()));
    tab.title("onea/two")?;
    Ok(())
}
#[test]
#[ignore = "Requires WebKitGTK and the Mellow helper"]
fn webkit_cancelled_click_requires_a_new_target() -> Result<()> {
    let a = Site::new(String::new())?;
    let mut tab = private(&format!("{}/slow-keys", a.origin))?;
    tab.title("Fields")?;
    tab.painted([0xd0, 0x70, 0x14, 0xff])?;
    tab.click(25.);
    tab.host.web(A::Text("one".into()));
    tab.title("one/")?;
    tab.key(65);
    tab.click(75.);
    tab.wait(|e| *e == E::InputInterrupted)?;
    tab.title("onea/")?;
    tab.host.web(A::Paste("must stay local".into()));
    tab.key(66);
    tab.click(75.);
    tab.host.web(A::Text("safe".into()));
    tab.title("onea/safe")?;
    Ok(())
}

pub(super) const WATCH_CLICK: &str = r#"<!doctype html><title>Press</title>
<style>body{margin:0;background:#1470d0}button{width:160px;height:60px}</style>
<button id=theater>Full screen</button>
<script>
if (location.pathname === "/watch-load") {
    setTimeout(() => {
        if (window.webkit?.messageHandlers?.page) document.title = "Visible channel";
        else document.title = navigator.userActivation.hasBeenActive ? "Unexpected activation" : "Idle";
    }, 300);
}
theater.onpointerdown = () => {
    document.title = navigator.userActivation.isActive ? "Held" : "No click";
    if (location.pathname === "/watch-history")
        history.pushState(null, "", "/watch-history#movie");
};
theater.onclick = () => {
    if (!navigator.userActivation.isActive) {
        document.title = "Lost activation";
        return;
    }
    theater.requestFullscreen().then(() => document.title = "Playing", () => document.title = "Error");
};
</script>"#;

#[test]
#[ignore = "Requires WebKitGTK and the Mellow helper"]
fn webkit_pulse_preserves_the_held_click() -> Result<()> {
    held_click("watch-click", false, |tab| {
        let id = std::num::NonZeroU32::MIN;
        tab.host.pulse(id, true);
        tab.wait(|e| *e == E::Pulse(id))
    })
}

#[test]
#[ignore = "Requires WebKitGTK and the Mellow helper"]
fn webkit_history_preserves_the_held_click() -> Result<()> {
    held_click("watch-history", false, |_| Ok(()))
}

#[test]
#[ignore = "Requires WebKitGTK and the Mellow helper"]
fn webkit_load_is_not_a_user_gesture() -> Result<()> {
    let a = Site::new(String::new())?;
    let mut tab = private(&format!("{}/watch-load", a.origin))?;
    tab.title("Idle")
}

#[test]
#[ignore = "Requires WebKitGTK and the Mellow helper"]
fn webkit_restored_page_can_report_history() -> Result<()> {
    held_click("watch-history", true, |_| Ok(()))
}

#[test]
#[ignore = "Requires WebKitGTK and the Mellow helper"]
fn webkit_comparison_keeps_the_held_click() -> Result<()> {
    use mellow_host::compare::{Point, Probe, Purpose};
    held_click("watch-click", false, |tab| {
        let id = std::num::NonZeroU32::MIN;
        tab.host.web(A::Compare(Probe {
            id,
            purpose: Purpose::Release,
            at: Point::from_ratio(30. / 720., 30. / 460.).unwrap(),
            frame: vec![],
            reveal: false,
            expected: None,
        }));
        tab.wait(|e| matches!(e, E::Compared(r) if r.id() == id && r.clone().hit().is_ok()))
    })
}

fn held_click(path: &str, restore: bool, test: impl FnOnce(&mut Tab) -> Result<()>) -> Result<()> {
    let a = Site::new(String::new())?;
    let url = format!("{}/{path}", a.origin);
    let mut tab = private(&url)?;
    tab.title("Press")?;
    if restore {
        tab.host.web(A::Load(format!("{}/corner", a.origin)));
        tab.title("Corner")?;
        tab.seen.clear();
        tab.host.web(A::Back);
        tab.address(&url, true)?;
        tab.title("Press")?;
    }
    tab.painted([0xd0, 0x70, 0x14, 0xff])?;
    tab.host.send(Input::Motion(30., 30.));
    let button = |down| A::Click {
        button: Button::Left,
        down,
        count: 1,
        modifiers: 0,
    };
    tab.host.web(button(true));
    tab.title("Held")?;
    if path == "watch-history" {
        tab.address(&format!("{url}#movie"), true)?;
    }
    test(&mut tab)?;
    tab.host.web(button(false));
    tab.title("Playing")?;
    tab.wait(|e| *e == E::Fullscreen(true))?;
    Ok(())
}

#[test]
#[ignore = "Requires WebKitGTK and the Mellow helper"]
fn webkit_pulse_distinguishes_the_document_from_the_helper() -> Result<()> {
    check_pulse(private)
}
#[test]
#[ignore = "Requires WebKitGTK and the Mellow helper"]
fn webkit_focus_during_composition() -> Result<()> {
    composition::change_focus(private, "otp")?;
    // WebKitGTK 2.54.6 can move the *original* marked text along with
    // focus during compositionupdate. The host must still drop "late".
    // Never delete a selection from the new field to mask this.
    let mut tab = composition::move_focus(private, "now")?;
    tab.wait(
        |e| matches!(e,E::Title {title,..} if matches!(title.as_str(), "Next ok" | "Next nowok")),
    )
}
#[test]
#[ignore = "Requires WebKitGTK and the Mellow helper"]
fn webkit_burst_composition() -> Result<()> {
    composition::burst(private)
}

#[test]
#[ignore = "Requires WebKitGTK and the Mellow helper"]
fn webkit_mobile_icon() -> Result<()> {
    let a = Site::new(String::new())?;
    private(&format!("{}/icon-reader", a.origin))?.title("Raster")
}
// Test the comparison's proportional correction in a real WebKit process.
// The separate guide driver must also see every trusted wheel on the list.
pub(super) fn guide_scroll_check() -> Vec<u8> {
    let html = mellow_probe::guide::inline_document().unwrap();
    let script = r#"
        window.addEventListener('error', () => document.title = 'Guide script failed')
        window.addEventListener('load', () => {
            if (document.readyState !== 'complete' || !document.images[0]?.naturalWidth)
                return document.title = 'Missing guide photo'
            const button = document.querySelector('[aria-controls=ridge]')
            button.click()
            if (button.getAttribute('aria-pressed') !== 'true') return document.title = 'Wrong walk'
            const list = document.querySelector('#ridge ol')
            const box = list.getBoundingClientRect()
            const x = Math.round((box.x + 35) / innerWidth * 65535)
            const y = Math.round((box.y + 24) / innerHeight * 65535)
            function align(x, y, purpose, offset) {
                const probe = { id: 1, purpose, at: {x,y}, expected: null }
                const target = mellowTarget(document, probe)?.result?.Ok?.target
                if (!target) return false
                probe.expected = {...target, offset}
                return !!mellowTarget(document, probe)?.result?.Ok
            }
            const drive = offset => align(x, y, 'AlignY', offset)
            // CSSOM rounds the two integer extents separately at fractional scale.
            if (!drive(32767) || list.scrollTop <= 0 ||
                Math.abs(list.scrollTop + list.clientHeight - list.scrollHeight) > 1 || scrollY)
                return document.title = 'List did not scroll down'
            const query = { id: 1, purpose: 'AlignY', at: {x, y}, expected: null }
            const result = mellowTarget(document, query)
            if (result?.result?.Ok?.target?.offset !== 32767)
                return document.title = 'List end did not match'
            if (!drive(0) || list.scrollTop || scrollY)
                return document.title = 'List did not scroll up'
            if (!align(60, 60, 'AlignY', 8000) || !scrollY || list.scrollTop)
                return document.title = 'Page did not scroll'
            // A horizontal scroller inside an independent vertical div.
            const outer = document.createElement('div')
            const inner = document.createElement('div')
            outer.style.cssText = 'position:fixed;left:0;top:0;width:230px;height:110px;overflow:auto;z-index:9999'
            inner.style.cssText = 'width:180px;height:410px;overflow-x:auto;overflow-y:hidden'
            inner.innerHTML = '<div style="width:700px;height:400px"></div>'
            outer.append(inner)
            document.body.append(outer)
            const pageTop = scrollY
            const right = (inner.scrollWidth - inner.clientWidth) / 2
            const down = (outer.scrollHeight - outer.clientHeight) / 2
            if (!align(1400, 1400, 'AlignX', 16384) || Math.abs(inner.scrollLeft - right) > 1 || outer.scrollTop)
                return document.title = 'Wrong horizontal scroller'
            if (!align(1400, 1400, 'AlignY', 16384) || Math.abs(outer.scrollTop - down) > 1 ||
                Math.abs(inner.scrollLeft - right) > 1 || inner.scrollTop || scrollY !== pageTop)
                return document.title = `Wrong vertical scroller ${inner.scrollTop} ${outer.scrollTop} ${scrollY - pageTop}`
            document.title = 'Guide scroll passed'
        })
    "#;
    let target = mellow_host::compare::TARGET_SCRIPT;
    html.replace(
        "</html>",
        &format!("<script>{target}\n{script}</script></html>"),
    )
    .into_bytes()
}

#[test]
#[ignore = "Requires WebKitGTK and the Mellow helper"]
fn webkit_guide_scroll_alignment() -> Result<()> {
    let site = Site::new(String::new())?;
    let url = format!("{}/case/guide", site.origin);
    for scale in [1., 1.25, 2.] {
        let host = mellow_host::browse_webkit(
            env::var("MELLOW_WEBKIT")?.into(),
            url.clone(),
            Size::new(700, 570).scaled(scale),
        )?;
        let mut tab = Tab { host, seen: vec![] };
        tab.address(&url, true)?;
        tab.title("Guide scroll passed")?;
    }
    Ok(())
}

#[test]
#[ignore = "Requires WebKitGTK and the Mellow helper"]
fn webkit_tools() -> Result<()> {
    use mellow_host::{InspectorCommand as I, InspectorEvent as W};
    let site = Site::new(String::new())?;
    let url = format!("{}/tools-focus", site.origin);
    let mut profile = SiteData::default();
    let mut tab = Tab {
        host: profile.webkit(
            env::var("MELLOW_WEBKIT")?.into(),
            url.clone(),
            Size::new(900, 660),
            true,
        )?,
        seen: Vec::new(),
    };
    let base = [0xd0, 0x70, 0x14, 0xff];
    tab.title("Viewport 660")?;
    tab.address(&url, true)?;
    tab.painted(base)?;
    assert!(tab.host.can_inspect());
    let ready = |id| move |ev: &E| matches!(ev, E::Inspector(n, W::Ready) if *n == id);
    let closed = |id| move |ev: &E| matches!(ev, E::Inspector(n, W::Closed) if *n == id);
    for id in 1..=2 {
        assert!(tab.host.inspect(id, I::Open { at: None }));
        tab.wait(ready(id))?;
        tab.wait(|event| {
            matches!(event, E::Title { title, .. }
                if title.starts_with("Viewport ") && title != "Viewport 660")
        })?;
        tab.paint(|f| {
            let at = (220 * 900 + 400) * 4;
            let row = f.pixels.as_chunks::<{ 900 * 4 }>().0;
            let ink = row[350..620]
                .iter()
                .flat_map(|line| line.as_chunks::<4>().0)
                .filter(|px| px[0] < 120 && px[1] < 120 && px[2] < 120)
                .count();
            &f.pixels[at..at + 4] == base.as_slice() && !f.pixels.ends_with(&base) && ink > 450
        })?;
        if id == 1 {
            // The console belongs to a different WebKit view. Keyboard
            // input in it must never reach the page or its focused field.
            tab.click_at(130., 645., Button::Left);
            tab.wait(|e| matches!(e, E::Inspector(1, W::Focused(true))))?;
            tab.type_key(80, 0, "p");
            tab.host.web(A::Paste("never".into()));
            tab.click_at(765., 240., Button::Left);
            tab.wait(|e| matches!(e, E::Inspector(1, W::Focused(false))))?;
            tab.type_key(88, 0, "x");
            tab.title("Page x")?;
            assert!(tab.host.inspect(id, I::Close));
        } else {
            // Closing the previous inspector can't affect this one.
            tab.host.inspect(1, I::Close);
            tab.host.freeze(true);
        }
        tab.wait(closed(id))?;
        tab.host.freeze(false);
        tab.title("Viewport 660")?;
        tab.painted(base)?;
    }
    // A quick double F12 can close the inspector before GTK supplies a
    // widget. The next open must be independent, even when too narrow
    // for WebKit's default attached window.
    assert!(tab.host.inspect(3, I::Open { at: None }));
    assert!(tab.host.inspect(3, I::Close));
    tab.wait(closed(3))?;
    tab.host.send(Input::Resize(Size::new(560, 490)));
    tab.title("Viewport 490")?;
    tab.painted(base)?;
    assert!(tab.host.inspect(4, I::Open { at: None }));
    tab.wait(ready(4))?;
    tab.paint(|f| f.size == Size::new(560, 490) && !f.pixels.ends_with(&base))?;
    tab.host
        .send(Input::Resize(Size::new(560, 490).scaled(1.5)));
    tab.paint(|f| f.size == Size::new(840, 735) && !f.pixels.ends_with(&base))?;
    assert!(tab.host.inspect(4, I::Close));
    tab.wait(closed(4))?;
    tab.painted(base)?;
    assert!(tab.seen.iter().all(|e| match e {
        E::Title { url: u, title } => u == &url && title.starts_with("Viewport "),
        E::Address { .. } | E::Open { .. } | E::Edited => false,
        _ => true,
    }));
    Ok(())
}
