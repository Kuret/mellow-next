//! Exercise the real page hosts with the same loopback origin on all engines.
//! Wait for the DOM response and actual pixels. Launching a helper alone is
//! insufficient, as is treating a failed write as evidence of isolation.
use super::{Row, State, storage::Visit};
use mellow_host::{Button, Host, Input, SiteData, Size, Surface, WebAction, WebEvent};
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
        #[cfg(all(feature = "windows-ladybird", any(windows, target_os = "linux")))]
        ("Ladybird", mellow_host::ladybird_browser_helper()),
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
            #[cfg(all(feature = "windows-ladybird", any(windows, target_os = "linux")))]
            "Ladybird" => owner.ladybird(binary, url, size()),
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

    async fn forms(&mut self, regular: &mut SiteData) -> Result<()> {
        use mellow_probe::FormResult;
        self.stage("form privacy");
        let (id, entry) = self.site.form_page();
        let host = self.open(regular, entry.clone())?;
        // Follow every address the engine would send to the model. A later
        // correction cannot undo a private result that was already published.
        let mut published = entry;
        let mut changed = None;
        // Whether the latest sample showed the second visit without a share.
        let mut unconfirmed = false;
        let deadline = Instant::now() + COLD;
        loop {
            if host.error().is_some() {
                return Err("engine stopped");
            }
            let mut passed = false;
            for event in host.events() {
                let (url, share) = match event {
                    WebEvent::Address { url, share, .. } => (url, share),
                    WebEvent::Failure { .. } | WebEvent::Refused => {
                        return Err("the test page failed to load");
                    }
                    _ => continue,
                };
                if share && published != url {
                    changed = Some(mellow_model::Id::new_v4());
                    published.clone_from(&url);
                }
                let result = self.site.sample_form(id, &url, share, &published, changed);
                unconfirmed = result == FormResult::ForwardUnconfirmed;
                let stage = match result {
                    FormResult::Loading => "form privacy",
                    FormResult::Submitting => "form redirect",
                    FormResult::Reviewing => "receipt address change",
                    FormResult::Following => "link after the receipt",
                    FormResult::History | FormResult::ForwardUnconfirmed => "Back and Forward",
                    FormResult::Passed => {
                        passed = true;
                        continue;
                    }
                    FormResult::SharedResult => {
                        return Err("the engine marked the receipt for sync");
                    }
                    FormResult::Invalid => return Err("unexpected form submission"),
                };
                if self.row.stage != stage {
                    self.stage(stage);
                }
            }
            if passed {
                return Ok(());
            }
            if Instant::now() >= deadline {
                return Err(if unconfirmed {
                    "couldn’t confirm that Forward shared the separate visit"
                } else {
                    "timed out"
                });
            }
            sleep(POLL).await;
        }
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
        // Engines unavailable in protected Spaces still have to keep
        // two passwordless isolated Spaces separate.
        let restrict_last = !matches!(self.row.engine, "Chromium + uBO" | "Ladybird");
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
        self.forms(&mut owners[0]).await?;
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
        // Ladybird keeps IndexedDB in memory whenever its browser runs
        // headless. Check that boundary in both directions. All other
        // engines must restore the database as well as the other values.
        let restart = if self.row.engine == "Ladybird" {
            Visit::ReopenedWithoutIndexedDb
        } else {
            Visit::Reopened
        };
        for (slot, owner) in owners.iter_mut().enumerate() {
            self.storage(owner, slot as u8, restart, false).await?;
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
