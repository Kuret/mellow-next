//! Native browser commands and replies for the pinned Ladybird build.
//! Events can arrive while a different tab is waiting for its reply.
use crate::ipc::{self, Channel, string, take};
use anyhow::{Context, Result, ensure};
use mellow_surface::{ColorScheme, unsafe_text, web_url};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::time::{Duration, Instant};

pub const CHECK_DIALOG: Duration = Duration::from_millis(220);

#[derive(Debug)]
pub struct Rejected;

impl std::fmt::Display for Rejected {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Ladybird command")
    }
}

impl std::error::Error for Rejected {}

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
}

impl Navigation {
    fn event(&mut self, name: &str, data: &Value) {
        let id = data["navigation"].as_str();
        let url = data["url"].as_str().unwrap_or_default();
        match name {
            "browsingContext.navigationStarted" => {
                self.pending = id.map(str::to_owned);
                self.chain = Some(GetChain::default());
                self.failed = false;
                self.leaving = true;
            }
            "network.responseStarted" if id.is_some() && self.pending.as_deref() == id => {
                self.chain = self.chain.take().and_then(|chain| chain.response(data));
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
                self.leaving = false;
                self.stamp = self.stamp.wrapping_add(1);
                self.committed = self.stamp;
                self.failed = !web_url(url);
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
                }
            }
            _ => {}
        }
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
            stamp: self.stamp,
            committed: self.committed,
            leaving: self.leaving,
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
    pub stamp: u64,
    pub committed: u64,
    pub leaving: bool,
}

pub struct Browser {
    channel: Channel,
    sequence: u64,
    dismissals: BTreeMap<u64, String>,
    /// Commands that nobody waits for. Only one of them runs in each window.
    open: BTreeSet<u64>,
    windows: BTreeMap<String, Navigation>,
    anchor: String,
    extra: BTreeSet<String>,
}

pub struct Window<'a> {
    pub browser: &'a mut Browser,
    pub id: &'a str,
}

impl Browser {
    pub fn start(profile: bool) -> Result<Self> {
        let channel = Channel::start(profile)?;
        let msg = channel.read(ipc::TIMEOUT)?.context("browser startup")?;
        ensure!((msg.endpoint, msg.kind, msg.sequence) == (ipc::SERVER, ipc::NEW, 0));
        let anchor = take(&mut &msg.data[..])?.to_owned();
        ensure!(!anchor.is_empty() && anchor.len() <= 128);
        let mut browser = Self {
            channel,
            sequence: 0,
            dismissals: BTreeMap::new(),
            open: BTreeSet::new(),
            windows: [(anchor.clone(), Navigation::default())].into(),
            anchor,
            extra: BTreeSet::new(),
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
        ];
        let mut data = (events.len() as u32).to_le_bytes().to_vec();
        for name in events {
            string(&mut data, name)?;
        }
        data.extend_from_slice(&0u32.to_le_bytes()); // no per-context filters
        browser.channel.send(ipc::SUBSCRIBE, 0, &data)?;
        Ok(browser)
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
            ensure!(now < deadline, "browser reply");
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
            let Some(msg) = self.channel.read(wait.saturating_duration_since(now))? else {
                continue;
            };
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
                    continue;
                }
                if msg.kind == ipc::COMMAND + 1 && self.open.remove(&msg.sequence) {
                    continue;
                }
                ensure!(msg.sequence == sequence && msg.kind == kind + 1);
                let Some((&status, rest)) = payload.split_first() else {
                    anyhow::bail!("IPC reply")
                };
                if status == 1 {
                    // Error data and stack traces can contain private text.
                    return Err(Rejected.into());
                }
                ensure!(status == 0);
                return Ok(serde_json::from_str(take(&mut &rest[..])?)?);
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
                    if let Some(state) = params["context"]
                        .as_str()
                        .and_then(|id| self.windows.get_mut(id))
                    {
                        state.event(name, &params);
                    }
                }
                _ => anyhow::bail!("IPC event"),
            }
        }
    }

    fn command(&mut self, method: &str, params: Value) -> Result<Value> {
        let mut data = Vec::new();
        string(&mut data, method)?;
        string(&mut data, &params.to_string())?;
        self.call(ipc::COMMAND, &data)
            .with_context(|| method.to_owned())
    }

    pub fn new_tab(&mut self) -> Result<String> {
        // Ladybird applies its popup policy even to browsingContext.create.
        // Route the shell's new-tab gesture to the page-free blank window.
        // Never allow popups globally or give activation to the current site.
        let anchor = self.first();
        let mut blank = self.window(&anchor);
        let state = blank.history()?;
        ensure!(state.url == "about:blank" && !state.failed && !state.loading);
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
    pub fn recolor(&mut self, scheme: ColorScheme) -> Result<()> {
        let id = self.new_tab()?;
        let changed = self.recolor_from(&id, scheme);
        self.close(&id)?;
        changed
    }

    fn recolor_from(&mut self, id: &str, scheme: ColorScheme) -> Result<()> {
        let mut page = self.window(id);
        page.command(
            "browsingContext.navigate",
            json!({"url":"about:settings","wait":"complete"}),
        )?;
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
        let result = self.browser.command(
            "script.evaluate",
            json!({
                "target":{"context":self.id},"expression":source,"awaitPromise":false
            }),
        )?;
        if result["type"] != "success" {
            return Err(Rejected.into());
        }
        Ok(result["result"]["value"].clone())
    }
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
