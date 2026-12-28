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
fn ladybird_partition() -> Result<()> {
    partitions::exercise(launch)
}

#[test]
#[ignore = "Requires the offline Ladybird profile helper"]
fn ladybird_saved_profile() -> Result<()> {
    partitions::saved_profile(launch)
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
        "http://127.0.0.1:8080@somewhere.invalid/read-state",
    ] {
        assert!(
            profile
                .ladybird_probe("/missing".into(), url.into(), Size::new(720, 460))
                .is_err()
        );
    }
    assert!(!profile.in_use());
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
