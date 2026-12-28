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
