//! Joins the DevTools in a docked view to the page that they inspect. CEF
//! opens DevTools only in a window, so the dock loads the same frontend from
//! inside Chromium in an off-screen browser. Its protocol messages travel
//! over the debugger client of that browser to a session of their own on the
//! page. No port is opened, and no other observer on the page sees them.
use super::{
    devtools::{Observing, call, send},
    *,
};
use serde_json::{Value, json};
use std::collections::BTreeSet;

pub(super) const BLANK: &str = "about:blank";
pub(super) const FRONTEND: &str = "devtools://devtools/bundled/devtools_app.html?can_dock=true";
const BINDING: &str = "mellowToolsSend";

// Chromium may give a devtools: document the host of a DevTools window,
// which can open tabs, windows and file dialogs and which has no page to
// talk to here. The frontend gets this one instead, which can only send
// protocol messages, and nothing can replace it. The frontend fills in the
// rest with its own harmless versions: settings in the storage of the
// document, menus drawn in the document.
//
// The document counts as joined only when the binding was there from its
// start, so that none of the frontend's messages is lost.
const SCRIPT: &str = r#"(() => {
  if (location.protocol !== "devtools:") {
    return;
  }
  const nothing = () => {};
  // Mellow composites the live page beside this browser. The frontend
  // should draw only the inspector, not a second, empty page viewport.
  const toolsOnly = () => globalThis.Emulation?.AdvancedApp?.instance()?.updateForUndocked();
  const host = {
    isHostedMode: () => false,
    sendMessageToBackend: message => globalThis.mellowToolsSend(message),
    openInNewTab: nothing,
    openSearchResultsInNewTab: nothing,
    showItemInFolder: nothing,
    bringToFront: nothing,
    getPreferences: done => {
      const prefs = {...localStorage};
      if (!['"left"', '"right"', '"bottom"'].includes(prefs.currentDockState)) {
        prefs.currentDockState = '"bottom"';
      }
      done(prefs);
    },
    closeWindow: () => globalThis.mellowToolsSend("close"),
    setIsDocked: (docked, done) => {
      const side = ["left", "right", "bottom"].find(s => document.body.classList.contains(s));
      if (side) globalThis.mellowToolsSend(side);
      else if (!docked) globalThis.mellowToolsSend("undock");
      setTimeout(() => { done(); toolsOnly(); }, 0);
    },
    setInspectedPageBounds: () => setTimeout(toolsOnly, 0),
    save: nothing,
    append: nothing,
    close: nothing,
    recordCountHistogram: nothing,
    recordEnumeratedHistogram: nothing,
    recordPerformanceHistogram: nothing,
    recordPerformanceHistogramMedium: nothing,
    recordUserMetricsAction: nothing,
    recordNewBadgeUsage: nothing,
  };
  Object.defineProperty(globalThis, "InspectorFrontendHost", {
    enumerable: true,
    get: () => host,
    set: nothing,
  });
  globalThis.mellowToolsJoined = typeof globalThis.mellowToolsSend === "function";
})()"#;
const JOINED: &str = "location.href + ' ' + !!globalThis.mellowToolsJoined";

/// Numbers for what the dock itself asks in the session of the frontend.
/// The frontend counts up from one.
const OWN: i64 = 2_000_000_000;

/// The frontend may reach the page, its frames and its workers. These would
/// reach the other tabs of the process, or the process itself.
fn beyond(method: &str) -> bool {
    method.starts_with("Browser.")
        || matches!(
            method,
            "Target.attachToTarget"
                | "Target.attachToBrowserTarget"
                | "Target.sendMessageToTarget"
                | "Target.getTargets"
                | "Target.createTarget"
                | "Target.closeTarget"
                | "Target.activateTarget"
                | "Target.exposeDevToolsProtocol"
                | "Target.getBrowserContexts"
                | "Target.createBrowserContext"
                | "Target.disposeBrowserContext"
        )
}

/// The frontend asks for these at its start. It gets an empty answer, and
/// never hears of another tab or looks for a debugger on the network.
fn quiet(method: &str) -> bool {
    matches!(
        method,
        "Target.setDiscoverTargets" | "Target.setRemoteLocations"
    )
}

#[derive(Debug, PartialEq)]
enum Out {
    /// To the page, over the client of the tools.
    Page(String),
    /// To the frontend.
    Frontend(Value),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Command {
    Close,
    Undock,
    Side(super::inspector::Side),
}

#[derive(Default)]
struct Link {
    /// The page, as the debugger names it.
    target: Option<String>,
    attach: Option<i32>,
    /// The session of the frontend on the page.
    session: Option<String>,
    /// Sessions that the frontend opened from its own: frames and workers.
    children: BTreeSet<String>,
    /// The frontend asked for the overlay, and then got its answer. Only
    /// from then on does it show an element that the page points out.
    overlay: Option<i64>,
    listening: bool,
    point: Option<(i32, i32)>,
    asked: i64,
    /// The session is there. The frontend can load.
    load: bool,
    /// Asked whether the script ran in the frontend that just loaded.
    check: Option<i32>,
    reloads: u8,
    /// The frontend sent its first message.
    joined: bool,
    failed: bool,
    command: Option<Command>,
}

impl Link {
    fn locate(&mut self) -> Option<Out> {
        if !self.listening {
            return None;
        }
        let session = self.session.clone()?;
        let (x, y) = self.point.take()?;
        self.asked += 1;
        Some(Out::Page(
            json!({
                "id": OWN + self.asked, "sessionId": session, "method": "DOM.getNodeForLocation",
                "params": {"x": x, "y": y, "includeUserAgentShadowDOM": false}
            })
            .to_string(),
        ))
    }

    /// A message of the frontend, for its own session or one below it.
    fn forward(&mut self, mut message: Value) -> Option<Out> {
        let own = self.session.clone()?;
        let id = message["id"].as_i64().filter(|id| (0..OWN).contains(id))?;
        let method = message["method"].as_str()?.to_owned();
        self.joined = true;
        let session = match message["sessionId"].as_str() {
            None => None,
            Some(session) if self.children.contains(session) => Some(session.to_owned()),
            // Never the session of the dock, with its reach over the process.
            Some(_) => return None,
        };
        if beyond(&method) || quiet(&method) {
            let mut answer = if quiet(&method) {
                json!({"id": id, "result": {}})
            } else {
                json!({"id": id, "error": {"code": -32601, "message": "Not available in docked tools."}})
            };
            if let Some(session) = session {
                answer["sessionId"] = session.into();
            }
            return Some(Out::Frontend(answer));
        }
        if session.is_none() {
            message["sessionId"] = own.into();
            if method == "Overlay.enable" {
                self.overlay = Some(id);
            }
        }
        Some(Out::Page(message.to_string()))
    }

    /// A message from the page, for the frontend and once for the dock.
    fn receive(&mut self, mut message: Value) -> Vec<Out> {
        let Some(from) = message["sessionId"].as_str().map(str::to_owned) else {
            return vec![];
        };
        let own = self.session.as_deref() == Some(&from);
        if !own && !self.children.contains(&from) {
            return vec![];
        }
        let child = message["params"]["sessionId"].as_str();
        match (message["method"].as_str(), child) {
            (Some("Target.attachedToTarget"), Some(child)) if self.children.len() < 4096 => {
                self.children.insert(child.to_owned());
            }
            (Some("Target.detachedFromTarget"), Some(child)) => {
                self.children.remove(child);
            }
            _ => {}
        }
        if !own {
            return vec![Out::Frontend(message)];
        }
        message.as_object_mut().unwrap().remove("sessionId");
        let Some(id) = message["id"].as_i64() else {
            return vec![Out::Frontend(message)];
        };
        if id >= OWN {
            // The answer to the dock's own question: where the pointer was.
            let node = message["result"]["backendNodeId"].as_i64();
            return node
                .filter(|_| id == OWN + self.asked)
                .map(|node| {
                    Out::Frontend(json!({
                        "method": "Overlay.inspectNodeRequested", "params": {"backendNodeId": node}
                    }))
                })
                .into_iter()
                .collect();
        }
        let mut out = vec![Out::Frontend(message)];
        if self.overlay == Some(id) {
            self.overlay = None;
            self.listening = true;
            out.extend(self.locate());
        }
        out
    }
}

// On the page: only to learn its name.
wrap_dev_tools_message_observer! {
    struct Name {
        id: i32,
        link: Arc<Mutex<Link>>,
    }
    impl DevToolsMessageObserver {
        fn on_dev_tools_message(&self, _browser: Option<&mut Browser>, message: Option<&[u8]>) -> i32 {
            let _observing = Observing::new();
            if let Some(Ok(message)) = message.map(serde_json::from_slice::<Value>)
                && message["id"] == self.id
                && message.get("sessionId").is_none()
            {
                let mut link = self.link.lock().unwrap();
                match message["result"]["targetInfo"]["targetId"].as_str() {
                    Some(target) => link.target = Some(target.to_owned()),
                    None => link.failed = true,
                }
            }
            1
        }
    }
}

// On the browser that shows the frontend.
wrap_dev_tools_message_observer! {
    struct Relay {
        link: Arc<Mutex<Link>>,
    }
    impl DevToolsMessageObserver {
        fn on_dev_tools_message(&self, browser: Option<&mut Browser>, message: Option<&[u8]>) -> i32 {
            let _observing = Observing::new();
            let Some(browser) = browser else { return 1 };
            let (Some(host), Some(frame)) = (browser.host(), browser.main_frame()) else {
                return 1;
            };
            let Some(Ok(message)) = message.map(serde_json::from_slice::<Value>) else {
                return 1;
            };
            let mut link = self.link.lock().unwrap();
            let mut out = vec![];
            if message.get("sessionId").is_some() {
                out = link.receive(message);
            } else if message["method"] == "Runtime.bindingCalled" {
                let params = &message["params"];
                if params["name"] == BINDING && let Some(payload) = params["payload"].as_str() {
                    use super::inspector::Side;
                    match payload {
                        "close" => link.command = Some(Command::Close),
                        "undock" => link.command = Some(Command::Undock),
                        "left" => link.command = Some(Command::Side(Side::Left)),
                        "right" => link.command = Some(Command::Side(Side::Right)),
                        "bottom" => link.command = Some(Command::Side(Side::Bottom)),
                        _ => if let Ok(sent) = serde_json::from_str(payload) { out.extend(link.forward(sent)); },
                    }
                }
            } else if message["method"] == "Page.loadEventFired" {
                let ask = json!({"expression": JOINED, "returnByValue": true});
                link.check = Some(call(&host, "", "Runtime.evaluate", ask));
            } else if link.check.is_some_and(|id| message["id"] == id) {
                link.check = None;
                // The script or the binding can miss the first document of
                // a new process. Neither misses the next one in that process.
                if message["result"]["result"]["value"] == format!("{FRONTEND} false") {
                    link.reloads += 1;
                    match link.reloads {
                        ..=3 => drop(call(&host, "", "Page.reload", json!({}))),
                        _ => link.failed = true,
                    }
                }
            } else if link.attach.is_some_and(|id| message["id"] == id) {
                link.attach = None;
                match message["result"]["sessionId"].as_str() {
                    // A navigation tells this observer at once, and it is busy.
                    Some(session) => {
                        link.session = Some(session.to_owned());
                        link.load = true;
                    }
                    None => link.failed = true,
                }
            }
            drop(link);
            for out in out {
                match out {
                    Out::Page(message) => send(&host, message),
                    Out::Frontend(message) => {
                        let source =
                            format!("globalThis.InspectorFrontendAPI?.dispatchMessage({message})");
                        frame.execute_java_script(Some(&CefString::from(source.as_str())), None, 0);
                    }
                }
            }
            1
        }
    }
}

pub(super) struct Bridge {
    link: Arc<Mutex<Link>>,
    pub browser: Browser,
    pub host: BrowserHost,
    opened: Instant,
    name: Option<Registration>,
    _relay: Option<Registration>,
}

impl Bridge {
    pub fn take_command(&self) -> Option<Command> {
        self.link.lock().unwrap().command.take()
    }
    /// Before the frontend loads: its binding, and the name of the page.
    pub fn new(owner: &BrowserHost, browser: Browser) -> Option<Self> {
        let host = browser.host()?;
        let link = Arc::new(Mutex::new(Link::default()));
        let relay = host.add_dev_tools_message_observer(Some(&mut Relay::new(link.clone())))?;
        // Without the first the script would never run.
        call(&host, "", "Page.enable", json!({}));
        call(&host, "", "Runtime.enable", json!({}));
        call(&host, "", "Runtime.addBinding", json!({"name": BINDING}));
        call(
            &host,
            "",
            "Page.addScriptToEvaluateOnNewDocument",
            json!({"source": SCRIPT}),
        );
        // The observer has to be there before the answer can be.
        let id = devtools::next_id();
        let name = owner.add_dev_tools_message_observer(Some(&mut Name::new(id, link.clone())))?;
        send(
            owner,
            json!({"id": id, "method": "Target.getTargetInfo", "params": {}}).to_string(),
        );
        Some(Self {
            link,
            browser,
            host,
            opened: Instant::now(),
            name: Some(name),
            _relay: Some(relay),
        })
    }

    /// Returns false once the page can't be reached.
    pub fn tick(&mut self) -> bool {
        let (target, load, lost) = {
            let mut link = self.link.lock().unwrap();
            let late = !link.joined && self.opened.elapsed() > Duration::from_secs(8);
            (
                link.target.take(),
                std::mem::take(&mut link.load),
                link.failed || late,
            )
        };
        if let Some(target) = target {
            self.name = None;
            // Chromium can answer before a call returns. This sends the
            // call later, when the observer knows its number.
            let _later = Observing::new();
            let id = call(
                &self.host,
                "",
                "Target.attachToTarget",
                json!({"targetId": target, "flatten": true}),
            );
            self.link.lock().unwrap().attach = Some(id);
        }
        if load && let Some(frame) = self.browser.main_frame() {
            frame.load_url(Some(&CefString::from(FRONTEND)));
        }
        !lost
    }

    /// Show the element at this place of the page, in its own pixels.
    pub fn inspect(&self, x: i32, y: i32) {
        let mut link = self.link.lock().unwrap();
        link.point = Some((x, y));
        let ask = link.locate();
        drop(link);
        if let Some(Out::Page(message)) = ask {
            send(&self.host, message);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn joined() -> Link {
        Link {
            session: Some("own".into()),
            ..Default::default()
        }
    }

    #[test]
    fn the_frontend_reaches_only_its_page_and_what_is_below_it() {
        let mut link = Link::default();
        let enable = json!({"id": 1, "method": "DOM.enable", "params": {}});
        // Nothing goes anywhere before the session is there.
        assert_eq!(link.forward(enable.clone()), None);
        let mut link = joined();
        let Some(Out::Page(sent)) = link.forward(enable) else {
            panic!()
        };
        let sent: Value = serde_json::from_str(&sent).unwrap();
        assert_eq!(sent["sessionId"], "own");
        assert!(link.joined);
        // A session that the page never announced, such as the dock's own.
        let stray = json!({"id": 2, "method": "DOM.enable", "sessionId": "other"});
        assert_eq!(link.forward(stray.clone()), None);
        let attached = json!({
            "sessionId": "own", "method": "Target.attachedToTarget",
            "params": {"sessionId": "other", "targetInfo": {"type": "iframe"}}
        });
        assert_eq!(link.receive(attached).len(), 1);
        let Some(Out::Page(sent)) = link.forward(stray.clone()) else {
            panic!()
        };
        assert_eq!(serde_json::from_str::<Value>(&sent).unwrap(), stray);
        let detached = json!({
            "sessionId": "own", "method": "Target.detachedFromTarget",
            "params": {"sessionId": "other"}
        });
        link.receive(detached);
        assert_eq!(link.forward(stray), None);
        // Neither the numbers of the dock nor anything without one.
        for bad in [
            json!({"id": OWN + 1, "method": "DOM.enable"}),
            json!({"id": -1, "method": "DOM.enable"}),
            json!({"method": "DOM.enable"}),
            json!({"id": 3}),
            json!("DOM.enable"),
        ] {
            assert_eq!(link.forward(bad), None);
        }
    }

    #[test]
    fn other_tabs_and_the_process_stay_out_of_reach() {
        let mut link = joined();
        for method in [
            "Target.attachToTarget",
            "Target.getTargets",
            "Target.createTarget",
            "Target.exposeDevToolsProtocol",
            "Browser.close",
        ] {
            let asked = json!({"id": 7, "method": method, "params": {"targetId": "tab"}});
            let Some(Out::Frontend(answer)) = link.forward(asked) else {
                panic!("{method}")
            };
            assert_eq!(answer["id"], 7);
            assert!(answer["error"].is_object() && answer.get("sessionId").is_none());
        }
        for method in ["Target.setDiscoverTargets", "Target.setRemoteLocations"] {
            let asked = json!({"id": 8, "method": method, "params": {"discover": true}});
            assert_eq!(
                link.forward(asked),
                Some(Out::Frontend(json!({"id": 8, "result": {}})))
            );
        }
        for method in ["Target.setAutoAttach", "Target.getTargetInfo", "DOM.enable"] {
            let asked = json!({"id": 9, "method": method});
            assert!(matches!(link.forward(asked), Some(Out::Page(_))));
        }
        // Messages of other sessions on the tools' client never get in.
        let foreign = json!({"sessionId": "tab", "method": "Page.frameNavigated", "params": {}});
        assert!(link.receive(foreign).is_empty());
        assert!(
            link.receive(json!({"method": "Page.loadEventFired"}))
                .is_empty()
        );
    }

    #[test]
    fn an_element_is_pointed_out_once_the_frontend_listens() {
        let mut link = joined();
        link.point = Some((91, 82));
        assert_eq!(link.locate(), None);
        let enable = json!({"id": 4, "method": "Overlay.enable"});
        assert!(matches!(link.forward(enable), Some(Out::Page(_))));
        let out = link.receive(json!({"id": 4, "result": {}, "sessionId": "own"}));
        assert_eq!(out[0], Out::Frontend(json!({"id": 4, "result": {}})));
        let Out::Page(ask) = &out[1] else { panic!() };
        let ask: Value = serde_json::from_str(ask).unwrap();
        assert_eq!(ask["method"], "DOM.getNodeForLocation");
        assert_eq!(ask["params"]["x"], 91);
        assert_eq!(ask["id"], OWN + 1);
        assert_eq!(ask["sessionId"], "own");
        // The frontend sees the element, never the dock's own answer.
        let answer = json!({"id": OWN + 1, "sessionId": "own", "result": {"backendNodeId": 12}});
        assert_eq!(
            link.receive(answer.clone()),
            [Out::Frontend(json!({
                "method": "Overlay.inspectNodeRequested", "params": {"backendNodeId": 12}
            }))]
        );
        // An answer that a newer question replaced, and one without an element.
        link.asked += 1;
        assert!(link.receive(answer).is_empty());
        let missed = json!({"id": OWN + 2, "sessionId": "own", "error": {"code": -32000}});
        assert!(link.receive(missed).is_empty());
        // Later places are asked for at once.
        link.point = Some((5, 6));
        assert!(matches!(link.locate(), Some(Out::Page(_))));
        assert_eq!(link.locate(), None);
    }
}
