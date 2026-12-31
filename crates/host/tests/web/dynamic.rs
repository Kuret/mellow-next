//! Exercise the real Dashboard in disposable profiles. Change a firewall
//! rule through the UI without injecting scripts or rewriting uBO storage.
use super::*;
#[cfg(feature = "extension-tests")]
use mellow_host::SiteData;
use mellow_host::{BlockerPanel::*, Frame};

#[cfg(feature = "extension-tests")]
#[test]
#[ignore = "requires Gecko plus the pinned extension"]
fn gecko_dynamic_rule() -> Result<()> {
    check(|profile, url, size| profile.gecko(env::var("MELLOW_GECKO")?.into(), url, size))
}

#[cfg(feature = "extension-tests")]
pub(super) fn check(
    launch: impl Fn(&mut SiteData, String, Size) -> Result<Box<dyn Host>>,
) -> Result<()> {
    let source = Site::new(String::new())?;
    let site = Site::new(source.origin.replace("127.0.0.1", "assets.localhost"))?;
    let url = format!(
        "{}/dynamic",
        site.origin.replace("127.0.0.1", "rules.localhost")
    );
    let open = |owner: &mut SiteData| -> Result<Tab> {
        let host = launch(owner, url.clone(), Size::new(1152, 1180))?;
        Ok(Tab { host, seen: vec![] })
    };
    let dir = tempfile::tempdir()?;
    let store = mellow_sites::Store::reserve(dir.path(), mellow_model::Id::new_v4())?;
    {
        let mut profile = SiteData::saved(store.clone());
        let mut other = SiteData::default();
        let mut tab = open(&mut profile)?;
        tab.title("Badge loaded")?;
        tab.painted([0xd0, 0x70, 0x14, 0xff])?;
        let mut separate = open(&mut other)?;
        separate.title("Badge loaded")?;
        set_rule(&mut tab, "rules.localhost assets.localhost * block\n")?;
        tab.host.web(A::Reload { fresh: true });
        tab.title("Badge blocked")?;
        // Same destination, different site. A global block must fail.
        tab.host
            .web(A::Load(url.replace("rules.localhost", "other.localhost")));
        tab.title("Badge loaded")?;
        open(&mut profile)?.title("Badge blocked")?;
        separate.host.web(A::Reload { fresh: true });
        separate.title("Badge loaded")?;
    }
    {
        let mut restarted = SiteData::saved(store.clone());
        open(&mut restarted)?.title("Badge blocked")?;
    }
    store.erase()?;
    Ok(())
}

pub(super) fn set_rule(tab: &mut Tab, rule: &str) -> Result<()> {
    // The pinned extension's English light theme at 100%. Wait for
    // Settings, the checkbox and each editor action to finish painting.
    let red = |frame: &Frame, x: usize, y: usize| frame.pixels[(y * 1152 + x) * 4 + 2];
    let blue = |frame: &Frame, x: usize, y: usize| {
        let i = (y * 1152 + x) * 4;
        frame.pixels[i] > 150 && frame.pixels[i + 2] < 65
    };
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
    // The white tick can cross any given pixel on different platforms.
    // Check the fill of the entire checkbox, clear of the label and icon.
    let checked = |f: &Frame, top: usize| {
        (top..top + 18)
            .flat_map(|y| (14..30).map(move |x| (x, y)))
            .filter(|&(x, y)| blue(f, x, y))
            .count()
            > 100
    };
    // The first paint has only empty checkboxes. uBO fills the defaults
    // and installs its change listeners together in onUserSettingsReceived.
    tab.paint(|f| {
        blue(f, 42, 35) && checked(f, 55) && red(f, 14, 839) < 145 && red(f, 17, 839) > 190
    })?;
    tab.click_at(93., 839., Button::Left); // I am an advanced user
    tab.paint(|f| checked(f, 829))?;
    tab.click_at(365., 20., Button::Left); // My rules
    tab.paint(|f| blue(f, 354, 35) && (217..226).any(|y| (615..900).any(|x| red(f, x, y) < 90)))?;
    tab.click_at(809., 222., Button::Left);
    tab.key(36); // Home in the temporary rules editor
    tab.host.web(A::Text(rule.into()));
    tab.paint(|f| blue(f, 996, 128))?;
    tab.click_at(990., 139., Button::Left); // Save
    let commit_enabled = |f: &Frame| (704..736).any(|x| red(f, x, 139) < 80);
    tab.paint(|f| !blue(f, 996, 128) && commit_enabled(f))?;
    tab.click_at(734., 139., Button::Left); // Commit
    // The new red "block" token must also reach the permanent column.
    tab.paint(|f| {
        blue(f, 354, 35)
            && !commit_enabled(f)
            && (210..390).any(|y| {
                (30..490).any(|x| {
                    let i = (y * 1152 + x) * 4;
                    f.pixels[i + 2] > 180 && f.pixels[i + 1] < 110 && f.pixels[i] < 90
                })
            })
    })?;
    tab.host.web(A::Blocker(Closed));
    tab.painted([0xd0, 0x70, 0x14, 0xff])?;
    Ok(())
}
