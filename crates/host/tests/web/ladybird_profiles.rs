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
