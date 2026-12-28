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
#[ignore = "requires a separate Linux CEF with uBlock Origin"]
fn cold_start() -> Result<()> {
    let mut profile = SiteData::default();
    check_ubo_blocking(|url, size| tab(&mut profile, url, size))
}

#[test]
#[ignore = "requires a separate Linux CEF with uBlock Origin"]
fn navigation_under_the_dashboard() -> Result<()> {
    let mut profile = SiteData::default();
    check_ubo_behind_controls(|url, size| tab(&mut profile, url, size))
}

#[test]
#[ignore = "requires a separate Linux CEF with uBlock Origin"]
fn logger() -> Result<()> {
    let mut profile = SiteData::default();
    check_ubo_logger(|url, size| tab(&mut profile, url, size))
}

#[test]
#[ignore = "requires a separate Linux CEF with uBlock Origin"]
fn picker() -> Result<()> {
    let mut profile = SiteData::default();
    check_ubo_picker(|url, size| tab(&mut profile, url, size))
}

#[test]
#[ignore = "requires a separate Linux CEF with uBlock Origin"]
fn partition() -> Result<()> {
    partitions::exercise(launch)
}

#[test]
#[ignore = "requires a separate Linux CEF with uBlock Origin"]
fn picker_rules_stay_in_one_partition() -> Result<()> {
    partitions::partition_picker(launch)
}

#[test]
#[ignore = "requires a separate Linux CEF with uBlock Origin"]
fn saved_profile() -> Result<()> {
    partitions::saved_profile(launch)
}

#[test]
#[ignore = "requires a separate Linux CEF with uBlock Origin"]
fn saved_filter() -> Result<()> {
    partitions::saved_filter(launch)
}
