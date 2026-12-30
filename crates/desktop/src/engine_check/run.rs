//! Exercise the real page hosts with the same loopback origin on all engines.
//! Wait for the DOM response and actual pixels. Launching a helper alone is
//! insufficient, as is treating a failed write as evidence of isolation.
use super::{Row, State};
use mellow_host::{
    Button, Host, Input, OpeningStatus, SiteData, Size, Surface, WebAction, WebEvent,
};
use mellow_probe::{Counters, Probe};
use mellow_sites::Store;
use std::time::{Duration, Instant};
use tokio::time::sleep;

type Result<T> = std::result::Result<T, &'static str>;
const COLD: Duration = Duration::from_secs(30);
const INPUT: Duration = Duration::from_secs(6);
const POLL: Duration = Duration::from_millis(20);

pub(super) async fn engines(mut send: impl FnMut(Row)) -> State {
    let Ok(site) = Probe::start().await else {
        return State::NoSite;
    };
    let mut found = false;
    for (name, helper) in [
        ("Chromium", mellow_host::cef_helper()),
        ("Gecko", mellow_host::gecko_helper()),
        #[cfg(target_os = "linux")]
        ("WebKit", mellow_host::webkit_helper()),
        #[cfg(any(target_os = "linux", all(windows, feature = "windows-ubo")))]
        ("Chromium + uBO", mellow_host::ubo_helper()),
    ] {
        let Some(binary) = helper else { continue };
        found = true;
        let mut check = Check {
            row: Row {
                engine: name,
                version: String::new(),
                stage: "startup",
                texture: false,
                renderer: None,
                result: None,
            },
            send: &mut send,
            site: &site,
            binary,
        };
        let result = check.exercise().await;
        check.row.result = Some(result);
        (check.send)(check.row);
    }
    if found {
        State::Finished
    } else {
        State::NoEngines
    }
}

struct Check<'a> {
    row: Row,
    site: &'a Probe,
    binary: std::path::PathBuf,
    send: &'a mut dyn FnMut(Row),
}

fn size() -> Size {
    Size::new(720, 460).scaled(1.5)
}

impl Check<'_> {
    fn open(&self, owner: &mut SiteData, url: String) -> Result<Box<dyn Host>> {
        let binary = self.binary.clone();
        match self.row.engine {
            "Chromium" => owner.chromium(binary, url, size(), true),
            "Gecko" => owner.gecko(binary, url, size()),
            #[cfg(target_os = "linux")]
            "WebKit" => owner.webkit(binary, url, size(), true),
            #[cfg(any(target_os = "linux", all(windows, feature = "windows-ubo")))]
            "Chromium + uBO" => owner.chromium_ubo(binary, url, size()),
            _ => return Err("unsupported"),
        }
        .map_err(|_| "couldn’t start")
    }

    fn stage(&mut self, stage: &'static str) {
        self.row.stage = stage;
        (self.send)(self.row.clone());
    }

    async fn observe(
        &mut self,
        host: &dyn Host,
        expected: &str,
        bgra: Option<[u8; 4]>,
        limit: Duration,
    ) -> Result<()> {
        let start = Instant::now();
        let mut titled = false;
        let mut painted = bgra.is_none();
        loop {
            if host.error().is_some() {
                return Err("engine stopped");
            }
            for event in host.events() {
                match event {
                    WebEvent::Version(v) => self.row.set_version(v),
                    WebEvent::Title { title, .. } if title == expected => titled = true,
                    _ => {}
                }
            }
            if !painted
                && let Some(surface) = host.take_surface().filter(|s| size().accepts(s.size()))
            {
                let texture = !matches!(&surface, Surface::Pixels(_));
                let frame = surface.into_frame().map_err(|_| "unreadable frame")?;
                if frame.pixels.get(128..132) == bgra.as_ref().map(|b| b.as_slice()) {
                    painted = true;
                    self.row.texture |= texture;
                }
            }
            if titled && painted {
                return Ok(());
            }
            if start.elapsed() >= limit {
                return Err(if titled { "missing frame" } else { "timed out" });
            }
            sleep(POLL).await;
        }
    }

    async fn input(&mut self, regular: &mut SiteData) -> Result<()> {
        self.stage("page rendering");
        let mut host = self.open(regular, self.site.wheel())?;
        self.observe(&*host, "Trail", Some([0xd0, 0x70, 0x14, 0xff]), COLD)
            .await?;
        self.stage("renderer restrictions");
        let deadline = Instant::now() + Duration::from_secs(3);
        loop {
            if let Some(status) = host.renderer_status() {
                self.row.renderer = Some(status);
                break;
            }
            if Instant::now() >= deadline {
                self.row.renderer = Some(mellow_host::RendererStatus::Unavailable);
                break;
            }
            sleep(POLL).await;
        }
        for (stage, x, dx, dy, title) in [
            ("scroll down", 200., 0., 120., "Down"),
            ("scroll up", 200., 0., -180., "Top"),
            ("nested scroll down", 630., 0., 120., "Nested"),
            ("nested scroll up", 630., 0., -180., "Reset"),
            ("sideways scroll", 630., 120., 0., "Over"),
        ] {
            self.stage(stage);
            // End the document's wheel transaction before crossing into the panel.
            if title == "Nested" {
                sleep(Duration::from_millis(1700)).await;
            }
            host.send(Input::Motion(x, 100.));
            sleep(Duration::from_millis(70)).await;
            host.send(Input::Scroll(dx, dy));
            self.observe(&*host, title, None, INPUT).await?;
        }
        self.stage("click");
        host.web(WebAction::Focus(true));
        host.send(Input::Motion(100., 250.));
        for down in [true, false] {
            host.web(WebAction::Click {
                button: Button::Left,
                down,
                count: 1,
                modifiers: 0,
            });
        }
        self.observe(&*host, "Field", None, INPUT).await?;
        self.stage("typing");
        host.web(WebAction::Text("Café".into()));
        self.observe(&*host, "Typed", Some([0x6c, 0xab, 0x13, 0xff]), INPUT)
            .await
    }

    async fn storage(
        &self,
        owner: &mut SiteData,
        slot: u8,
        expected: Visit,
        reload: bool,
    ) -> Result<()> {
        let (id, url) = self.site.saved_storage(slot);
        let host = self.open(owner, url)?;
        if owner.is_restricted() && (host.can_request_capture() || host.can_inspect()) {
            return Err("Developer Tools or capture were available");
        }
        let read = || self.site.counters(id);
        visit(&*host, read, expected).await?;
        if reload {
            host.web(WebAction::Reload { fresh: true });
            visit(&*host, read, Visit::Reloaded).await?;
        }
        Ok(())
    }

    async fn exercise(&mut self) -> Result<()> {
        // Keep every test generation under a fresh directory, even when
        // exercising the real on-disk store. The caller can cancel at any await.
        let temp = tempfile::Builder::new()
            .prefix("mellow-check-")
            .tempdir()
            .map_err(|_| "couldn’t create a test folder")?;
        let reserve = || {
            Store::reserve(temp.path(), mellow_model::Id::new_v4())
                .map_err(|_| "couldn’t create a test profile")
        };
        let mut stores = [reserve()?, reserve()?, reserve()?];
        // The optional Chromium build is not offered in protected Spaces.
        // For that helper use two distinct passwordless isolated Spaces.
        let restrict_last = self.row.engine != "Chromium + uBO";
        let open_all = |stores: &[Store; 3]| {
            [
                SiteData::saved(stores[0].clone()),
                SiteData::saved(stores[1].clone()),
                if restrict_last {
                    SiteData::restricted(Some(stores[2].clone()))
                } else {
                    SiteData::saved(stores[2].clone())
                },
            ]
        };
        let mut owners = open_all(&stores);
        self.input(&mut owners[0]).await?;
        self.stage("site data and reload");
        self.storage(&mut owners[0], 0, Visit::Fresh, true).await?;
        self.stage("isolated Spaces");
        self.storage(&mut owners[1], 1, Visit::Fresh, false).await?;
        self.storage(&mut owners[2], 2, Visit::Fresh, false).await?;
        self.stage("new tabs");
        for (slot, owner) in owners.iter_mut().enumerate() {
            self.storage(owner, slot as u8, Visit::Sibling, false)
                .await?;
        }
        self.stage("saving profiles");
        drop(owners.each_mut().map(SiteData::retire));
        self.stage("reopening profiles");
        owners = open_all(&stores);
        for (slot, owner) in owners.iter_mut().enumerate() {
            self.storage(owner, slot as u8, Visit::Reopened, false)
                .await?;
        }
        self.stage("clearing an isolated Space");
        drop(owners[1].retire());
        let next = reserve()?;
        stores[1].erase().map_err(|_| "couldn’t clear site data")?;
        stores[1] = next;
        owners[1] = SiteData::saved(stores[1].clone());
        self.storage(&mut owners[1], 1, Visit::Fresh, false).await?;
        self.stage("other Spaces after clearing");
        self.storage(&mut owners[2], 2, Visit::Sibling, false)
            .await?;
        self.storage(&mut owners[0], 0, Visit::Sibling, false)
            .await?;
        self.stage("removing test profiles");
        drop(owners.each_mut().map(SiteData::retire));
        temp.close().map_err(|_| "couldn’t remove the test folder")
    }
}

#[derive(Clone, Copy)]
enum Visit {
    Fresh,
    Reloaded,
    Sibling,
    Reopened,
}

impl Visit {
    /// Report only the last observable step. Never copy page data or
    /// profile paths into a diagnostic that may be shared for support.
    fn timeout(self, c: Counters, opening: Option<OpeningStatus>) -> &'static str {
        let reload = matches!(self, Self::Reloaded);
        if c.page == 0 {
            return match opening {
                Some(OpeningStatus::Queued) => "tab still queued",
                Some(OpeningStatus::WaitingForHelper) => "waiting for the page helper",
                Some(OpeningStatus::Prepared) => "page request still queued",
                Some(OpeningStatus::Dispatched) | None => "no request for the test page",
            };
        }
        if reload && c.page == 1 {
            return "no reload request";
        }
        if c.control == 0 {
            return "no request for the test script";
        }
        let prior = u32::from(reload);
        if c.stored > prior {
            "no response after saving site data"
        } else if c.fresh + c.restored > prior {
            "site data write unconfirmed"
        } else {
            "site data read unconfirmed"
        }
    }

    fn observed(self, c: Counters) -> Result<bool> {
        let (fresh, restored, reused, session) = match self {
            Self::Fresh => (1, 0, 0, 0),
            Self::Reloaded => (1, 1, 1, 1),
            Self::Sibling => (0, 1, 0, 1),
            Self::Reopened => (0, 1, 0, 0),
        };
        if c.leaks != 0 {
            return Err("data crossed Spaces");
        }
        if c.ready < fresh + restored {
            return Ok(false);
        }
        if c.reused_session != session {
            return Err(if session == 0 {
                "session cookie survived"
            } else {
                "missing session cookie"
            });
        }
        if (c.ready, c.stored, c.fresh, c.restored, c.reused_tab)
            != (fresh + restored, fresh + restored, fresh, restored, reused)
        {
            return Err("unexpected site data");
        }
        Ok(true)
    }
}

async fn visit(host: &dyn Host, get: impl Fn() -> Option<Counters>, kind: Visit) -> Result<()> {
    let start = Instant::now();
    loop {
        if host.error().is_some() {
            return Err("engine stopped");
        }
        let counters = get().ok_or("test page unavailable")?;
        if kind.observed(counters)? {
            return Ok(());
        }
        if start.elapsed() >= COLD {
            if host
                .events()
                .iter()
                .any(|e| matches!(e, WebEvent::Failure { .. }))
            {
                return Err("the test page failed to load");
            }
            return Err(kind.timeout(counters, host.opening_status()));
        }
        sleep(POLL).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn report_the_last_storage_step_without_counting_a_prior_visit() {
        let mut c = Counters::default();
        for (opening, reason) in [
            (OpeningStatus::Queued, "tab still queued"),
            (
                OpeningStatus::WaitingForHelper,
                "waiting for the page helper",
            ),
            (OpeningStatus::Prepared, "page request still queued"),
            (OpeningStatus::Dispatched, "no request for the test page"),
        ] {
            assert_eq!(Visit::Reopened.timeout(c, Some(opening)), reason);
        }
        c.page = 1;
        assert_eq!(
            Visit::Sibling.timeout(c, None),
            "no request for the test script"
        );
        c.control = 1;
        assert_eq!(Visit::Fresh.timeout(c, None), "site data read unconfirmed");
        c.fresh = 1;
        assert_eq!(Visit::Fresh.timeout(c, None), "site data write unconfirmed");
        c.stored = 1;
        assert_eq!(
            Visit::Fresh.timeout(c, None),
            "no response after saving site data"
        );
        c.ready = 1;
        assert_eq!(Visit::Reloaded.timeout(c, None), "no reload request");
        c.page = 2;
        assert_eq!(
            Visit::Reloaded.timeout(c, None),
            "site data read unconfirmed"
        );
        c.restored = 1;
        assert_eq!(
            Visit::Reloaded.timeout(c, None),
            "site data write unconfirmed"
        );
        c.stored = 2;
        assert_eq!(
            Visit::Reloaded.timeout(c, None),
            "no response after saving site data"
        );
    }

    #[test]
    fn require_storage_evidence_in_the_right_tab() {
        let mut c = Counters::default();
        assert_eq!(Visit::Fresh.observed(c), Ok(false));
        c.ready = 1;
        c.fresh = 1;
        assert!(Visit::Fresh.observed(c).is_err());
        c.stored = 1;
        assert_eq!(Visit::Fresh.observed(c), Ok(true));
        assert!(Visit::Sibling.observed(c).is_err());
        c.fresh = 0;
        c.restored = 1;
        assert!(Visit::Sibling.observed(c).is_err());
        assert_eq!(Visit::Reopened.observed(c), Ok(true));
        c.reused_session = 1;
        assert!(Visit::Reopened.observed(c).is_err());
        assert_eq!(Visit::Sibling.observed(c), Ok(true));
        c.reused_tab = 1;
        assert!(Visit::Sibling.observed(c).is_err());
        c.ready += 1;
        c.stored += 1;
        c.fresh += 1;
        assert_eq!(Visit::Reloaded.observed(c), Ok(true));
        c.leaks = 1;
        assert_eq!(Visit::Reloaded.observed(c), Err("data crossed Spaces"));
    }
}
