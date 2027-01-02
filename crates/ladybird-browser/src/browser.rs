//! Native browser commands and replies for the pinned Ladybird build.
//! Events can arrive while a different tab is waiting for its reply.
use crate::{
    ipc::{self, Channel, string, take},
    rules::{self, Key, Rules, Space, Unusable},
};
use anyhow::{Context, Result, ensure};
use mellow_surface::{ColorScheme, ProfileReply, RulesUpdate, forms::Reason, unsafe_text, web_url};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::time::{Duration, Instant};

/// Ladybird sends its settings here after it has applied them.
const SETTINGS: &str = "document.addEventListener('WebUIMessage', ({detail}) => {
    const blocking = detail.name === 'loadSettings' && detail.data.contentBlockers;
    if (blocking) window.mellow = {
        enabled: blocking.enabled,
        disabledSites: blocking.disabledSites ?? [],
        customFilters: blocking.customFilters ?? ''
    };
}), ladybird.sendMessage('refreshSettings'), 0";
const NEW: usize = 32;
const EACH: Duration = Duration::from_millis(50);

fn switch(host: &str, on: bool) -> String {
    let data = json!({"site":host,"enabled":on});
    format!("ladybird.sendMessage('setContentBlockerEnabledForSite',{data})")
}

pub const CHECK_DIALOG: Duration = Duration::from_millis(220);

#[derive(Debug)]
pub struct Rejected;

impl std::fmt::Display for Rejected {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Ladybird command")
    }
}

impl std::error::Error for Rejected {}

/// No answer within [`ipc::TIMEOUT`]. Nearly always that is one page.
#[derive(Debug)]
pub struct Frozen;

impl std::fmt::Display for Frozen {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("browser reply")
    }
}

impl std::error::Error for Frozen {}

/// The blank window shows Ladybird's page for a renderer that is gone.
#[derive(Debug)]
struct Crashed;

impl std::fmt::Display for Crashed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("blank window")
    }
}

impl std::error::Error for Crashed {}

// A GET at the end of a POST redirect is still a private form result.
// Require the browser to account for every hop of the same request.
#[derive(Default)]
struct GetChain {
    request: Option<String>,
    redirects: u64,
    destination: Option<String>,
}

impl GetChain {
    fn response(mut self, data: &Value) -> Option<Self> {
        let request = &data["request"];
        let id = request["request"].as_str()?;
        let url = request["url"].as_str()?;
        if self.destination.is_some()
            || id.is_empty()
            || self
                .request
                .as_deref()
                .is_some_and(|previous| previous != id)
            || data["redirectCount"].as_u64()? != self.redirects
            || request["method"] != "GET"
            || !web_url(url)
        {
            return None;
        }
        match data["response"]["status"].as_u64()? {
            301 | 302 | 303 | 307 | 308 => {
                self.request = Some(id.to_owned());
                self.redirects += 1;
            }
            _ => self.destination = Some(url.to_owned()),
        }
        Some(self)
    }
}

/// What Ladybird shows in place of a page that it could not load.
const ERROR_PAGE: &str = "about:error";

#[derive(Default)]
struct Navigation {
    pending: Option<String>,
    chain: Option<GetChain>,
    commit: Option<(String, bool)>,
    // IDs come from the browser's own session history, never page JS.
    confirmed: BTreeSet<String>,
    stamp: u64,
    committed: u64,
    dismissed: bool,
    failed: bool,
    /// Started, and the old document is still there.
    leaving: bool,
    /// The Space of a page that the host opened.
    space: Option<Space>,
    /// The owner opened this malicious host for one visit.
    allowed: Option<String>,
    going: Option<String>,
    at: Option<String>,
    /// Ladybird's error page for a stop has yet to take the old page's place.
    owed: bool,
    /// The host asked for another page before that error page came.
    late: bool,
    request: Option<String>,
    stops: u64,
    stopped: String,
    /// Ladybird shows an error page of its own in place of the one before.
    /// Report neither until another page is there.
    refused: bool,
    /// Ladybird said something about this page since the view last asked.
    stirred: bool,
    /// Documents inside the page that are loading, and since when.
    embedding: BTreeMap<String, Instant>,
    /// When the last of them was there.
    embedded: Option<Instant>,
}

/// How many documents inside one page are followed while they load.
const EMBEDDING: usize = 64;
/// One that takes longer no longer holds up a picture of the page.
const EMBEDS: Duration = Duration::from_secs(2);
/// Ladybird lays the page out again just after an embedded document came.
const EMBEDDED: Duration = Duration::from_millis(40);

impl Navigation {
    fn event(&mut self, name: &str, data: &Value) {
        let id = data["navigation"].as_str();
        let url = data["url"].as_str().unwrap_or_default();
        match name {
            "browsingContext.navigationStarted" => {
                self.request = id.map(str::to_owned);
                self.going = rules::host(url);
                self.pending = id.map(str::to_owned);
                self.chain = Some(GetChain::default());
                self.failed = false;
                self.leaving = true;
            }
            "network.responseStarted" if id.is_some() && self.pending.as_deref() == id => {
                self.chain = self.chain.take().and_then(|chain| chain.response(data));
                self.going = data["request"]["url"].as_str().and_then(rules::host);
            }
            // Ladybird's own text for a request that its blocker refused. It
            // says the same about a port that no browser opens.
            "network.fetchError"
                if id.is_some()
                    && self.request.as_deref() == id
                    && data["errorText"] == "Request was blocked"
                    && !data["request"]["url"].as_str().is_some_and(rules::bad_port) =>
            {
                self.stops += 1;
                self.stopped = data["request"]["url"]
                    .as_str()
                    .unwrap_or_default()
                    .to_owned();
                self.refused = true;
                self.request = None;
                self.owed = true;
                self.late = false;
            }
            "browsingContext.navigationCommitted" => {
                let share = id.is_some()
                    && id == self.pending.as_deref()
                    && self
                        .chain
                        .take()
                        .and_then(|chain| chain.destination)
                        .is_some_and(|s| s.split('#').next() == url.split('#').next());
                self.commit = Some((url.to_owned(), share));
                self.embedding.clear();
                self.leaving = false;
                self.stamp = self.stamp.wrapping_add(1);
                self.committed = self.stamp;
                self.failed = !web_url(url);
                self.at = rules::host(url);
                // The error page of an earlier stop can come after the owner
                // asked for the page. It says nothing about that visit.
                let late = std::mem::take(&mut self.late)
                    && url == ERROR_PAGE
                    && id != self.pending.as_deref();
                self.owed = false;
                if !late {
                    self.going = None;
                    if self.allowed != self.at {
                        self.allowed = None;
                    }
                }
                self.refused &= self.failed;
            }
            "browsingContext.fragmentNavigated" | "browsingContext.historyUpdated" => {
                self.leaving = false;
                self.stamp = self.stamp.wrapping_add(1);
                if id.is_some() && id == self.pending.as_deref() {
                    self.pending = None;
                }
            }
            "browsingContext.load"
            | "browsingContext.navigationFailed"
            | "browsingContext.navigationAborted"
                if id == self.pending.as_deref() =>
            {
                self.pending = None;
                self.chain = None;
                self.leaving = false;
                if name == "browsingContext.navigationFailed" {
                    self.failed = true;
                    // The request is still there unless the blocker took it.
                    self.refused &= self.request.is_none();
                }
            }
            _ => {}
        }
    }

    /// A document inside this page starts to load or is there. Ladybird can
    /// end the page when it is asked for a picture in between.
    fn embedded(&mut self, name: &str, id: Option<&str>) {
        let Some(id) = id else {
            return;
        };
        match name {
            "browsingContext.navigationStarted" if self.embedding.len() < EMBEDDING => {
                self.embedding.insert(id.to_owned(), Instant::now());
            }
            "browsingContext.load"
            | "browsingContext.navigationFailed"
            | "browsingContext.navigationAborted" => {
                self.embedding.remove(id);
                self.embedded = Some(Instant::now());
            }
            _ => {}
        }
    }

    fn embedding(&mut self) -> bool {
        self.embedding.retain(|_, since| since.elapsed() < EMBEDS);
        !self.embedding.is_empty() || self.embedded.is_some_and(|at| at.elapsed() < EMBEDDED)
    }

    /// The host asks for a page, and the owner may have confirmed it.
    fn visit(&mut self, url: &str, allow: bool) {
        self.going = rules::host(url);
        self.allowed = self.going.clone().filter(|_| allow);
        self.late = self.owed;
    }

    fn state(&mut self, ui: &Value) -> Result<State> {
        let url = ui["currentURL"].as_str().context("location")?;
        let entries = ui["entries"].as_array().context("history")?;
        let current = entries.iter().find(|e| e["current"] == true);
        let document = current
            .and_then(|e| e["documentStateId"].as_str())
            .unwrap_or_default();
        let eligible = !document.is_empty()
            && web_url(url)
            && current.is_some_and(|e| e["url"] == url && e["resource"] == "none");
        if eligible
            && let Some((committed, proven)) = self.commit.take()
            && proven
            && entries.iter().any(|e| {
                e["documentStateId"] == document && e["resource"] == "none" && e["url"] == committed
            })
        {
            self.confirmed.insert(document.to_owned());
        }
        // Back/Forward may restore a document without issuing any request.
        // Forget proof for documents no longer in this tab's history.
        if self.confirmed.len() > entries.len() + 16 {
            let present = entries
                .iter()
                .filter_map(|e| e["documentStateId"].as_str())
                .collect::<BTreeSet<_>>();
            self.confirmed.retain(|d| present.contains(d.as_str()));
        }
        Ok(State {
            url: url.to_owned(),
            document: document.to_owned(),
            share: eligible && self.confirmed.contains(document),
            title: ui["title"]
                .as_str()
                .unwrap_or_default()
                .chars()
                .filter(|c| !unsafe_text(*c))
                .take(256)
                .collect(),
            back: ui["backButtonEnabled"] == true,
            forward: ui["forwardButtonEnabled"] == true,
            loading: self.pending.is_some(),
            failed: self.failed || ui["crashOverlayActive"] == true,
            crashed: ui["crashOverlayActive"] == true,
            stamp: self.stamp,
            committed: self.committed,
            leaving: self.leaving,
            stops: self.stops,
            stopped: self.stopped.clone(),
            refused: self.refused,
        })
    }
}

#[derive(Default)]
pub struct State {
    pub url: String,
    pub document: String,
    pub share: bool,
    pub title: String,
    pub back: bool,
    pub forward: bool,
    pub loading: bool,
    pub failed: bool,
    /// Ladybird shows its own page for a renderer that is gone.
    pub crashed: bool,
    pub stamp: u64,
    pub committed: u64,
    pub leaving: bool,
    /// How often a malicious page was not opened, and the last one.
    pub stops: u64,
    pub stopped: String,
    pub refused: bool,
}

/// What Ladybird's settings say, as its settings page last reported it.
#[derive(Debug, PartialEq, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct Switches {
    enabled: bool,
    disabled_sites: BTreeSet<String>,
    custom_filters: String,
}

pub struct Browser {
    channel: Channel,
    sequence: u64,
    dismissals: BTreeMap<u64, String>,
    /// Commands that nobody waits for. Only one of them runs in each window.
    open: BTreeSet<u64>,
    /// Commands whose result somebody asks for later.
    kept: BTreeMap<u64, Option<Result<Value>>>,
    profile: bool,
    beat: Instant,
    windows: BTreeMap<String, Navigation>,
    anchor: String,
    extra: BTreeSet<String>,
    rules: Rules,
    /// What Ladybird was last told.
    blocking: bool,
    off: BTreeSet<String>,
    /// A hidden window with Ladybird's settings, while it has switches to keep.
    settings: Option<String>,
    settle: Instant,
    /// Whether this runtime recognizes a sign-in form and binds a write to
    /// it. A stock runtime never says so.
    fills: bool,
}

pub struct Window<'a> {
    pub browser: &'a mut Browser,
    pub id: &'a str,
}

impl Browser {
    pub fn start(profile: bool, rules: Rules, wake: impl Fn() + Send + 'static) -> Result<Self> {
        let none = BTreeSet::new();
        let (blocking, off) = (rules.enabled(&none), rules.seeds(&none));
        let channel = Channel::start(profile, blocking, &off, wake)?;
        let msg = channel.read(ipc::TIMEOUT)?.context("browser startup")?;
        ensure!((msg.endpoint, msg.kind, msg.sequence) == (ipc::SERVER, ipc::NEW, 0));
        let anchor = take(&mut &msg.data[..])?.to_owned();
        ensure!(!anchor.is_empty() && anchor.len() <= 128);
        let mut browser = Self {
            channel,
            sequence: 0,
            dismissals: BTreeMap::new(),
            open: BTreeSet::new(),
            kept: BTreeMap::new(),
            profile,
            beat: Instant::now(),
            windows: [(anchor.clone(), Navigation::default())].into(),
            anchor: anchor.clone(),
            extra: BTreeSet::new(),
            rules,
            blocking,
            off,
            settings: None,
            settle: Instant::now() + Duration::from_secs(2),
            fills: false,
        };
        let events = [
            "browsingContext.navigationStarted",
            "browsingContext.navigationCommitted",
            "browsingContext.fragmentNavigated",
            "browsingContext.historyUpdated",
            "browsingContext.load",
            "browsingContext.navigationFailed",
            "browsingContext.navigationAborted",
            "network.responseStarted",
            "network.fetchError",
        ];
        let mut data = (events.len() as u32).to_le_bytes().to_vec();
        for name in events {
            string(&mut data, name)?;
        }
        data.extend_from_slice(&0u32.to_le_bytes()); // no per-context filters
        browser.channel.send(ipc::SUBSCRIBE, 0, &data)?;
        // Every runtime answers this. Only a patched one adds its version,
        // beside the part that the page has a say in.
        let mut request = Vec::new();
        string(&mut request, &anchor)?;
        let history = browser.call(ipc::HISTORY, &request)?;
        browser.fills = history["mellow"].as_u64() == Some(crate::forms::VERSION);
        if blocking {
            browser.verify(&anchor)?;
        }
        Ok(browser)
    }

    pub fn fills(&self) -> bool {
        self.fills
    }

    pub fn first(&self) -> String {
        self.anchor.clone()
    }

    pub fn shutdown(&mut self) -> Result<()> {
        self.channel.shutdown()
    }

    fn send(&mut self, kind: u32, body: &[u8]) -> Result<u64> {
        self.sequence = self.sequence.checked_add(1).context("counter")?;
        self.channel.send(kind, self.sequence, body)?;
        Ok(self.sequence)
    }

    // The pinned browser does not report a prompt type or frame origin.
    // Dismiss without requesting its text, accepting a confirmation or
    // returning an input value. Never grant a site the user's approval.
    pub fn dismiss_dialog(&mut self, id: &str) -> Result<()> {
        if self.dismissals.values().any(|w| w == id) || !self.windows.contains_key(id) {
            return Ok(());
        }
        let mut request = Vec::new();
        string(&mut request, id)?;
        request.push(1); // SessionBrowsingContext::CurrentTopLevel
        string(&mut request, "dismiss_alert")?;
        string(&mut request, "null")?;
        request.extend_from_slice(&0u32.to_le_bytes()); // no arguments
        let seq = self.send(ipc::CONTENT, &request)?;
        self.dismissals.insert(seq, id.to_owned());
        Ok(())
    }

    /// Whether Ladybird reported anything about this page since the last
    /// call. A page that nothing happens to needs no new picture soon.
    pub fn stirred(&mut self, id: &str) -> bool {
        self.windows
            .get_mut(id)
            .is_some_and(|w| std::mem::take(&mut w.stirred))
    }

    /// Whether a document inside this page is loading right now.
    pub fn embedding(&mut self, id: &str) -> bool {
        self.windows.get_mut(id).is_some_and(Navigation::embedding)
    }

    pub fn take_dismissal(&mut self, id: &str) -> bool {
        self.windows
            .get_mut(id)
            .is_some_and(|w| std::mem::take(&mut w.dismissed))
    }

    fn call(&mut self, kind: u32, body: &[u8]) -> Result<Value> {
        let sequence = self.send(kind, body)?;
        self.reply(kind, sequence)
    }

    /// Ladybird answers in any order. What it takes long over doesn't hold up
    /// the commands after it.
    pub fn finish(&mut self, sequence: u64) -> Result<()> {
        if self.open.remove(&sequence) {
            self.reply(ipc::COMMAND, sequence)?;
        }
        Ok(())
    }

    pub fn running(&self, sequence: u64) -> bool {
        self.open.contains(&sequence)
    }

    fn reply(&mut self, kind: u32, sequence: u64) -> Result<Value> {
        let deadline = Instant::now() + ipc::TIMEOUT;
        let mut check = Instant::now() + CHECK_DIALOG;
        loop {
            let now = Instant::now();
            self.beat()?;
            if now >= deadline {
                // It can still come. Nobody waits for it then.
                self.open.insert(sequence);
                return Err(Frozen.into());
            }
            // A synchronous alert can block the very click that opened
            // it, or even a paint in a sibling tab. Probe each window
            // once per interval, keeping at most one probe outstanding
            // per window. Replies can arrive in either order.
            if now >= check {
                for id in self.windows.keys().cloned().collect::<Vec<_>>() {
                    self.dismiss_dialog(&id)?;
                }
                check = now + CHECK_DIALOG;
            }
            let wait = deadline.min(check);
            if let Some(msg) = self.channel.read(wait.saturating_duration_since(now))?
                && let Some(value) = self.receive(msg, Some((kind, sequence)))?
            {
                return Ok(value);
            }
        }
    }

    /// The host hears that this helper works, also while a page doesn't.
    pub fn beat(&mut self) -> Result<()> {
        if self.profile && Instant::now() >= self.beat {
            ProfileReply::heartbeat(&mut std::io::stdout().lock())?;
            self.beat = Instant::now() + Duration::from_secs(1);
        }
        Ok(())
    }

    /// None while there is no result yet.
    pub fn result(&mut self, sequence: u64) -> Option<Result<Value>> {
        self.kept.get(&sequence)?.as_ref()?;
        self.kept.remove(&sequence)?
    }

    /// Ladybird closes a tab itself when its page crashed.
    pub fn has(&self, id: &str) -> bool {
        self.windows.contains_key(id)
    }

    pub fn arrived(&self, sequence: u64) -> bool {
        self.kept.get(&sequence).is_some_and(Option::is_some)
    }

    pub fn forget(&mut self, sequence: u64) {
        if self
            .kept
            .remove(&sequence)
            .is_some_and(|result| result.is_none())
        {
            self.open.insert(sequence);
        }
    }

    /// Close a page that doesn't answer, without waiting for it. An error
    /// means that Ladybird itself is gone.
    pub fn abandon(&mut self, id: &str) -> Result<()> {
        self.window(id)
            .begin("browsingContext.close", json!({"promptUnload":false}))?;
        self.windows.remove(id);
        let anchor = self.first();
        self.window(&anchor).history()?;
        Ok(())
    }

    /// Take what Ladybird reported while nobody waited for it.
    pub fn catch_up(&mut self) -> Result<()> {
        while let Some(msg) = self.channel.read(Duration::ZERO)? {
            self.receive(msg, None)?;
        }
        Ok(())
    }

    fn receive(
        &mut self,
        msg: ipc::Message,
        expected: Option<(u32, u64)>,
    ) -> Result<Option<Value>> {
        let mut payload = msg.data.as_slice();
        if msg.endpoint == ipc::CLIENT {
            if msg.kind == ipc::CONTENT + 1 {
                let id = self
                    .dismissals
                    .remove(&msg.sequence)
                    .context("unexpected reply")?;
                if payload.first() == Some(&0)
                    && let Some(w) = self.windows.get_mut(&id)
                {
                    w.dismissed = true;
                }
                return Ok(None);
            }
            if self.open.remove(&msg.sequence) {
                return Ok(None);
            }
            if let Some(kept) = self.kept.get_mut(&msg.sequence) {
                *kept = Some(outcome(payload));
                return Ok(None);
            }
            ensure!(expected == Some((msg.kind - 1, msg.sequence)));
            return outcome(payload).map(Some);
        }
        ensure!(msg.endpoint == ipc::SERVER && msg.sequence == 0);
        let name = take(&mut payload)?;
        match msg.kind {
            ipc::NEW => {
                ensure!(self.extra.len() < 64 && !name.is_empty() && name.len() <= 128);
                self.extra.insert(name.to_owned());
            }
            ipc::CLOSED => {
                self.extra.remove(name);
                self.windows.remove(name);
            }
            ipc::EVENT => {
                let params: Value = serde_json::from_str(take(&mut payload)?)?;
                if let Some(id) = params["context"].as_str()
                    && let Some(state) = self.windows.get_mut(id)
                {
                    state.stirred = true;
                    state.event(name, &params);
                    self.follow(id)?;
                } else if let Some(id) = top(payload)
                    && let Some(state) = self.windows.get_mut(id)
                {
                    state.stirred = true;
                    state.embedded(name, params["navigation"].as_str());
                }
            }
            _ => anyhow::bail!("IPC event"),
        }
        Ok(None)
    }

    fn command(&mut self, method: &str, params: Value) -> Result<Value> {
        let mut data = Vec::new();
        string(&mut data, method)?;
        string(&mut data, &params.to_string())?;
        self.call(ipc::COMMAND, &data)
            .with_context(|| method.to_owned())
    }

    pub fn new_tab(&mut self) -> Result<String> {
        match self.tab_from_blank() {
            Err(error) if error.is::<Rejected>() || error.is::<Crashed>() => {}
            result => return result,
        }
        // The blank window can share a renderer with a page that crashed.
        // Then its click gives no activation and Ladybird blocks the new
        // window. Load the blank page again, in a new renderer, and ask once
        // more. Every other tab of the profile depends on this helper.
        let anchor = self.first();
        self.window(&anchor).command(
            "browsingContext.navigate",
            json!({"url":"about:blank","wait":"complete"}),
        )?;
        self.tab_from_blank()
    }

    fn tab_from_blank(&mut self) -> Result<String> {
        // Ladybird applies its popup policy even to browsingContext.create.
        // Route the shell's new-tab gesture to the page-free blank window.
        // Never allow popups globally or give activation to the current site.
        let anchor = self.first();
        let mut blank = self.window(&anchor);
        let mut state = blank.history()?;
        // The end of a load can come a moment after its command's answer.
        let deadline = Instant::now() + Duration::from_secs(2);
        while state.loading && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(4));
            state = blank.history()?;
        }
        ensure!(state.url == "about:blank" && !state.loading);
        ensure!(!state.crashed, Crashed);
        blank.command(
            "input.performActions",
            json!({"actions":[{
                "type":"pointer", "id":"new-tab", "actions":[
                    {"type":"pointerDown", "button":0},
                    {"type":"pointerUp", "button":0}
                ]
            }]}),
        )?;
        // A background tab is hidden in Ladybird and cannot paint. Separate
        // headless windows let both halves of a split stay visible at once.
        let tab = self.command(
            "browsingContext.create",
            json!({
                "referenceContext":self.anchor, "type":"window", "background":false
            }),
        )?;
        let id = tab["context"].as_str().context("tab")?.to_owned();
        ensure!(self.extra.remove(&id) && !self.windows.contains_key(&id));
        self.windows.insert(id.clone(), Navigation::default());
        Ok(id)
    }

    /// Ladybird reads its settings file only once. Its own settings page is
    /// the one way to change a running browser, and updates open documents.
    fn settings(&mut self) -> Result<String> {
        if let Some(id) = &self.settings
            && self.windows.contains_key(id)
        {
            return Ok(id.clone());
        }
        let id = self.new_tab()?;
        let mut page = self.window(&id);
        let opened = page
            .command(
                "browsingContext.navigate",
                json!({"url":"about:settings","wait":"complete"}),
            )
            .and_then(|_| page.evaluate(SETTINGS));
        if let Err(error) = opened {
            self.close(&id)?;
            return Err(error);
        }
        self.settings = Some(id.clone());
        Ok(id)
    }

    /// Keep that page only as long as a new address may need a switch.
    pub fn tidy(&mut self) -> Result<()> {
        let needed = self.blocking && self.rules.switched(&self.spaces());
        if needed && self.settings.is_none() && Instant::now() >= self.settle {
            self.settings()?;
        } else if !needed && let Some(id) = self.settings.take() {
            self.close(&id)?;
        }
        Ok(())
    }

    pub fn recolor(&mut self, scheme: ColorScheme) -> Result<()> {
        let id = self.settings()?;
        let changed = self.recolor_from(&id, scheme);
        self.tidy()?;
        changed
    }

    fn recolor_from(&mut self, id: &str, scheme: ColorScheme) -> Result<()> {
        let mut page = self.window(id);
        page.evaluate(&format!(
            "ladybird.sendMessage('setAppearance', {}), 0",
            ipc::appearance(scheme)
        ))?;
        // The page reports to the UI process without a reply. Keep its
        // window open until the new value has come back around.
        let deadline = Instant::now() + Duration::from_secs(2);
        while page.evaluate("matchMedia('(prefers-color-scheme: dark)').matches")?
            != (scheme == ColorScheme::Dark)
        {
            if Instant::now() >= deadline {
                return Err(Rejected.into());
            }
            std::thread::sleep(Duration::from_millis(15));
        }
        Ok(())
    }

    pub fn generation(&self, key: Key) -> Option<u64> {
        self.rules.generation(key)
    }

    /// Returns once every later request meets the new rules. False means
    /// that this Space has none now. Its pages must go, and no others.
    pub fn set_rules(&mut self, key: Key, update: RulesUpdate) -> Result<bool> {
        if Some(update.generation) <= self.generation(key) {
            return Ok(true);
        }
        let updated = self.rules.update(key, update);
        if let Some(key) = key
            && updated.is_err()
        {
            self.rules.fail(key);
            return Ok(false);
        }
        updated?;
        self.combine()?;
        Ok(true)
    }

    pub fn retire(&mut self, key: std::num::NonZeroU32) {
        self.rules.retire(key);
    }

    /// Call when a Space got its first page or lost its last one.
    pub fn combine(&mut self) -> Result<()> {
        self.sync().map_err(|_| Unusable.into())
    }

    /// Call before the page is asked for. A stricter Space that just got its
    /// first page has its way before this returns.
    pub fn visit(&mut self, id: &str, url: &str, allow: bool) -> Result<()> {
        let window = self.windows.get_mut(id).context("closed view")?;
        window.visit(url, allow);
        self.combine()
    }

    pub fn join(&mut self, id: &str, space: Space) {
        if let Some(window) = self.windows.get_mut(id) {
            window.space = Some(space);
        }
    }

    fn spaces(&self) -> BTreeSet<Space> {
        self.windows.values().filter_map(|w| w.space).collect()
    }

    /// The owner can open a malicious page once. While another Space wants
    /// filtering there, that would take it away from that Space too.
    fn unfiltered(&self, window: &Navigation, host: &str, open: &BTreeSet<Space>) -> bool {
        if !self.rules.active(host, open) {
            return true;
        }
        let mut others = open.clone();
        window.space.map(|space| others.remove(&space));
        window.allowed.as_deref() == Some(host)
            && (others.is_empty() || !self.rules.active(host, &others))
    }

    /// Ladybird compares whole hosts.
    fn targets(&self, now: &BTreeSet<String>, open: &BTreeSet<Space>) -> BTreeSet<String> {
        let mut targets = now
            .iter()
            .filter(|host| !self.rules.active(host, open))
            .cloned()
            .collect::<BTreeSet<_>>();
        for window in self.windows.values() {
            targets.extend(
                [&window.going, &window.at]
                    .into_iter()
                    .flatten()
                    .filter(|host| self.unfiltered(window, host, open))
                    .cloned(),
            );
        }
        // Every change makes Ladybird read its lists again.
        let new = self
            .rules
            .seeds(open)
            .into_iter()
            .filter(|host| !now.contains(host));
        targets.extend(new.take(NEW));
        targets
    }

    /// A page is on its way to a host that Ladybird does not know as
    /// switched off. Nobody waits for this, so it can arrive too late.
    fn follow(&mut self, id: &str) -> Result<()> {
        let Some(window) = self.windows.get(id) else {
            return Ok(());
        };
        let Some(host) = window.going.as_ref().or(window.at.as_ref()) else {
            return Ok(());
        };
        if !self.blocking
            || self.off.contains(host)
            || !self.unfiltered(window, host, &self.spaces())
        {
            return Ok(());
        }
        let host = host.clone();
        let Some(page) = self
            .settings
            .clone()
            .filter(|id| self.windows.contains_key(id))
        else {
            return Ok(());
        };
        let source = format!("{}, 0", switch(&host, false));
        self.off.insert(host);
        self.window(&page).begin(
            "script.evaluate",
            json!({"target":{"context":page},"expression":source,"awaitPromise":false}),
        )?;
        Ok(())
    }

    fn sync(&mut self) -> Result<()> {
        let open = self.spaces();
        let enabled = self.rules.enabled(&open);
        let reload = self.rules.prepare(&open)?;
        if !reload
            && enabled == self.blocking
            && (!enabled || self.targets(&self.off, &open) == self.off)
        {
            return self.tidy();
        }
        let page = self.settings()?;
        let now = self.switches(&page)?;
        let targets = self.targets(&now.disabled_sites, &open);
        let mut messages = now
            .disabled_sites
            .symmetric_difference(&targets)
            .map(|host| switch(host, now.disabled_sites.contains(host)))
            .collect::<Vec<_>>();
        if now.enabled != enabled {
            messages.push(format!(
                "ladybird.sendMessage('setContentBlockerEnabled',{enabled})"
            ));
        }
        let custom_filters = if reload {
            // Ladybird reads the files again for any changed setting, but
            // compiles them only if the whole text is different.
            let comment = match enabled {
                true => format!("! {}", self.rules.mark),
                false => String::new(),
            };
            messages.push(format!(
                "ladybird.sendMessage('setCustomContentBlockerFilters',{})",
                json!(comment)
            ));
            comment
        } else {
            now.custom_filters
        };
        for messages in messages.chunks(128) {
            self.window(&page)
                .evaluate(&format!("{}, 0", messages.join(",")))?;
        }
        let expected = Switches {
            enabled,
            disabled_sites: targets,
            custom_filters,
        };
        // Ladybird reads its lists again for every single switch.
        let deadline = Instant::now() + ipc::TIMEOUT + messages.len() as u32 * EACH;
        while self.switches(&page)? != expected {
            ensure!(Instant::now() < deadline, "settings");
            std::thread::sleep(Duration::from_millis(4));
        }
        self.blocking = enabled;
        self.off = expected.disabled_sites;
        if enabled && reload {
            self.verify(&page)?;
        }
        self.tidy()
    }

    fn switches(&mut self, page: &str) -> Result<Switches> {
        let deadline = Instant::now() + Duration::from_secs(4);
        loop {
            let state = self
                .window(page)
                .evaluate("JSON.stringify(window.mellow ?? null)")?;
            if let Some(now) = serde_json::from_str(state.as_str().context("settings")?)? {
                return Ok(now);
            }
            ensure!(Instant::now() < deadline, "settings");
            std::thread::sleep(Duration::from_millis(4));
        }
    }

    /// Ladybird only logs a list that it cannot use, and then goes on
    /// without it. Look for the last rule of the last file on a page that
    /// has no site, so that no switch can hide the answer.
    fn verify(&mut self, id: &str) -> Result<()> {
        let source = format!(
            "(() => {{ const e = document.createElement('div'); e.className = '{}'; \
             document.documentElement.append(e); \
             const hidden = getComputedStyle(e).display === 'none'; \
             e.remove(); return hidden }})()",
            self.rules.mark
        );
        let deadline = Instant::now() + Duration::from_secs(4);
        while !self
            .window(id)
            .evaluate(&source)
            .is_ok_and(|hidden| hidden == true)
        {
            ensure!(Instant::now() < deadline, Unusable);
            std::thread::sleep(Duration::from_millis(4));
        }
        Ok(())
    }

    pub fn close(&mut self, id: &str) -> Result<()> {
        self.command(
            "browsingContext.close",
            json!({"context":id,"promptUnload":false}),
        )?;
        self.windows.remove(id);
        Ok(())
    }

    pub fn close_extra(&mut self) -> Result<bool> {
        let ids = std::mem::take(&mut self.extra);
        let blocked = !ids.is_empty();
        for id in ids {
            if let Err(e) = self.close(&id)
                && !e.is::<Rejected>()
            {
                return Err(e);
            }
        }
        Ok(blocked)
    }

    pub fn window<'a>(&'a mut self, id: &'a str) -> Window<'a> {
        Window { browser: self, id }
    }
}

/// The window that an event of a document inside a page belongs to. It
/// follows the event: a count and the first ID of the top-level pages.
fn top(mut payload: &[u8]) -> Option<&str> {
    let count = u32::from_le_bytes(payload.split_off(..4)?.try_into().ok()?);
    (count == 1).then(|| take(&mut payload).ok()).flatten()
}

fn outcome(payload: &[u8]) -> Result<Value> {
    let Some((&status, rest)) = payload.split_first() else {
        anyhow::bail!("IPC reply")
    };
    if status == 1 {
        // Error data and stack traces can contain private text.
        return Err(Rejected.into());
    }
    ensure!(status == 0);
    Ok(serde_json::from_str(take(&mut &rest[..])?)?)
}

impl Window<'_> {
    // The BiDi "none" wait still waits for a response to commit. Use
    // browser-UI navigation so Back, Stop and other tabs stay responsive.
    pub fn load(&mut self, url: &str) -> Result<()> {
        ensure!(web_url(url));
        let mut request = Vec::new();
        string(&mut request, self.id)?;
        string(&mut request, url)?;
        request.push(0); // URL::URL has no blob URL entry.
        self.browser.call(ipc::LOAD, &request)?;
        Ok(())
    }

    pub fn refresh(&mut self) -> Result<()> {
        let mut request = Vec::new();
        string(&mut request, self.id)?;
        self.browser.call(ipc::REFRESH, &request)?;
        Ok(())
    }

    pub fn history(&mut self) -> Result<State> {
        let mut request = Vec::new();
        string(&mut request, self.id)?;
        let data = self.browser.call(ipc::HISTORY, &request)?;
        self.browser
            .windows
            .get_mut(self.id)
            .context("closed view")?
            .state(&data["ui"])
    }

    pub fn command(&mut self, method: &str, mut params: Value) -> Result<Value> {
        params["context"] = Value::String(self.id.to_owned());
        self.browser.command(method, params)
    }

    /// The sign-in form that has focus, as the browser itself sees it.
    pub fn sign_in(&mut self) -> Result<Option<crate::forms::Seen>> {
        ensure!(self.browser.fills);
        let mut request = Vec::new();
        string(&mut request, self.id)?;
        match self.browser.call(ipc::FORMS, &request) {
            Ok(data) => Ok(crate::forms::Seen::parse(&data)),
            Err(error) if error.is::<Rejected>() => Ok(None),
            Err(error) => Err(error),
        }
    }

    /// One write, which the browser binds to the form it reported. The
    /// values go nowhere else, and no answer repeats one.
    pub fn fill(
        &mut self,
        seen: &crate::forms::Seen,
        values: &[&[u8]],
    ) -> Result<Result<(), Reason>> {
        ensure!(self.browser.fills);
        let wanted = values.iter().filter(|value| !value.is_empty()).count() as u64;
        let request = seen.request(self.id, values)?;
        if request.len() > 60_000 {
            return Ok(Err(Reason::Unsupported));
        }
        match self.browser.call(ipc::FILL, &request) {
            Ok(data) => Ok(crate::forms::outcome(&data, wanted)),
            // The window is gone, so nothing was written.
            Err(error) if error.is::<Rejected>() => Ok(Err(Reason::Stale)),
            // No answer in time. The write may still happen.
            Err(error) if error.is::<Frozen>() => Ok(Err(Reason::Partial)),
            Err(error) => Err(error),
        }
    }

    /// Send this without waiting for its end. See [`Browser::finish`].
    pub fn begin(&mut self, method: &str, mut params: Value) -> Result<u64> {
        params["context"] = Value::String(self.id.to_owned());
        let mut data = Vec::new();
        string(&mut data, method)?;
        string(&mut data, &params.to_string())?;
        let sequence = self.browser.send(ipc::COMMAND, &data)?;
        self.browser.open.insert(sequence);
        Ok(sequence)
    }

    /// Send this now and ask for its [`Browser::result`] later.
    pub fn keep(&mut self, method: &str, params: Value) -> Result<u64> {
        let sequence = self.begin(method, params)?;
        self.browser.open.remove(&sequence);
        self.browser.kept.insert(sequence, None);
        Ok(sequence)
    }

    pub fn release(&mut self) -> Result<()> {
        self.command("input.releaseActions", json!({}))?;
        Ok(())
    }

    /// The frames directly in this document, wherever their elements are.
    pub fn children(&mut self) -> Result<Vec<String>> {
        let tree = self.browser.command(
            "browsingContext.getTree",
            json!({"root":self.id,"maxDepth":1}),
        )?;
        Ok(tree["contexts"][0]["children"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|child| child["context"].as_str().map(str::to_owned))
            .take(256)
            .collect())
    }

    /// The address as the browser has it, never as the page says it.
    pub fn address(&mut self) -> Result<Option<String>> {
        let tree = self.browser.command(
            "browsingContext.getTree",
            json!({"root":self.id,"maxDepth":0}),
        )?;
        Ok(tree["contexts"][0]["url"].as_str().map(str::to_owned))
    }

    /// Call a function with one element. It runs in the page's own world.
    pub fn command_in_page(&mut self, function: &str, element: &str) -> Result<()> {
        self.browser.command(
            "script.callFunction",
            json!({
                "functionDeclaration":function,"awaitPromise":false,
                "target":{"context":self.id},"arguments":[{"sharedId":element}]
            }),
        )?;
        Ok(())
    }

    /// Call a function with what is wanted from some elements, and the
    /// elements. It runs in the page's own world.
    pub fn ask_page(&mut self, function: &str, wanted: &[&str], all: &[&str]) -> Result<Value> {
        let wanted = wanted
            .iter()
            .map(|wanted| json!({"type":"string","value":wanted}))
            .collect::<Vec<_>>();
        let mut arguments = vec![json!({"type":"array","value":wanted})];
        arguments.extend(all.iter().map(|id| json!({"sharedId":id})));
        let result = self.browser.command(
            "script.callFunction",
            json!({
                "functionDeclaration":function,"awaitPromise":false,
                "target":{"context":self.id},"arguments":arguments
            }),
        )?;
        if result["type"] != "success" {
            return Err(Rejected.into());
        }
        Ok(result["result"]["value"].clone())
    }

    pub fn evaluate(&mut self, source: &str) -> Result<Value> {
        let result = self
            .browser
            .command("script.evaluate", self.evaluation(source))?;
        evaluated(result)
    }

    fn evaluation(&self, source: &str) -> Value {
        json!({"target":{"context":self.id},"expression":source,"awaitPromise":false})
    }

    /// Like [`Window::evaluate`], for a [`Browser::result`] that is taken
    /// through [`evaluated`] later. A busy page holds up nothing else.
    pub fn keep_evaluation(&mut self, source: &str) -> Result<u64> {
        let params = self.evaluation(source);
        self.keep("script.evaluate", params)
    }
}

/// What a script returned, if the page ran it.
pub fn evaluated(result: Value) -> Result<Value> {
    if result["type"] != "success" {
        return Err(Rejected.into());
    }
    Ok(result["result"]["value"].clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hop(count: u64, method: &str, status: u16) -> Value {
        json!({"redirectCount":count,"request":{"request":"one","url":"https://site.test/","method":method},"response":{"status":status}})
    }

    #[test]
    fn every_redirect_must_belong_to_one_continuous_get_request() {
        let next = |chain: GetChain| chain.response(&hop(1, "GET", 200));
        let first = || GetChain::default().response(&hop(0, "GET", 302)).unwrap();
        assert_eq!(
            next(first()).unwrap().destination.as_deref(),
            Some("https://site.test/")
        );
        assert!(next(GetChain::default()).is_none());
        assert!(GetChain::default().response(&hop(0, "POST", 303)).is_none());
        assert!(first().response(&hop(1, "POST", 307)).is_none());
        assert!(first().response(&hop(2, "GET", 200)).is_none());
        let mut other = hop(1, "GET", 200);
        other["request"]["request"] = json!("two");
        assert!(first().response(&other).is_none());
        assert!(next(GetChain::default().response(&hop(0, "GET", 200)).unwrap()).is_none());
    }

    fn stop(nav: &mut Navigation, id: &str, url: &str) {
        nav.event(
            "browsingContext.navigationStarted",
            &json!({"navigation":id, "url":url}),
        );
        nav.event(
            "network.fetchError",
            &json!({"navigation":id, "errorText":"Request was blocked", "request":{"url":url}}),
        );
        nav.event(
            "browsingContext.navigationFailed",
            &json!({"navigation":id, "url":url}),
        );
    }

    fn commit(nav: &mut Navigation, id: &str, url: &str) {
        nav.event(
            "browsingContext.navigationCommitted",
            &json!({"navigation":id, "url":url}),
        );
    }

    #[test]
    fn a_late_error_page_does_not_use_up_the_one_visit_the_owner_confirmed() {
        let evil = "http://evil.localhost:8000/";
        let host = Some("evil.localhost".to_owned());
        let mut nav = Navigation::default();
        stop(&mut nav, "first", evil);
        // The owner opens the page before Ladybird shows its error page.
        nav.visit(evil, true);
        commit(&mut nav, "error", ERROR_PAGE);
        assert_eq!((&nav.allowed, &nav.going, &nav.at), (&host, &host, &None));
        nav.event(
            "browsingContext.navigationStarted",
            &json!({"navigation":"second", "url":evil}),
        );
        commit(&mut nav, "second", evil);
        assert_eq!((&nav.allowed, &nav.at), (&host, &host));
        // Once only, and only there.
        commit(&mut nav, "third", "http://news.localhost:8000/");
        assert_eq!(nav.allowed, None);
    }

    #[test]
    fn an_error_page_for_the_confirmed_visit_itself_ends_it() {
        let evil = "http://evil.localhost:8000/";
        // In time: the error page is there before the owner opens the page.
        let mut nav = Navigation::default();
        stop(&mut nav, "first", evil);
        commit(&mut nav, "error", ERROR_PAGE);
        nav.visit(evil, true);
        stop(&mut nav, "second", evil);
        commit(&mut nav, "error2", ERROR_PAGE);
        assert_eq!((&nav.allowed, &nav.going), (&None, &None));
        // Late, but the confirmed visit is stopped as well. Only the first
        // error page is excused, whether it still comes or not.
        for both in [false, true] {
            let mut nav = Navigation::default();
            stop(&mut nav, "first", evil);
            nav.visit(evil, true);
            if both {
                commit(&mut nav, "error", ERROR_PAGE);
            }
            stop(&mut nav, "second", evil);
            commit(&mut nav, "error2", ERROR_PAGE);
            assert_eq!((&nav.allowed, &nav.going), (&None, &None), "{both}");
        }
        // Any other page that comes first ends it too.
        let mut nav = Navigation::default();
        stop(&mut nav, "first", evil);
        nav.visit(evil, true);
        commit(&mut nav, "other", "http://news.localhost:8000/");
        assert_eq!(nav.allowed, None);
        commit(&mut nav, "error", ERROR_PAGE);
        assert_eq!((&nav.allowed, &nav.going), (&None, &None));
    }

    #[test]
    fn a_picture_waits_only_for_embedded_documents_that_are_loading() {
        let mut nav = Navigation::default();
        assert!(!nav.embedding());
        nav.embedded("browsingContext.navigationStarted", Some("one"));
        nav.embedded("network.responseStarted", Some("one"));
        assert!(nav.embedding());
        // Just after it came, the page lays itself out again.
        nav.embedded("browsingContext.load", Some("one"));
        assert!(nav.embedding());
        nav.embedded = Some(Instant::now() - EMBEDDED);
        assert!(!nav.embedding());
        // One that never ends holds up nothing for long, and neither does
        // one of the page before.
        nav.embedding.insert("slow".into(), Instant::now() - EMBEDS);
        assert!(!nav.embedding());
        nav.embedded("browsingContext.navigationStarted", Some("two"));
        commit(&mut nav, "next", "http://news.localhost:8000/");
        assert!(!nav.embedding());
        // Only so many are followed, and only with an ID from the browser.
        for n in 0..EMBEDDING + 9 {
            nav.embedded("browsingContext.navigationStarted", Some(&n.to_string()));
        }
        nav.embedded("browsingContext.navigationStarted", None);
        assert_eq!(nav.embedding.len(), EMBEDDING);
    }

    #[test]
    fn an_event_inside_a_page_names_one_window() {
        let mut one = 1u32.to_le_bytes().to_vec();
        string(&mut one, "window").unwrap();
        one.extend_from_slice(&0u32.to_le_bytes());
        assert_eq!(top(&one), Some("window"));
        let mut two = 2u32.to_le_bytes().to_vec();
        string(&mut two, "window").unwrap();
        string(&mut two, "other").unwrap();
        assert_eq!(top(&two), None);
        assert_eq!(top(&0u32.to_le_bytes()), None);
        assert_eq!(top(&one[..7]), None);
        assert_eq!(top(&[]), None);
    }

    #[test]
    fn a_later_get_cannot_repair_a_broken_chain() {
        let mut nav = Navigation::default();
        let data = json!({"navigation":"n", "url":"https://site.test/"});
        nav.event("browsingContext.navigationStarted", &data);
        for mut response in [hop(0, "POST", 303), hop(0, "GET", 302), hop(1, "GET", 200)] {
            response["navigation"] = json!("n");
            nav.event("network.responseStarted", &response);
        }
        nav.event("browsingContext.navigationCommitted", &data);
        assert_eq!(
            nav.commit.unwrap(),
            ("https://site.test/".to_owned(), false)
        );
    }
}
