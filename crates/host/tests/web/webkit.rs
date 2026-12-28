use super::*;
use mellow_host::SiteData;

fn launch(profile: &mut SiteData, url: String, size: Size) -> Result<Box<dyn Host>> {
    let host = profile.webkit(env::var("MELLOW_WEBKIT")?.into(), url, size, true)?;
    assert!(!host.can_request_capture());
    assert!(!host.can_inspect());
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
fn webkit_saved_profile() -> Result<()> {
    partitions::saved_profile(launch)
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
    let dir = tempfile::tempdir()?;
    let site = Site::new(String::new())?;
    let reserve = || mellow_sites::Store::reserve(dir.path(), mellow_model::Id::new_v4());
    let ordinary = reserve()?;
    let isolated = reserve()?;
    let protected = reserve()?;
    let mut regular = SiteData::saved(ordinary.clone());
    let mut first = SiteData::restricted(Some(isolated.clone()));
    let mut second = SiteData::restricted(Some(protected.clone()));
    let open = |profile: &mut SiteData, write: bool, expected: &str| -> Result<()> {
        let path = if write { "write-saved" } else { "read-state" };
        let host = launch(
            profile,
            format!("{}/{path}", site.origin),
            Size::new(720, 460),
        )?;
        let mut tab = Tab { host, seen: vec![] };
        tab.title(expected)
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
    first = SiteData::restricted(Some(isolated.clone()));
    second = SiteData::restricted(Some(protected.clone()));
    open(&mut first, false, SIGNED_IN)?;
    open(&mut second, false, SIGNED_IN)?;
    drop(first.retire());
    isolated.erase()?;
    first = SiteData::restricted(Some(reserve()?));
    open(&mut first, false, NEW)?;
    open(&mut second, false, SIGNED_IN)?;
    open(&mut regular, false, SIGNED_IN)?;
    drop((first, second, regular));
    ordinary.erase()?;
    protected.erase()?;
    Ok(())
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
fn webkit_address_bar_history() -> Result<()> {
    history::address_bar_history(private)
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
    let a = Site::new(String::new())?;
    let mut tab = private(&format!("{}/fields", a.origin))?;
    tab.title("Fields")?;
    tab.painted([0xd0, 0x70, 0x14, 0xff])?;
    for _ in 0..5 {
        tab.click(25.);
        tab.host.web(A::Text("á".into()));
        tab.click(75.);
        tab.host.web(A::Paste("雪".into()));
    }
    tab.title("ááááá/雪雪雪雪雪")?;
    Ok(())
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
    tab.title("Pick")?;
    tab.painted([0xd0, 0x70, 0x14, 0xff])?;
    let dir = tempfile::tempdir()?;
    let one = dir.path().join("Düne.txt");
    std::fs::write(&one, "ridge")?;
    let ticket = uploads::ask(&mut tab, 22., &site.origin, false)?;
    let selection = tab
        .host
        .upload_target(ticket.id)
        .unwrap()
        .choose(vec![one.clone()])?
        .prepare()?;
    // A site may replace the field while the user is in the picker.
    tab.click(340.);
    tab.title("Replaced")?;
    assert!(tab.host.answer_upload(ticket.id, Some(selection)));
    uploads::closed(&mut tab, ticket.id, false)?;
    let fresh = uploads::ask(&mut tab, 22., &site.origin, false)?;
    let selection = tab
        .host
        .upload_target(fresh.id)
        .unwrap()
        .choose(vec![one])?
        .prepare()?;
    tab.click(405.);
    tab.title("Next")?;
    uploads::closed(&mut tab, fresh.id, false)?;
    assert!(!tab.host.answer_upload(fresh.id, Some(selection)));
    assert!(
        !tab.seen
            .iter()
            .any(|e| matches!(e, E::Edited | E::Upload(_)))
    );
    Ok(())
}
