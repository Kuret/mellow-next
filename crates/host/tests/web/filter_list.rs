//! Exercise the real Dashboard against a disposable loopback subscription.
//! Each revision blocks exactly one of two otherwise identical script URLs.
use super::*;
use mellow_host::{BlockerPanel::*, Frame, SiteData};

#[cfg(feature = "extension-tests")]
#[test]
#[ignore = "requires Gecko plus the pinned extension"]
fn gecko_filter_list() -> Result<()> {
    check(|profile, url, size| profile.gecko(env::var("MELLOW_GECKO")?.into(), url, size))
}

fn request(list: &mut test_origin::Origin) -> Result<test_origin::Request> {
    let start = Instant::now();
    loop {
        if let Some(request) = list.poll()? {
            ensure!(request.path.split('?').next() == Some("/rules.txt"));
            return Ok(request);
        }
        ensure!(
            start.elapsed() < Duration::from_secs(8),
            "The extension did not request the filter list."
        );
        thread::sleep(Duration::from_millis(5));
    }
}

fn serve(list: &mut test_origin::Origin, title: &str, source: &Site) -> Result<()> {
    let rule = format!(
        "! Title: {title}\n! Expires: 1 day\n|{}/badge.js|$script\n",
        source.origin
    );
    request(list)?.serve("text/plain", &rule)?;
    Ok(())
}

// The pinned English light theme at 100%, as in the firewall check.
// A successful refresh renames the list. Its green clock moves right.
fn pixel(frame: &Frame, x: usize, y: usize) -> [u8; 3] {
    let i = (y * 1152 + x) * 4;
    [frame.pixels[i + 2], frame.pixels[i + 1], frame.pixels[i]]
}

fn blue(frame: &Frame, x: usize, y: usize) -> bool {
    let [red, _, blue] = pixel(frame, x, y);
    red < 65 && blue > 150
}

fn clock(frame: &Frame, x: usize) -> bool {
    blue(frame, 28, 961)
        && (957..972).any(|y| {
            (x - 7..=x + 7).any(|x| {
                let [red, green, blue] = pixel(frame, x, y);
                red < 60 && green > 135 && blue > 105 && green > blue
            })
        })
}

// Opening Filter lists starts an automatic update when lists are stale.
// The page replaces the Import editor when the cycle ends. Wait until
// the Update button and the first status icon have stopped spinning.
fn wait_for_lists(tab: &mut Tab) -> Result<()> {
    let start = Instant::now();
    let mut previous = Vec::new();
    let mut changed = start;
    loop {
        if let Some(frame) = tab.host.take_frame() {
            let mut glyphs = Vec::new();
            for (x, y) in [(176, 70), (218, 365)] {
                for row in y - 11..y + 11 {
                    let i = (row * 1152 + x - 11) * 4;
                    glyphs.extend_from_slice(&frame.pixels[i..i + 88]);
                }
            }
            if previous != glyphs {
                changed = Instant::now();
                previous = glyphs;
            }
        }
        if changed.elapsed() > Duration::from_millis(450) {
            return Ok(());
        }
        ensure!(start.elapsed() < Duration::from_secs(8));
        thread::sleep(Duration::from_millis(18));
    }
}

fn dashboard(tab: &mut Tab) -> Result<()> {
    tab.host.web(A::Blocker(Dashboard));
    tab.wait(|e| {
        matches!(
            e,
            E::Protection {
                panel: Dashboard,
                ..
            }
        )
    })
}

fn reload(tab: &mut Tab, expected: &str) -> Result<()> {
    tab.host.web(A::Blocker(Closed));
    tab.painted([0xd0, 0x70, 0x14, 0xff])?;
    tab.host.web(A::Reload { fresh: true });
    tab.title(expected)
}

pub(super) fn check(
    launch: impl Fn(&mut SiteData, String, Size) -> Result<Box<dyn Host>>,
) -> Result<()> {
    let first = Site::new(String::new())?;
    let second = Site::new(String::new())?;
    let a = Site::new(first.origin.clone())?;
    let b = Site::new(second.origin.clone())?;
    let mut list = test_origin::Origin::new()?;
    let url = format!("http://127.0.0.1:{}/rules.txt", list.port()?);
    let dir = tempfile::tempdir()?;
    let reserve = || mellow_sites::Store::reserve(dir.path(), mellow_model::Id::new_v4());
    let store = reserve()?;
    let open = |owner: &mut SiteData, site: &Site| -> Result<Tab> {
        let host = launch(
            owner,
            format!("{}/dynamic", site.origin),
            Size::new(1152, 1360),
        )?;
        let tab = Tab { host, seen: vec![] };
        tab.host.web(A::Focus(true));
        Ok(tab)
    };
    {
        let mut profile = SiteData::saved(store.clone());
        let mut tab = open(&mut profile, &a)?;
        tab.title("Badge loaded")?;
        tab.painted([0xd0, 0x70, 0x14, 0xff])?;
        dashboard(&mut tab)?;
        tab.paint(|f| blue(f, 42, 35) && pixel(f, 14, 839)[0] < 145 && pixel(f, 17, 839)[0] > 190)?;
        tab.click_at(164., 20., Button::Left); // Filter lists
        tab.paint(|f| blue(f, 176, 35) && (927..939).any(|y| pixel(f, 12, y)[0] < 150))?;
        wait_for_lists(&mut tab)?;
        tab.click_at(56., 933., Button::Left); // Import
        tab.paint(|f| blue(f, 176, 35) && pixel(f, 120, 992) == [255; 3])?;
        tab.click_at(109., 974., Button::Left);
        tab.host.web(A::Text(url));
        tab.paint(|f| blue(f, 42, 82))?;
        tab.click_at(66., 68., Button::Left); // Apply changes
        serve(&mut list, "Mellow", &first)?;
        tab.paint(|f| clock(f, 174))?;
        reload(&mut tab, "Badge blocked")?;

        dashboard(&mut tab)?;
        tab.paint(|f| clock(f, 174))?;
        wait_for_lists(&mut tab)?;
        tab.click_at(174., 964., Button::Left); // Update only this list
        let mut mirror = test_origin::Origin::new()?;
        request(&mut list)?.redirect(mirror.port()?)?;
        serve(&mut mirror, "Mellow Updated", &second)?;
        tab.paint(|f| clock(f, 235))?;
        reload(&mut tab, "Badge loaded")?;
    }
    drop(list);
    // No origin remains to serve the rules on restart.
    open(&mut SiteData::saved(store.clone()), &b)?.title("Badge blocked")?;
    open(&mut SiteData::saved(reserve()?), &b)?.title("Badge loaded")?;
    store.erase()?;
    Ok(())
}
