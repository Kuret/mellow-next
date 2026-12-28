//! Local attachment responses exercise the real engines. The recipient
//! never retries a request or sends an engine cookie through the protocol.
use super::*;
use mellow_host::{DownloadCommand as Command, DownloadEvent as Event, DownloadOffer, SiteData};
use std::io::Read;

pub(super) const PAGE: &str = r#"<!doctype html><meta charset="utf-8"><title>Transfers</title>
<style>body{margin:0;background:#1470d0}a,button{box-sizing:border-box;display:block;width:240px;height:50px}form{margin:0}</style>
<a href="/get-ticket">Field notes</a>
<a href="/long-transfer">Long transfer</a>
<a href="/download" download="lake.txt">Export</a>
<form action="/file-ticket" method="post"><button>Post</button></form>
<button onclick="document.title='Interactive'">Press</button>"#;

pub(super) fn offer(tab: &mut Tab) -> Result<DownloadOffer> {
    let found = std::cell::RefCell::new(None);
    tab.wait(|e| {
        if let E::Download(Event::Offer(value)) = e {
            *found.borrow_mut() = Some(value.clone());
            true
        } else {
            false
        }
    })?;
    Ok(found.into_inner().unwrap())
}

pub(super) fn exercise(
    launch: impl Fn(&mut SiteData, String, Size) -> Result<Box<dyn Host>>,
) -> Result<()> {
    let site = Site::new(String::new())?;
    let url = format!("{}/files", site.origin);
    let mut profile = SiteData::default();
    let mut open = || -> Result<Tab> {
        let host = launch(&mut profile, url.clone(), Size::new(720, 460))?;
        let mut tab = Tab { host, seen: vec![] };
        tab.title("Transfers")?;
        tab.address(&url, true)?;
        tab.painted([0xd0, 0x70, 0x14, 0xff])?;
        Ok(tab)
    };

    let mut page = open()?;
    page.click(22.);
    let first = offer(&mut page)?;
    assert_eq!(first.url, format!("{}/file-ticket", site.origin));
    assert_eq!(first.name, "water.txt");
    assert_eq!(first.bytes, Some(31));
    assert!(page.host.take_download(first.id).is_err());
    assert!(page.host.download(Command::Cancel(first.id)));
    assert!(!page.host.download(Command::Accept(first.id)));

    let sibling = open()?;
    page.click(22.);
    let next = offer(&mut page)?;
    assert_ne!(next.id, first.id);
    assert!(!sibling.host.download(Command::Accept(next.id)));
    assert!(!page.host.download(Command::Accept(first.id)));
    assert!(page.host.download(Command::Accept(next.id)));
    page.wait(|e| matches!(e,E::Download(Event::Complete{id,received:31}) if *id==next.id))?;
    assert!(sibling.host.take_download(next.id).is_err());
    let mut file = page.host.take_download(next.id)?;
    assert!(page.host.take_download(next.id).is_err());
    let mut data = String::new();
    file.read_to_string(&mut data)?;
    assert_eq!(data, "ticket from the current session");

    page.click(76.);
    let slow = offer(&mut page)?;
    assert!(page.host.download(Command::Accept(slow.id)));
    page.wait(|e|matches!(e,E::Download(Event::Progress{id,received}) if *id==slow.id && *received>0 && *received<1048576))?;
    assert!(page.host.download(Command::Cancel(slow.id)));
    assert!(page.host.take_download(slow.id).is_err());

    page.click(125.);
    let direct = offer(&mut page)?;
    assert!(page.host.download(Command::Accept(direct.id)));
    page.wait(|e| matches!(e,E::Download(Event::Complete{id,received:4}) if *id==direct.id))?;
    let mut saved = String::new();
    page.host
        .take_download(direct.id)?
        .read_to_string(&mut saved)?;
    assert_eq!(saved, "file");

    page.seen.retain(|e| !matches!(e, E::Refused));
    page.click(176.);
    page.wait(|e| matches!(e, E::Refused))?;
    page.click(221.);
    page.title("Interactive")?;
    page.seen.extend(page.host.events());
    assert!(
        !page.seen.iter().any(|e| matches!(
            e,
            E::Address { .. }
                | E::Open { .. }
                | E::Download(Event::Offer(_) | Event::Complete { .. })
                | E::Failure { .. }
        )),
        "{:?}",
        page.seen
    );
    Ok(())
}

#[test]
#[ignore = "Requires the Chromium helper"]
fn browser_downloads() -> Result<()> {
    let binary = env::var("MELLOW_CEF_OSR")?;
    exercise(|profile, url, size| profile.chromium(binary.clone().into(), url, size, true))
}
#[test]
#[ignore = "Requires a Gecko build with the Mellow chrome module"]
fn gecko_downloads() -> Result<()> {
    let binary = env::var("MELLOW_GECKO")?;
    exercise(|profile, url, size| profile.gecko(binary.clone().into(), url, size))
}
#[test]
#[ignore = "Requires Gecko with the Mellow chrome module"]
fn gecko_saved_downloads() -> Result<()> {
    let binary = env::var("MELLOW_GECKO")?;
    saved(|profile, url, size| profile.gecko(binary.clone().into(), url, size))
}

pub(super) fn saved(
    launch: impl Fn(&mut SiteData, String, Size) -> Result<Box<dyn Host>>,
) -> Result<()> {
    let site = Site::new(String::new())?;
    let saved = tempfile::tempdir()?;
    let store = mellow_sites::Store::reserve(saved.path(), mellow_model::Id::new_v4())?;
    let mut profile = SiteData::saved(store);
    let host = launch(
        &mut profile,
        format!("{}/files", site.origin),
        Size::new(720, 460),
    )?;
    let mut tab = Tab { host, seen: vec![] };
    tab.title("Transfers")?;
    tab.painted([0xd0, 0x70, 0x14, 0xff])?;
    tab.click(22.);
    let ticket = offer(&mut tab)?;
    ensure!(tab.host.download(Command::Accept(ticket.id)));
    tab.wait(|e| matches!(e,E::Download(Event::Complete{id,received:31}) if *id==ticket.id))?;
    let mut data = String::new();
    tab.host
        .take_download(ticket.id)?
        .read_to_string(&mut data)?;
    assert_eq!(data, "ticket from the current session");
    ensure!(
        !saved
            .path()
            .join("sites")
            .read_dir()?
            .flatten()
            .any(|item| item.path().join("transfers").exists())
    );
    Ok(())
}
pub(super) fn restricted(
    launch: impl Fn(&mut SiteData, String, Size) -> Result<Box<dyn Host>>,
) -> Result<()> {
    let a = Site::new(String::new())?;
    let root = format!("{}/files", a.origin);
    let path = tempfile::tempdir()?;
    let store = mellow_sites::Store::reserve(path.path(), mellow_model::Id::new_v4())?;
    let mut profile = SiteData::restricted(Some(store));
    let mut page = Tab {
        host: launch(&mut profile, root.clone(), Size::new(720, 460))?,
        seen: vec![],
    };
    page.title("Transfers")?;
    page.address(&root, true)?;
    page.painted([0xd0, 0x70, 0x14, 0xff])?;
    for y in [22., 125.] {
        page.seen.retain(|e| *e != E::Refused);
        page.click(y);
        page.wait(|e| {
            assert!(!matches!(e, E::Download(_)), "{e:?}");
            *e == E::Refused
        })?;
    }
    page.click(221.);
    page.title("Interactive")?;
    assert!(
        !page
            .seen
            .iter()
            .any(|e| matches!(e, E::Download(_) | E::Address { .. } | E::Open { .. })),
        "{:?}",
        page.seen
    );
    Ok(())
}

#[test]
#[ignore = "Requires the Chromium helper"]
fn browser_protected_downloads() -> Result<()> {
    let binary = env::var("MELLOW_CEF_OSR")?;
    restricted(|profile, url, size| profile.chromium(binary.clone().into(), url, size, true))
}

#[test]
#[ignore = "Requires Gecko with the Mellow chrome module"]
fn gecko_protected_downloads() -> Result<()> {
    let binary = env::var("MELLOW_GECKO")?;
    restricted(|profile, url, size| profile.gecko(binary.clone().into(), url, size))
}
