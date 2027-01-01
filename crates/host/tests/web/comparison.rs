//! Linked panes share the profile and the process of the tabs in a Space.
//! One pane leads. The others look for the same control and follow.
use super::*;
use anyhow::Context;
use mellow_host::{ComparisonPort, SiteData, Step, compare::*};

const SIZE: (f64, f64) = (720., 460.);

/// The panes of one comparison, driven the way the desktop shell does. They
/// mirror clicks and typing, unless a test asks for the other mode.
pub(super) struct Group {
    // Keeps the engines running.
    _data: SiteData,
    pub tabs: Vec<Tab>,
    engines: Vec<&'static str>,
    ports: Vec<ComparisonPort>,
    places: Vec<Place>,
    loads: Vec<usize>,
    /// This document has shown something.
    painted: Vec<bool>,
    /// Input that a helper held back.
    dropped: Vec<usize>,
    pub replay: Replay,
    follow: Follow,
    strokes: Vec<(A, A)>,
    start: Instant,
}

pub(super) fn engines() -> Vec<&'static str> {
    let mut names = vec!["Chromium", "Gecko"];
    if cfg!(all(
        feature = "windows-ladybird",
        any(windows, target_os = "linux")
    )) && env::var_os("MELLOW_LADYBIRD_BROWSER").is_some()
    {
        names.push("Ladybird");
    }
    names
}

impl Group {
    pub fn new(url: &str) -> Result<Self> {
        Self::with(SiteData::default(), url, engines())
    }

    /// The two engines with fixtures that lay out differently in each.
    pub fn pair(url: &str) -> Result<Self> {
        let mut pair = Self::with(SiteData::default(), url, vec!["Chromium", "Gecko"])?;
        pair.ready()?;
        Ok(pair)
    }

    pub fn with(mut data: SiteData, url: &str, engines: Vec<&'static str>) -> Result<Self> {
        let mut tabs = Vec::new();
        for engine in &engines {
            let host = data.compare(engine, url.into(), Size::new(720, 460))?;
            assert!(!host.can_inspect() && !host.can_request_capture());
            host.web(A::Focus(true));
            tabs.push(Tab::new(host));
        }
        let count = tabs.len();
        let mut replay = Replay::new(count, 0).unwrap();
        if engines.contains(&"Ladybird") {
            replay.keep_keys();
        }
        assert_eq!(replay.mode(), Mode::Follow);
        replay.set_mode(Mode::Mirror);
        let mut follow = Follow::new(count, 0);
        follow.set_mode(Mode::Mirror);
        Ok(Self {
            _data: data,
            tabs,
            engines,
            ports: (0..count).map(|_| ComparisonPort::default()).collect(),
            places: vec![Place::default(); count],
            loads: vec![0; count],
            painted: vec![false; count],
            dropped: vec![0; count],
            replay,
            follow,
            strokes: Vec::new(),
            start: Instant::now(),
        })
    }

    /// What a comparison does until the user asks for more.
    pub fn following(mut self) -> Self {
        self.follow.set_mode(Mode::Follow);
        let commands = self.replay.set_mode(Mode::Follow);
        self.apply(commands);
        self
    }

    fn now(&self) -> u64 {
        self.start.elapsed().as_millis() as u64
    }

    fn apply(&mut self, commands: Vec<Instruction>) {
        for Instruction {
            pane,
            command,
            answer,
            ..
        } in commands
        {
            if let Command::Deliver(Gesture {
                action: Action::Typed(typed),
                ..
            }) = command
            {
                let (lead, other) = &self.strokes[typed.ticket as usize];
                let action = if pane == self.replay.leader() {
                    lead
                } else {
                    other
                };
                let host = &self.tabs[pane].host;
                match answer {
                    None => host.web(action.clone()),
                    Some(answer) => host.bound(answer, vec![Step::Act(action.clone())]),
                }
                continue;
            }
            let size = Size::new(720, 460);
            self.ports[pane].send(&mut *self.tabs[pane].host, size, command, answer);
        }
    }

    pub fn pump(&mut self) -> Result<()> {
        let now = self.now();
        for i in 0..self.tabs.len() {
            if let Some(reason) = self.tabs[i].host.error() {
                bail!("{} stopped: {reason}", self.engines[i]);
            }
            for event in self.tabs[i].events() {
                match &event {
                    E::Compared(reply) => {
                        if reply.id() == std::num::NonZeroU32::MAX {
                            self.tabs[i].seen.push(event);
                            continue;
                        }
                        let commands = self.replay.answer(now, i, reply.clone());
                        self.apply(commands);
                        continue;
                    }
                    E::Dropped(answer) => {
                        self.dropped[i] += 1;
                        let commands = self.replay.dropped(now, i, *answer);
                        self.apply(commands);
                    }
                    E::Address {
                        url,
                        share,
                        same_document,
                    } => {
                        self.follow.address(now, i, url, *share, *same_document);
                        if !same_document {
                            self.loads[i] += 1;
                            self.painted[i] = false;
                            self.ports[i].reset();
                            let commands = self.replay.invalidate(i, Reason::Page);
                            self.apply(commands);
                        }
                    }
                    E::Loading { running, .. } => self.follow.loading(i, *running),
                    _ => {}
                }
                self.tabs[i].seen.push(event);
            }
        }
        for i in 0..self.tabs.len() {
            self.places[i] = Place {
                origin: self.follow.origin(i),
                address: self.follow.place(i),
                document: self.follow.document(i),
                ready: true,
            };
            self.replay.place(i, self.places[i]);
        }
        for visit in self.follow.tick(now) {
            self.tabs[visit.pane].host.web(A::Load(visit.url));
        }
        let commands = self.replay.tick(now);
        self.apply(commands);
        Ok(())
    }

    #[track_caller]
    pub fn until(&mut self, what: &str, done: impl Fn(&mut Self) -> bool) -> Result<()> {
        let mut start = Instant::now();
        let mut preparing = self.tabs.iter().any(|tab| tab.preparing.is_some());
        let starting = !preparing && cfg!(windows) && self.loads.contains(&0);
        loop {
            self.pump()?;
            let first = self.tabs.iter().filter_map(|tab| tab.preparing).min();
            if preparing && first.is_none() {
                start = Instant::now();
                preparing = false;
            }
            if done(self) {
                return Ok(());
            }
            ensure!(
                first.map_or_else(
                    || start.elapsed() < Duration::from_secs(if starting { 21 } else { 9 }),
                    |launch| launch.elapsed() < Duration::from_secs(60),
                ),
                "{what} at {}. {}",
                std::panic::Location::caller(),
                self.describe()
            );
            thread::sleep(Duration::from_millis(4));
        }
    }

    fn describe(&self) -> String {
        let panes = self
            .tabs
            .iter()
            .enumerate()
            .map(|(i, tab)| {
                let titles = tab.seen.iter().filter_map(|e| match e {
                    E::Title { title, .. } => Some(title.as_str()),
                    E::Address { url, .. } => Some(url.as_str()),
                    _ => None,
                });
                format!(
                    "{} {:?}: {}",
                    self.engines[i],
                    self.replay.link(i),
                    titles.collect::<Vec<_>>().join(" | ")
                )
            })
            .collect::<Vec<_>>();
        format!("{:?}. {}", self.replay.stopped(), panes.join("; "))
    }

    /// Every pane reports this title once more.
    #[track_caller]
    pub fn title(&mut self, value: &str) -> Result<()> {
        for i in 0..self.tabs.len() {
            self.title_in(i, value)?;
        }
        Ok(())
    }

    #[track_caller]
    pub fn title_in(&mut self, pane: usize, value: &str) -> Result<()> {
        self.until(&format!("No title {value} in pane {pane}"), |group| {
            let seen = &mut group.tabs[pane].seen;
            let found = seen
                .iter()
                .position(|e| matches!(e, E::Title { title, .. } if title == value));
            found.map(|i| seen.drain(..=i)).is_some()
        })
    }

    #[track_caller]
    pub fn same_address(&mut self, url: &str) -> Result<()> {
        self.until("Different addresses", |group| {
            (0..group.tabs.len()).all(|i| group.follow.course(i) == Course::Same)
                && group.follow.joining().as_deref() == url.split('#').next()
        })
    }

    #[track_caller]
    fn settle(&mut self) -> Result<()> {
        self.until("Input did not settle", |group| {
            group.replay.settled() || group.replay.stopped().is_some()
        })
    }

    /// A first frame and an answer from every page.
    #[track_caller]
    pub fn ready(&mut self) -> Result<()> {
        self.until("No page", |group| group.loads.iter().all(|n| *n > 0))?;
        // Several engines start at once, and the machine may be busy.
        for (i, tab) in self.tabs.iter().enumerate() {
            // A page where nothing moves paints once.
            if std::mem::replace(&mut self.painted[i], true) {
                continue;
            }
            let start = Instant::now();
            while tab.host.take_frame().is_none() {
                ensure!(
                    start.elapsed() < Duration::from_secs(15),
                    "{} shows nothing",
                    self.engines[i]
                );
                thread::sleep(Duration::from_millis(8));
            }
        }
        Ok(())
    }

    fn input(&mut self, x: f64, y: f64, action: Action) {
        let at = Point::from_ratio(x, y).unwrap();
        let now = self.now();
        let commands = self
            .replay
            .input(now, self.replay.leader(), Gesture { at, action });
        if self.replay.consented() {
            self.follow.together(now);
        }
        self.apply(commands);
    }

    fn send(&mut self, x: f64, y: f64, action: Action) -> Result<()> {
        self.input(x, y, action);
        self.pump()
    }

    /// Back or Forward, which every pane does for itself.
    fn travel(&mut self, forward: bool) -> Result<()> {
        self.ready()?;
        self.follow.together(self.now());
        for tab in &mut self.tabs {
            tab.seen.clear();
            tab.host.web(if forward { A::Forward } else { A::Back });
        }
        self.pump()
    }

    /// One part of a gesture, in fractions of the page.
    pub fn step(&mut self, x: f64, y: f64, action: Action) -> Result<()> {
        self.send(x, y, action)
    }

    /// A click as a hand makes it, in page pixels.
    pub fn click(&mut self, x: f64, y: f64) -> Result<()> {
        self.ready()?;
        self.tap(x / SIZE.0, y / SIZE.1)
    }

    fn tap(&mut self, x: f64, y: f64) -> Result<()> {
        self.follow.acted(self.now());
        self.send(x, y, Action::Motion)?;
        self.send(x, y, Action::Press)?;
        self.rest(40)?;
        self.send(x, y, Action::Release)
    }

    pub fn rest(&mut self, ms: u64) -> Result<()> {
        let start = Instant::now();
        while start.elapsed() < Duration::from_millis(ms) {
            self.pump()?;
            thread::sleep(Duration::from_millis(4));
        }
        Ok(())
    }

    pub fn reload(&mut self) {
        for tab in &mut self.tabs {
            tab.seen.clear();
            tab.host.web(A::Reload { fresh: false });
        }
    }

    pub fn stroke(&mut self, action: A) -> Result<()> {
        let (code, down) = match &action {
            A::Key { code, down, .. } => (*code, *down),
            _ => (0, true),
        };
        let typed = Typed {
            ticket: self.strokes.len() as u32,
            submits: code == 13 && down,
            presses: matches!(code, 13 | 32),
            down,
            text: down
                && match &action {
                    A::Key { text, code, .. } => !text.is_empty() && *code != 13,
                    _ => true,
                },
            moves: matches!(code, 9 | 27 | 32..=40),
            local: false,
        };
        self.follow.acted(self.now());
        self.strokes.push((action.clone(), action));
        self.send(0., 0., Action::Typed(typed))
    }

    pub fn key(&mut self, code: u16, text: &str) -> Result<()> {
        for down in [true, false] {
            self.stroke(A::Key {
                code,
                modifiers: 0,
                text: if down { text.into() } else { String::new() },
                down,
            })?;
        }
        Ok(())
    }

    pub fn write(&mut self, text: &str) -> Result<()> {
        for c in text.chars() {
            let code = if c == ' ' {
                32
            } else {
                c.to_ascii_uppercase() as u16
            };
            self.key(code, &c.to_string())?;
        }
        Ok(())
    }

    pub fn change_leader(&mut self, pane: usize) {
        let commands = self.replay.stop(0, Reason::Paused);
        self.apply(commands);
        assert!(self.replay.resume(pane));
        self.follow.lead(pane);
    }

    #[track_caller]
    fn linked(&self) {
        let out = (0..self.tabs.len())
            .filter(|&i| self.replay.link(i) != Link::Linked)
            .collect::<Vec<_>>();
        assert!(
            out.is_empty() && self.replay.stopped().is_none(),
            "{out:?} {}",
            self.describe()
        );
    }

    pub fn silent_in(&self, pane: usize, title: &str) {
        assert!(
            !self.tabs[pane]
                .seen
                .iter()
                .any(|e| matches!(e, E::Title { title: t, .. } if t == title)),
            "{} reported {title}",
            self.engines[pane]
        );
    }

    /// Put focus somewhere in the leading pane only, as a user can who
    /// works in each pane separately for a moment.
    pub fn press_alone(&mut self, x: f64, y: f64) -> Result<()> {
        self.ready()?;
        // Frames load after the page around them.
        self.rest(500)?;
        let leader = self.replay.leader();
        let commands = self.replay.stop(leader, Reason::Paused);
        self.apply(commands);
        let host = &mut self.tabs[leader].host;
        host.send(Input::Motion(x, y));
        for down in [true, false] {
            host.web(A::Click {
                button: mellow_host::Button::Left,
                down,
                count: 1,
                modifiers: 0,
            });
        }
        self.rest(250)?;
        assert!(self.replay.resume(leader));
        Ok(())
    }

    pub fn silent(&self, title: &str) {
        for (tab, engine) in self.tabs.iter().zip(&self.engines) {
            assert!(
                !tab.seen
                    .iter()
                    .any(|e| matches!(e, E::Title { title: t, .. } if t == title)),
                "{engine} reported {title}"
            );
        }
    }

    /// Ask one page directly, without the other panes.
    pub fn target(&mut self, pane: usize, x: f64, y: f64, purpose: Purpose) -> Result<Target> {
        let id = std::num::NonZeroU32::MAX;
        self.tabs[pane].host.web(A::Compare(Probe {
            id,
            at: Point::from_ratio(x, y).unwrap(),
            purpose,
            frame: vec![],
            reveal: false,
            expected: None,
        }));
        let mut found = None;
        let start = Instant::now();
        while found.is_none() {
            self.pump()?;
            let seen = &mut self.tabs[pane].seen;
            if let Some(i) = seen
                .iter()
                .position(|e| matches!(e, E::Compared(r) if r.id() == id))
                && let E::Compared(reply) = seen.remove(i)
            {
                found = Some(reply);
            }
            ensure!(start.elapsed() < Duration::from_secs(3), "No answer");
            thread::sleep(Duration::from_millis(3));
        }
        found
            .unwrap()
            .hit()
            .map(|hit| hit.target)
            .map_err(|e| anyhow::anyhow!("{purpose:?} in pane {pane}: {e:?}"))
    }

    pub fn offsets(&mut self, x: f64, y: f64, purpose: Purpose) -> Result<Vec<i16>> {
        (0..self.tabs.len())
            .map(|i| Ok(self.target(i, x, y, purpose)?.offset))
            .collect()
    }

    fn wheel(&mut self, dx: i16, dy: i16) -> Result<()> {
        self.send(0.5, 0.65, Action::Motion)?;
        self.rest(80)?;
        self.send(0.5, 0.65, Action::Wheel { dx, dy })?;
        self.settle()
    }

    fn scroll(&mut self, dy: i16) -> Result<Vec<i16>> {
        self.wheel(0, dy)?;
        self.offsets(0.5, 0.65, Purpose::ScrollY)
    }
}

fn close(offsets: &[i16], within: u16) -> bool {
    offsets
        .iter()
        .all(|a| offsets.iter().all(|b| a.abs_diff(*b) < within))
}

// A resize can be coalesced in the pipe. A quick reversal of zoom can
// likewise leave exactly the previous pixels. Both actions still need
// a fresh paint before a comparison can target the view again.
pub(super) fn check_viewport_return(open: impl FnOnce(&str) -> Result<Tab>) -> Result<()> {
    let site = Site::new(String::new())?;
    let mut tab = open(&format!("{}/busy", site.origin))?;
    tab.title("Ready")?;
    let color = [0xd0, 0x70, 0x14, 0xff];
    tab.painted(color)?;
    let settle = |tab: &Tab| {
        thread::sleep(Duration::from_millis(450));
        drop(tab.host.take_frame());
    };
    settle(&tab);
    tab.host.send(Input::Resize(Size::new(721, 460)));
    tab.host.send(Input::Resize(Size::new(720, 460)));
    tab.painted(color)
        .context("No frame after reversing resize")?;
    settle(&tab);
    tab.host.web(A::Zoom(110));
    tab.host.web(A::Zoom(100));
    tab.painted(color)
        .context("No frame after reversing zoom")?;
    Ok(())
}

pub(super) fn linked_tab(engine: &str, url: &str) -> Result<(SiteData, Tab)> {
    let mut data = SiteData::default();
    let host = data.compare(engine, url.into(), Size::new(720, 460))?;
    Ok((data, Tab::new(host)))
}

#[test]
#[ignore = "Requires the Chromium helper"]
fn chromium_viewport_return() -> Result<()> {
    let mut data = None;
    check_viewport_return(|url| {
        let (owner, tab) = linked_tab("Chromium", url)?;
        data = Some(owner);
        Ok(tab)
    })
}

#[test]
#[ignore = "Requires Gecko with the Mellow chrome module"]
fn gecko_viewport_return() -> Result<()> {
    let mut data = None;
    check_viewport_return(|url| {
        let (owner, tab) = linked_tab("Gecko", url)?;
        data = Some(owner);
        Ok(tab)
    })
}

/// Reports what it remembers, then remembers it for the next visit.
pub(super) const REMEMBER: &str = r#"<!doctype html><title>-</title>
  <style>body{background:#1470d0}</style><script>
  const cookie = document.cookie.match(/visit=(\d+)/)?.[1] ?? 0;
  const local = localStorage.visit ?? 0;
  document.title = `Visit ${cookie} ${local}`;
  document.cookie = `visit=${+cookie + 1}; Path=/; Max-Age=86400`;
  localStorage.visit = +local + 1;
</script>"#;

fn open(data: &mut SiteData, engine: &str, url: &str) -> Result<Tab> {
    let size = Size::new(720, 460);
    let host = match engine {
        // The runtime and blocker of a real tab, which its pane has to join.
        "Chromium" => {
            let chromium = mellow_host::chromium().context("Set the Chromium helper")?;
            data.open_chromium(&chromium, url.into(), size)?
        }
        #[cfg(all(feature = "windows-ladybird", any(windows, target_os = "linux")))]
        "Ladybird" => data.ladybird(
            env::var("MELLOW_LADYBIRD_BROWSER")?.into(),
            url.into(),
            size,
        )?,
        _ => data.gecko(env::var("MELLOW_GECKO")?.into(), url.into(), size)?,
    };
    Ok(Tab::new(host))
}

#[test]
#[ignore = "Requires Chromium and Gecko"]
fn a_linked_pane_keeps_cookies_and_storage_through_a_reload() -> Result<()> {
    let site = Site::new(String::new())?;
    let url = format!("{}/remember", site.origin);
    for engine in engines() {
        let (_data, mut tab) = linked_tab(engine, &url)?;
        for visit in 0..4 {
            tab.title(&format!("Visit {visit} {visit}"))
                .context(engine)?;
            tab.host.web(A::Reload { fresh: visit == 2 });
        }
    }
    Ok(())
}

#[test]
#[ignore = "Requires Chromium and Gecko"]
fn a_linked_pane_uses_the_same_site_data_as_the_tabs_beside_it() -> Result<()> {
    let site = Site::new(String::new())?;
    let url = format!("{}/remember", site.origin);
    let home = tempfile::tempdir()?;
    let store = mellow_sites::Store::reserve(home.path(), mellow_model::Id::new_v4())?;
    for engine in engines() {
        let mut data = SiteData::saved(store.clone());
        let mut tab = open(&mut data, engine, &url)?;
        tab.title("Visit 0 0")?;
        let host = data.compare(engine, url.clone(), Size::new(720, 460))?;
        let mut pane = Tab::new(host);
        assert!(pane.host.uses_saved_site_data());
        pane.title("Visit 1 1").context(engine)?;
        // Closing the comparison leaves the profile and its tabs alone.
        drop(pane);
        tab.host.web(A::Reload { fresh: false });
        tab.title("Visit 2 2").context(engine)?;
        drop((tab, data));
        // The next session starts with what the comparison left.
        let mut data = SiteData::saved(store.clone());
        let host = data.compare(engine, url.clone(), Size::new(720, 460))?;
        let mut pane = Tab::new(host);
        pane.title("Visit 3 3").context(engine)?;
    }
    store.erase()?;
    Ok(())
}

#[test]
#[ignore = "Requires Chromium and Gecko"]
fn a_tab_in_the_same_process_never_answers_for_its_controls() -> Result<()> {
    let site = Site::new(String::new())?;
    let url = format!("{}/second", site.origin);
    for engine in engines() {
        let mut data = SiteData::default();
        let mut pane = Tab::new(data.compare(engine, url.clone(), Size::new(720, 460))?);
        let mut tab = open(&mut data, engine, &url)?;
        pane.title("Cliffs")?;
        tab.title("Cliffs")?;
        let question = Replay::new(2, 0).unwrap().viewport().unwrap();
        for tab in [&pane, &tab] {
            tab.host.web(A::Compare(question.clone()));
        }
        pane.wait(|e| matches!(e, E::Compared(Reply::Viewport { .. })))?;
        thread::sleep(Duration::from_millis(250));
        assert!(
            !tab.host
                .events()
                .iter()
                .any(|e| matches!(e, E::Compared(_))),
            "{engine}"
        );
        // The pane gets no developer tools, files or camera, even though
        // the tab beside it may.
        assert!(!pane.host.can_inspect() && !pane.host.can_request_capture());
    }
    Ok(())
}

// Use the same positions and page reports as Mellow Checks on Android.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "Requires Chromium and Gecko"]
async fn mobile_linked_input() -> Result<()> {
    let site = mellow_probe::Probe::start().await?;
    let (_, url) = site.linked();
    let mut pair = Group::pair(&url)?;
    pair.title("Linked 0 top")?;
    for (leader, taps, before, dy, after) in
        [(0, 1, "top", 600, "bottom"), (1, 2, "bottom", -600, "top")]
    {
        pair.change_leader(leader);
        pair.tap(0.25, 0.2)?;
        pair.title(&format!("Linked {taps} {before}"))?;
        pair.scroll(dy)?;
        pair.title(&format!("Linked {taps} {after}"))?;
        pair.linked();
    }
    // The button is now pressed in one pane only. A click leads to the same
    // state in both, so the pane that is there already gets none.
    pair.change_leader(0);
    pair.tap(0.25, 0.2)?;
    pair.title_in(0, "Button touched")?;
    pair.settle()?;
    pair.linked();
    assert!(
        !pair.tabs[1]
            .seen
            .iter()
            .any(|e| matches!(e, E::Title { title, .. } if title == "Button touched"))
    );
    Ok(())
}

#[test]
#[ignore = "Requires Chromium and the Gecko build with the Mellow chrome module"]
fn mirrored_actions() -> Result<()> {
    let site = Site::new(String::new())?;
    let url = format!("{}/compare", site.origin);
    let mut pair = Group::pair(&url)?;
    pair.title("Hover ready")?;
    for (i, x) in [0.19, 0.63].into_iter().enumerate() {
        if i > 0 {
            pair.change_leader(i);
            for tab in &mut pair.tabs {
                tab.host.web(A::Zoom(125));
            }
            pair.title("Resized")?;
            pair.rest(150)?;
        }
        pair.send(x, 0.15, Action::Motion)?;
        pair.title("Hovered")?;
        pair.tap(x, 0.15)?;
        pair.title(&format!("Clicked {}", i + 1))?;
        pair.same_address(&format!("{url}#ship{}", i + 1))?;
        pair.send(0.2, 0.36, Action::Press)?;
        pair.rest(60)?;
        for step in 1..=5 {
            pair.send(0.2 + 0.11 * f64::from(step), 0.36, Action::Motion)?;
            pair.rest(20)?;
        }
        pair.send(0.75, 0.36, Action::Release)?;
        pair.title(&format!("Dragged {}", i + 1))?;
        let down = pair.scroll(240)?;
        ensure!(down.iter().all(|v| *v > 0) && close(&down, 120), "{down:?}");
        pair.title("Nested")?;
        let up = pair.scroll(-500)?;
        ensure!(up[0] < down[0] && close(&up, 120), "{up:?}");
        pair.linked();
    }
    Ok(())
}

#[test]
#[ignore = "Requires Chromium and the Gecko build with the Mellow chrome module"]
fn a_button_with_another_meaning_never_gets_the_click() -> Result<()> {
    let site = Site::new(String::new())?;
    let url = format!("{}/privacy", site.origin);
    let mut pair = Group::pair(&url)?;
    pair.title("Privacy")?;
    for (leader, x) in [(0, 0.22), (1, 0.72)] {
        pair.change_leader(leader);
        pair.send(x, 0.7, Action::Motion)?;
        if leader == 0 {
            pair.title("Options")?;
        }
        pair.tap(x, 0.7)?;
        pair.title(&format!("Choice {}", leader + 1))?;
    }
    // The same id now says Allow in one pane and Reject in the other.
    pair.tap(0.72, 0.7)?;
    pair.title_in(1, "Choice 3")?;
    pair.rest(1200)?;
    assert_ne!(pair.replay.link(0), Link::Linked);
    assert!(pair.replay.mismatch_point().is_some());
    pair.silent("Choice 3");
    Ok(())
}

#[test]
#[ignore = "Requires Chromium and the Gecko build with the Mellow chrome module"]
fn comparison_hover_and_clicks_track_wrapped_content() -> Result<()> {
    let site = Site::new(String::new())?;
    let mut pair = Group::pair(&format!("{}/wrapping", site.origin))?;
    // Wait for the pointer handlers and verify that the link wraps as intended.
    pair.title_in(0, "Lines 1")?;
    pair.title_in(1, "Lines 2")?;
    // The opening paragraph is one line in Chromium and two in Gecko.
    // The same coordinates land on an adjacent paragraph in the other pane.
    pair.send(0.1, 70.0 / 460.0, Action::Motion)?;
    pair.title("East shore")?;
    // The link fits on one line in Chromium. The equivalent point in
    // Gecko's bounding box lands on the text to the left of the first line.
    let link = (180.0 / 720.0, 219.0 / 460.0);
    pair.send(link.0, link.1, Action::Motion)?;
    pair.title_in(0, "Trail 1")?;
    pair.title_in(1, "Trail 2")?;
    pair.send(link.0, link.1, Action::Press)?;
    pair.title("Pressed")?;
    pair.send(link.0, link.1, Action::Release)?;
    pair.settle()?;
    pair.linked();
    Ok(())
}

#[test]
#[ignore = "Requires Chromium and the Gecko build with the Mellow chrome module"]
fn a_private_control_stops_every_pane_before_the_click() -> Result<()> {
    let site = Site::new(String::new())?;
    let mut pair = Group::pair(&format!("{}/login", site.origin))?;
    for leader in 0..2 {
        // The password itself, then the button that would send it.
        for y in [0.35, 0.55] {
            pair.change_leader(leader);
            pair.tap(0.2, y)?;
            pair.until("Not stopped", |pair| pair.replay.stopped().is_some())?;
            assert_eq!(
                pair.replay.stopped(),
                Some(Stopped {
                    pane: leader,
                    reason: Reason::Sensitive
                }),
                "{y}"
            );
        }
    }
    pair.rest(150)?;
    pair.silent("Submitted");
    pair.silent("Secret focused");
    Ok(())
}

#[test]
#[ignore = "Requires Chromium and the Gecko build with the Mellow chrome module"]
fn what_is_typed_in_a_private_field_stays_in_one_pane() -> Result<()> {
    let site = Site::new(String::new())?;
    let mut pair = Group::pair(&format!("{}/login", site.origin))?;
    pair.tap(0.2, 0.15)?;
    pair.write("rick")?;
    pair.title("User rick")?;
    // Tab reaches the password in the leading pane.
    pair.key(9, "")?;
    pair.write("hunter")?;
    pair.title_in(0, "Secret 6")?;
    assert!(pair.replay.kept_private());
    // Enter would send the form.
    pair.key(13, "\r")?;
    pair.until("Not stopped", |pair| pair.replay.stopped().is_some())?;
    pair.rest(200)?;
    pair.silent("Submitted");
    for length in 1..=6 {
        assert!(
            !pair.tabs[1].seen.iter().any(
                |e| matches!(e, E::Title { title, .. } if *title == format!("Secret {length}"))
            )
        );
    }
    Ok(())
}

#[test]
#[ignore = "Requires Chromium and Gecko"]
fn typing_and_enter_search_in_every_pane() -> Result<()> {
    let site = Site::new(String::new())?;
    let mut group = Group::pair(&format!("{}/find", site.origin))?;
    group.tap(0.25, 0.1)?;
    group.write("lake trail")?;
    group.title("Query lake trail")?;
    // A paste is one piece of text.
    group.stroke(A::Paste(" 42".into()))?;
    group.title("Query lake trail 42")?;
    group.key(13, "\r")?;
    group.title("Results lake trail 42")?;
    group.same_address(&format!("{}/find?q=lake+trail+42", site.origin))?;
    group.linked();
    Ok(())
}

#[test]
#[ignore = "Requires Chromium and Gecko"]
fn a_link_and_a_search_are_followed_by_their_address_alone() -> Result<()> {
    let site = Site::new(String::new())?;
    let find = format!("{}/find", site.origin);
    for leader in 0..engines().len() {
        let mut group = Group::new(&find)?.following();
        group.ready()?;
        group.change_leader(leader);
        group.tap(0.25, 0.1)?;
        group.write("lake")?;
        group.title_in(leader, "Query lake")?;
        group.rest(300)?;
        group.key(13, "\r")?;
        group.title("Results lake")?;
        group.same_address(&format!("{find}?q=lake"))?;
        for pane in (0..group.tabs.len()).filter(|&pane| pane != leader) {
            group.silent_in(pane, "Query lake");
            group.silent_in(pane, "Query l");
        }
        assert!(!group.replay.kept_private());

        // A link, and back again in every pane.
        let mut group = Group::new(&format!("{}/stray", site.origin))?.following();
        group.ready()?;
        group.change_leader(leader);
        group.tap(0.2, 0.15)?;
        group.title("Cliffs")?;
        group.same_address(&format!("{}/second", site.origin))?;
        group.travel(false)?;
        group.same_address(&format!("{}/stray", site.origin))?;
        // The answer to a form stays where it is. Only Chromium
        // gets one from this page.
        if engines()[leader] != "Chromium" {
            continue;
        }
        group.ready()?;
        group.tap(0.2, 0.45)?;
        group.title_in(leader, "Private form")?;
        group.rest(1500)?;
        for pane in (0..group.tabs.len()).filter(|&pane| pane != leader) {
            group.silent_in(pane, "Private form");
            assert_eq!(group.follow.course(pane), Course::Elsewhere);
        }
    }
    Ok(())
}

#[test]
#[ignore = "Requires Chromium and Gecko"]
fn other_fields_follow_too() -> Result<()> {
    let site = Site::new(String::new())?;
    let mut group = Group::pair(&format!("{}/find", site.origin))?;
    // A text area, an editable element and a checkbox.
    group.tap(0.25, 0.3)?;
    group.write("note")?;
    group.title("Note note")?;
    group.tap(0.25, 0.5)?;
    group.write("rich")?;
    group.title("Rich rich")?;
    group.tap(0.25, 0.65)?;
    group.title("Checked true")?;
    // Turned off by hand in one pane. The next click only changes the other.
    group.change_leader(1);
    group.tap(0.25, 0.65)?;
    group.title("Checked false")?;
    group.linked();
    Ok(())
}

#[test]
#[ignore = "Requires Chromium and Gecko"]
fn a_choice_in_a_list_follows_by_its_text() -> Result<()> {
    let site = Site::new(String::new())?;
    for leader in 0..2 {
        let mut pair = Group::pair(&format!("{}/select", site.origin))?;
        pair.change_leader(leader);
        pair.tap(0.1, 0.05)?;
        pair.rest(300)?;
        pair.key(40, "")?;
        pair.key(40, "")?;
        pair.key(13, "\r")?;
        pair.title("Chosen Razorbill")?;
        // The list is closed again, so this click is an ordinary one.
        pair.rest(250)?;
        pair.tap(0.12, 0.62)?;
        pair.write("x")?;
        pair.title("Typed x")?;
        pair.linked();
    }
    Ok(())
}

#[test]
#[ignore = "Requires Chromium and Gecko"]
fn a_pane_that_missed_a_link_goes_to_the_same_page_and_rejoins() -> Result<()> {
    let site = Site::new(String::new())?;
    for leader in 0..2 {
        let mut pair = Group::pair(&format!("{}/stray", site.origin))?;
        pair.title("Start")?;
        pair.change_leader(leader);
        // Only the leading engine has this link.
        pair.tap(0.2, 0.15)?;
        pair.title("Cliffs")?;
        pair.same_address(&format!("{}/second", site.origin))?;
        assert_eq!(pair.replay.link(1 - leader), Link::Linked);
    }
    Ok(())
}

#[test]
#[ignore = "Requires Chromium and Gecko"]
fn a_form_result_is_never_requested_again_elsewhere() -> Result<()> {
    let site = Site::new(String::new())?;
    let mut pair = Group::pair(&format!("{}/stray", site.origin))?;
    pair.title("Start")?;
    pair.tap(0.2, 0.45)?;
    pair.title_in(0, "Private form")?;
    pair.rest(2500)?;
    assert_eq!(pair.follow.course(1), Course::Elsewhere);
    assert_eq!(pair.loads, [2, 1]);
    pair.silent("Not found");
    Ok(())
}

#[test]
#[ignore = "Requires Chromium and the Gecko build with the Mellow chrome module"]
fn comparison_follows_the_visible_row_across_different_list_layouts() -> Result<()> {
    let site = Site::new(String::new())?;
    let mut pair = Group::pair(&format!("{}/compare#berths", site.origin))?;
    for (leader, expected) in [(0, 16384_u16), (1, 49151)] {
        pair.change_leader(leader);
        let at = pair.scroll(120)?;
        ensure!(
            at[0].abs_diff(at[1]) > 4000,
            "Unexpected proportional scroll {at:?}"
        );
        pair.title(&format!("Wheel {}", leader + 1))?;
        for i in [0, 1] {
            let anchor = pair
                .target(i, 0.5, 0.65, Purpose::AlignY)?
                .anchor
                .context("No visible row")?;
            ensure!(anchor.item.abs_diff(expected) < 1100, "Pane {i} {anchor:?}");
        }
    }
    Ok(())
}

#[test]
#[ignore = "Requires Chromium and the Gecko build with the Mellow chrome module"]
fn comparison_keeps_the_visible_row_when_the_lead_returns_at_another_zoom() -> Result<()> {
    let site = Site::new(String::new())?;
    let mut pair = Group::pair(&format!("{}/compare#berths", site.origin))?;
    let mut zoom = 100;
    // Each engine scrolls to its own part of the row. Every handover must
    // replace the position left by the other leader, at both zoom levels.
    for (i, (percent, leader)) in [(100, 0), (125, 1), (125, 0), (100, 1), (100, 0)]
        .into_iter()
        .enumerate()
    {
        let step = format!("step {i}, pane {leader} leading at {percent}%");
        if percent != zoom {
            for pane in 0..2 {
                assert!(pair.replay.invalidate(pane, Reason::Layout).is_empty());
                pair.ports[pane].reset();
                pair.tabs[pane].host.web(A::Zoom(percent));
            }
            pair.title("Resized")?;
            pair.rest(150)?;
            zoom = percent;
        }
        pair.change_leader(leader);
        pair.wheel(0, 120).context(step.clone())?;
        pair.title(&format!("Wheel {}", i + 1))?;
        let expected = [16384_u16, 49151][leader];
        for pane in [0, 1] {
            let anchor = pair
                .target(pane, 0.5, 0.65, Purpose::AlignY)?
                .anchor
                .with_context(|| format!("No visible row in pane {pane}, {step}"))?;
            ensure!(
                anchor.item.abs_diff(expected) < 1100,
                "Pane {pane}, {step}: {anchor:?}"
            );
        }
        pair.silent(&format!("Wheel {}", i + 2));
    }
    Ok(())
}

#[test]
#[ignore = "Requires Chromium and the Gecko build with the Mellow chrome module"]
fn comparison_keeps_scrolling_the_page_when_a_list_moves_under_the_pointer() -> Result<()> {
    let site = Site::new(String::new())?;
    for (leader, expected) in [(0, 6553), (1, 10158)] {
        let mut pair = Group::pair(&format!("{}/scroll-chain", site.origin))?;
        pair.change_leader(leader);
        let list = pair.scroll(120)?;
        pair.title("Page 1")?;
        ensure!(list == [0, 0], "Scrolled the list: {list:?}");
        let page = pair.offsets(0.06, 0.65, Purpose::ScrollY)?;
        ensure!(
            page.iter().all(|v| v.abs_diff(expected) < 70),
            "Page positions {page:?}"
        );
    }
    Ok(())
}

#[test]
#[ignore = "Requires Chromium and the Gecko build with the Mellow chrome module"]
fn comparison_tracks_a_wheel_chained_past_the_end_of_a_list() -> Result<()> {
    let site = Site::new(String::new())?;
    for leader in [0, 1] {
        let mut pair = Group::pair(&format!("{}/scroll-chain#edge", site.origin))?;
        pair.title("Chain ready")?;
        pair.change_leader(leader);
        ensure!(pair.offsets(0.5, 0.65, Purpose::ScrollY)? == [32767, 32767]);
        pair.scroll(120)?;
        pair.title("List 1")?;
        let page = pair.offsets(0.06, 0.65, Purpose::ScrollY)?;
        ensure!(page[0] > 0 && close(&page, 70), "Page positions {page:?}");
    }
    Ok(())
}

#[test]
#[ignore = "Requires Chromium and the Gecko build with the Mellow chrome module"]
fn comparison_tracks_a_wheel_chained_past_the_end_of_a_row() -> Result<()> {
    let site = Site::new(String::new())?;
    for leader in [0, 1] {
        let mut pair = Group::pair(&format!("{}/scroll-chain#across", site.origin))?;
        pair.title("Chain ready")?;
        pair.change_leader(leader);
        ensure!(pair.offsets(0.5, 0.65, Purpose::ScrollX)? == [32767, 32767]);
        pair.wheel(120, 0)?;
        pair.title("List 1")?;
        let page = pair.offsets(0.5, 0.16, Purpose::ScrollX)?;
        ensure!(page[0] > 0 && close(&page, 70), "Page positions {page:?}");
    }
    Ok(())
}

#[test]
#[ignore = "Requires Chromium and the Gecko build with the Mellow chrome module"]
fn comparison_keeps_a_late_scroll_in_sync_without_a_second_wheel() -> Result<()> {
    let site = Site::new(String::new())?;
    let mut pair = Group::pair(&format!("{}/compare#coast", site.origin))?;
    pair.change_leader(1);
    pair.wheel(0, 80)?;
    let at = pair.offsets(0.5, 0.65, Purpose::ScrollY)?;
    ensure!(
        at[1].abs_diff(13107) < 70 && close(&at, 70),
        "Final offsets {at:?}"
    );
    pair.title("Wheel 1")?;
    pair.silent("Wheel 2");
    Ok(())
}

#[test]
#[ignore = "Requires Chromium and Gecko"]
fn a_pane_that_rejoins_lines_up_with_the_page() -> Result<()> {
    let site = Site::new(String::new())?;
    let mut pair = Group::pair(&format!("{}/scroll-chain", site.origin))?;
    // Only the leading pane scrolled while the other was away.
    pair.tabs[0].host.send(Input::Motion(40., 300.));
    pair.tabs[0].host.send(Input::Scroll(0., 160.));
    pair.rest(500)?;
    let before = pair.offsets(0.06, 0.65, Purpose::ScrollY)?;
    ensure!(!close(&before, 70), "{before:?}");
    let commands = pair.replay.realign(pair.now(), 1);
    pair.apply(commands);
    pair.settle()?;
    let after = pair.offsets(0.06, 0.65, Purpose::ScrollY)?;
    ensure!(close(&after, 70), "{after:?}");
    Ok(())
}

#[test]
#[ignore = "Requires Chromium and Gecko"]
fn comparison_checks_the_control_under_the_pointer_next_to_a_scrollbar() -> Result<()> {
    let site = Site::new(String::new())?;
    let mut pair = Group::pair(&format!("{}/gutter", site.origin))?;
    let mut clicks = 0;
    for percent in [100, 125] {
        if percent != 100 {
            for tab in &mut pair.tabs {
                tab.host.web(A::Zoom(percent));
            }
            pair.title("Resized")?;
            pair.rest(150)?;
        }
        for lane in 0..2 {
            pair.change_leader(lane);
            pair.tap(0.78, 0.32)?;
            clicks += 1;
            pair.title(&format!("Clicked {clicks}"))?;
        }
    }
    // The page says that it was clicked before the pane confirms it.
    pair.settle()?;
    pair.linked();
    Ok(())
}

#[test]
#[ignore = "Requires Chromium and Gecko"]
fn comparison_reads_each_css_viewport_at_the_active_zoom() -> Result<()> {
    let site = Site::new(String::new())?;
    let mut pair = Group::pair(&format!("{}/gutter", site.origin))?;
    for (percent, width, height) in [(100, 720, 460), (125, 576, 368), (100, 720, 460)] {
        for lane in 0..2 {
            let tab = &mut pair.tabs[lane];
            tab.host.web(A::Zoom(percent));
            let started = Instant::now();
            loop {
                let question = pair.replay.viewport().unwrap();
                let tab = &mut pair.tabs[lane];
                tab.host.web(A::Compare(question.clone()));
                let size = std::cell::Cell::new(None);
                tab.wait(|e| {
                    let E::Compared(Reply::Viewport { id, viewport }) = e else {
                        return false;
                    };
                    size.set(Some((viewport.width.get(), viewport.height.get())));
                    *id == question.id
                })?;
                if size.get() == Some((width, height)) {
                    break;
                }
                ensure!(
                    started.elapsed() < Duration::from_secs(2),
                    "{lane} at {percent}% reported {size:?}"
                );
                thread::sleep(Duration::from_millis(20));
            }
        }
    }
    Ok(())
}

#[test]
#[ignore = "Requires Gecko"]
fn gecko_reports_whole_css_pixels_for_a_fractional_pane() -> Result<()> {
    let site = Site::new(String::new())?;
    let url = format!("{}/gutter", site.origin);
    let mut tab = Tab::gecko_at(&url, Size::new(347, 720))?;
    tab.address(&url, true)?;
    tab.paint(|f| f.pixels[0..4] == [0xd0, 0x70, 0x14, 0xff])?;
    tab.host.web(A::Zoom(125));
    tab.title("Resized")?;
    thread::sleep(Duration::from_millis(100));
    let query = Replay::new(2, 0).unwrap().viewport().unwrap();
    tab.host.web(A::Compare(query.clone()));
    tab.wait(|e| {
        matches!(e, E::Compared(Reply::Viewport { id, viewport })
        if *id == query.id && viewport.width.get() == 278 && viewport.height.get() == 576)
    })
}

#[test]
#[ignore = "Requires Chromium and Gecko"]
fn a_sample_only_goes_into_an_empty_ordinary_field() -> Result<()> {
    let a = Site::new(String::new())?;
    let mut pair = Group::pair(&format!("{}/sample", a.origin))?;
    pair.title("Search")?;
    let submit = |pair: &mut Group, x, y| -> Result<()> {
        let at = Point::from_ratio(x, y).unwrap();
        let commands = pair
            .replay
            .sample_text(pair.now(), pair.replay.leader(), at);
        pair.apply(commands);
        pair.settle()
    };
    for (leader, x, y, title) in [(0, 0.23, 0.18, "Sample 1 1"), (1, 0.54, 0.48, "Sample 2 2")] {
        pair.change_leader(leader);
        submit(&mut pair, x, y)?;
        pair.title(title)?;
        pair.linked();
        assert!(pair.replay.sampled());
        // Not a second time, now that the field has text.
        submit(&mut pair, x, y)?;
        assert!(!pair.replay.sampled());
    }
    // A password, then a field with a draft in one pane.
    pair.change_leader(1);
    for x in [0.73, 0.23] {
        submit(&mut pair, x, 0.78)?;
        assert!(!pair.replay.sampled());
    }
    pair.silent("Unexpected input");
    Ok(())
}

#[test]
#[ignore = "Requires the Chromium helper"]
fn a_tab_gets_its_zoom_back_after_a_zoomed_comparison() -> Result<()> {
    let site = Site::new(String::new())?;
    let url = format!("{}/zoom", site.origin);
    let mut data = SiteData::default();
    let mut tab = open(&mut data, "Chromium", &url)?;
    tab.title("zoom 100")?;
    let host = data.compare("Chromium", url.clone(), Size::new(720, 460))?;
    let mut pane = Tab::new(host);
    pane.title("zoom 100")?;
    pane.host.web(A::Zoom(125));
    pane.title("zoom 125")?;
    // The engine applies it to the site, so the tab changes along.
    tab.title("zoom 125")?;
    drop(pane);
    tab.host.web(A::Zoom(100));
    tab.title("zoom 100")?;
    let host = data.compare("Chromium", url, Size::new(720, 460))?;
    let mut pane = Tab::new(host);
    pane.title("zoom 100")
}
