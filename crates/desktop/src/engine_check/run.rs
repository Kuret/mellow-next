//! Exercise the real page hosts with the same loopback origin on all engines.
//! Wait for the DOM response and actual pixels. Launching a helper alone is
//! insufficient, as is treating a failed write as evidence of isolation.
use super::{Row, State};
use mellow_host::{Button, Host, Input, SiteData, Size, Surface, WebAction, WebEvent};
use mellow_probe::{Counters, Probe};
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
        #[cfg(target_os = "linux")]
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
            #[cfg(target_os = "linux")]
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

    async fn exercise(&mut self) -> Result<()> {
        let mut regular = SiteData::default();
        self.input(&mut regular).await?;
        let mut owners = [regular, SiteData::default(), SiteData::default()];
        for (slot, owner) in owners.iter_mut().enumerate() {
            self.stage(if slot == 0 {
                "site data"
            } else {
                "Space isolation"
            });
            let (id, url) = self.site.storage(slot as u8);
            let host = self.open(owner, url)?;
            let read = || self.site.counters(id);
            visit(&*host, read, Visit::Fresh).await?;
            if slot == 0 {
                self.stage("page reload");
                host.web(WebAction::Reload { fresh: true });
                visit(&*host, read, Visit::Reloaded).await?;
            }
        }
        self.stage("new tabs");
        for (slot, owner) in owners.iter_mut().enumerate() {
            let (id, url) = self.site.storage(slot as u8);
            let host = self.open(owner, url)?;
            visit(&*host, || self.site.counters(id), Visit::Sibling).await?;
        }
        Ok(())
    }
}

#[derive(Clone, Copy)]
enum Visit {
    Fresh,
    Reloaded,
    Sibling,
}

impl Visit {
    fn observed(self, c: Counters) -> Result<bool> {
        let (fresh, restored, reused) = match self {
            Self::Fresh => (1, 0, 0),
            Self::Reloaded => (1, 1, 1),
            Self::Sibling => (0, 1, 0),
        };
        if c.leaks != 0 {
            return Err("data crossed Spaces");
        }
        if c.ready < fresh + restored {
            return Ok(false);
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
        if kind.observed(get().ok_or("test page unavailable")?)? {
            return Ok(());
        }
        if start.elapsed() >= COLD {
            return Err("timed out");
        }
        sleep(POLL).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
