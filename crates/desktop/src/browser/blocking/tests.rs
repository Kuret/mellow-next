//! Drives the real window without a display or an engine. The accessibility
//! tree is what a screen reader gets, so it also says what is on screen.
use super::{
    Action, Arc, Browser, Cx, Duration, Entry, FilterSettings, FilterSite, Inbox, LabError, Op,
    PageFilter, Panel, RuleError, Session, Settings, Sheet, Web, lists::Source, notice,
};
use gpui::{TestAppContext, VisualTestContext, Window, WindowHandle, point, px, size};
use mellow_desktop::page::Page;
use mellow_filters::{FetchError, Preview};
use mellow_host::{Host, Input, WebEvent};
use mellow_session::FilterList;
use mellow_surface::{Hit, Kind};
use std::sync::Mutex;

type Shared<T> = Arc<Mutex<T>>;

/// What left the window for the engines.
#[derive(Default)]
pub(in super::super) struct Sent {
    pub generation: u64,
    /// The rules for files that the engines share.
    pub ordinary: Vec<String>,
}

struct Double {
    settings: Mutex<FilterSettings>,
    /// The sites table of the session, by host and exactness.
    calls: Mutex<Vec<String>>,
    broken: bool,
}

impl Double {
    fn new() -> Arc<Self> {
        let list = |id: &str, group: &str, name: &str, on, rules| FilterList {
            id: id.into(),
            group: group.into(),
            name: name.into(),
            url: format!("https://lists.test/{id}.txt"),
            home: String::new(),
            on,
            trusted: false,
            rules,
            updated: None,
            updating: false,
            error: None,
        };
        let now = jiff::Timestamp::now().as_second();
        let mut lists = vec![
            list("ubo-ads", "BuiltIn", "uBlock filters", true, 38_204),
            list(
                "ubo-privacy",
                "BuiltIn",
                "uBlock filters · Privacy",
                true,
                1_204,
            ),
            list("easylist", "Ads", "EasyList", true, 71_930),
            list("adguard-ads", "Ads", "AdGuard Ads", false, 0),
            list("easyprivacy", "Privacy", "EasyPrivacy", true, 54_110),
            list("urlhaus", "Malware", "URLhaus", true, 9_120),
            list("cookies", "Cookies", "EasyList and uBlock", false, 0),
            list("dutch", "Regional", "AdGuard Dutch", true, 6_031),
            list("own", "Custom", "Lab list", true, 12),
        ];
        for entry in &mut lists[2..6] {
            entry.updated = Some(now - 3 * 3600);
        }
        lists[3].updated = None;
        lists[2].error = Some("Couldn’t reach the server".into());
        Arc::new(Self {
            settings: Mutex::new(FilterSettings {
                enabled: true,
                space_enabled: None,
                lists,
                sites: vec![],
                rules: String::new(),
                rules_trusted: false,
                offer_cookie_lists: false,
            }),
            calls: Default::default(),
            broken: false,
        })
    }
    fn with(self: Arc<Self>, edit: impl FnOnce(&mut FilterSettings)) -> Arc<Self> {
        edit(&mut self.settings.lock().unwrap());
        self
    }
    fn did(&self, call: impl Into<String>) {
        self.calls.lock().unwrap().push(call.into());
    }
    fn calls(&self) -> Vec<String> {
        std::mem::take(&mut self.calls.lock().unwrap())
    }
}

fn host_of(url: &str) -> String {
    mellow_address::page(url).unwrap().host
}

fn domain(host: &str) -> String {
    let parts: Vec<_> = host.rsplit('.').take(2).collect();
    parts.into_iter().rev().collect::<Vec<_>>().join(".")
}

impl Settings for Double {
    fn filter_settings(&self, _: String) -> Result<FilterSettings, LabError> {
        if self.broken {
            return Err(LabError::Locked);
        }
        Ok(self.settings.lock().unwrap().clone())
    }
    fn filter_site(&self, _: String, url: String) -> Option<PageFilter> {
        let settings = self.settings.lock().unwrap();
        let host = host_of(&url);
        let site = domain(&host);
        let find = |host: &str, exact| {
            settings
                .sites
                .iter()
                .find(|entry| entry.host == host && entry.exact == exact)
                .map(|entry| entry.on)
        };
        let (site_on, host_on) = (find(&site, false), find(&host, true));
        let usual = settings.space_enabled.unwrap_or(settings.enabled);
        Some(PageFilter {
            on: host_on.or(site_on).unwrap_or(usual),
            host: (host != site).then_some(host),
            site,
            site_on,
            host_on,
        })
    }
    fn set_filtering(&self, on: bool) -> Result<(), LabError> {
        self.did(format!("everywhere {on}"));
        self.settings.lock().unwrap().enabled = on;
        Ok(())
    }
    fn set_space_filtering(&self, _: String, on: Option<bool>) -> Result<(), LabError> {
        self.did(format!("space {on:?}"));
        self.settings.lock().unwrap().space_enabled = on;
        Ok(())
    }
    fn set_site_filtering(
        &self,
        _: String,
        url: String,
        exact: bool,
        on: Option<bool>,
    ) -> Result<(), LabError> {
        let host = host_of(&url);
        let host = if exact { host } else { domain(&host) };
        self.did(format!("{host} exact={exact} {on:?}"));
        let sites = &mut self.settings.lock().unwrap().sites;
        sites.retain(|entry| entry.host != host || entry.exact != exact);
        if let Some(on) = on {
            sites.push(FilterSite {
                host,
                exact,
                on,
                own: false,
            });
        }
        Ok(())
    }
    fn set_filter_list(&self, id: String, on: bool) -> Result<(), LabError> {
        self.did(format!("list {id} {on}"));
        for list in &mut self.settings.lock().unwrap().lists {
            if list.id == id {
                list.on = on;
            }
        }
        Ok(())
    }
    fn add_filter_list(&self, url: String, title: String, trusted: bool) -> Result<(), LabError> {
        self.did(format!("add {url} {title} trusted={trusted}"));
        Ok(())
    }
    fn remove_filter_list(&self, id: String) -> Result<(), LabError> {
        self.did(format!("remove {id}"));
        self.settings.lock().unwrap().lists.retain(|l| l.id != id);
        Ok(())
    }
    fn save_edited_rules(
        &self,
        _: String,
        opened: String,
        text: String,
    ) -> Result<Vec<RuleError>, LabError> {
        self.did(format!("rules {opened:?} -> {text:?}"));
        let bad = |line: &str| line.contains("$$");
        self.settings.lock().unwrap().rules = text
            .lines()
            .filter(|line| !bad(line))
            .collect::<Vec<_>>()
            .join("\n");
        Ok(text
            .lines()
            .enumerate()
            .filter(|(_, line)| bad(line))
            .map(|(n, _)| RuleError {
                line: n as u32 + 1,
                reason: "Unknown option.".into(),
            })
            .collect())
    }
    fn set_rules_trusted(&self, _: String, on: bool) -> Result<(), LabError> {
        self.did(format!("trust {on}"));
        self.settings.lock().unwrap().rules_trusted = on;
        Ok(())
    }
    fn answer_cookie_lists(&self, hide: bool) -> Result<(), LabError> {
        self.did(format!("cookies {hide}"));
        self.settings.lock().unwrap().offer_cookie_lists = false;
        Ok(())
    }
}

#[derive(Default)]
struct Shelf {
    updates: Mutex<u32>,
}

impl Source for Shelf {
    fn update(&self, force: bool) {
        assert!(force);
        *self.updates.lock().unwrap() += 1;
    }
    fn preview(
        &self,
        url: String,
    ) -> std::pin::Pin<Box<dyn Future<Output = Result<Preview, FetchError>> + Send + '_>> {
        Box::pin(async move {
            if url.contains("offline") {
                return Err(FetchError::Offline);
            }
            let mut preview = Preview {
                url,
                title: "Lab list".into(),
                home: None,
                bytes: 24_000,
                summary: Default::default(),
                sample: vec![],
            };
            preview.summary.network = 1_200;
            preview.summary.cosmetic = 80;
            preview.summary.scriptlets = 4;
            preview.summary.needs_trust = 3;
            preview.summary.unsupported = 1;
            Ok(preview)
        })
    }
}

/// An engine that answers nothing by itself.
#[derive(Clone, Default)]
struct Engine {
    got: Shared<Vec<Web>>,
    events: Shared<Vec<WebEvent>>,
}

impl Host for Engine {
    fn web(&self, action: Web) {
        self.got.lock().unwrap().push(action);
    }
    fn events(&self) -> Vec<WebEvent> {
        std::mem::take(&mut self.events.lock().unwrap())
    }
    fn send(&mut self, _: Input) {}
    fn take_frame(&self) -> Option<mellow_host::Frame> {
        None
    }
    fn error(&self) -> Option<String> {
        None
    }
    fn frozen(&self) -> bool {
        false
    }
    fn freeze(&self, _: bool) {}
    fn stop(&self) {}
}

impl Engine {
    fn say(&self, event: WebEvent) {
        assert!(event.valid(), "{event:?}");
        self.events.lock().unwrap().push(event);
    }
    fn reloads(&self) -> usize {
        let mut got = self.got.lock().unwrap();
        let count = got
            .iter()
            .filter(|action| matches!(action, Web::Reload { .. }))
            .count();
        got.clear();
        count
    }
}

#[derive(Clone, Debug)]
struct Node {
    role: String,
    label: String,
    value: String,
    toggled: Option<bool>,
}

struct Lab {
    cx: TestAppContext,
    window: WindowHandle<Browser>,
    home: tempfile::TempDir,
    sent: Shared<Sent>,
    shelf: Arc<Shelf>,
}

impl Lab {
    fn start(home: tempfile::TempDir, double: Option<Arc<Double>>) -> Self {
        let core = Arc::new(Session::desktop(home.path(), None).unwrap());
        let data = home.path().to_owned();
        let mut cx = TestAppContext::single();
        let sent = Shared::<Sent>::default();
        let shelf = Arc::new(Shelf::default());
        let (out, source) = (sent.clone(), shelf.clone());
        let window = cx.open_window(size(px(1170.), px(772.)), move |w, cx| {
            let mut browser = Browser::new(core, Inbox::default(), None, data, w, cx);
            browser.blocker.double = double.map(|double| double as _);
            browser.blocker.sent = Some(out);
            browser.blocker.lists.source = Some(source);
            browser
        });
        let mut lab = Self {
            cx,
            window,
            home,
            sent,
            shelf,
        };
        lab.view().simulate_accessibility_activation();
        lab.edit(|_, w, _| w.activate_window());
        lab.settle();
        lab
    }
    fn new(double: &Arc<Double>) -> Self {
        Self::start(tempfile::tempdir().unwrap(), Some(double.clone()))
    }
    fn view(&self) -> VisualTestContext {
        VisualTestContext::from_window(self.window.into(), &self.cx)
    }
    /// Let timers, events and a frame pass.
    fn settle(&mut self) {
        for _ in 0..3 {
            self.cx.executor().advance_clock(Duration::from_millis(60));
            self.cx.run_until_parked();
        }
        self.edit(|_, _, cx| cx.notify());
    }
    fn edit<R>(&mut self, act: impl FnOnce(&mut Browser, &mut Window, &mut Cx) -> R) -> R {
        let result = self.window.update(&mut self.cx, act).unwrap();
        self.cx.run_until_parked();
        result
    }
    fn keys(&mut self, keys: &str) {
        self.view().simulate_keystrokes(keys);
        self.settle();
    }
    fn write(&mut self, text: &str) {
        self.view().simulate_input(text);
        self.settle();
    }
    fn nodes(&mut self) -> Vec<Node> {
        let json = self.edit(|_, w, _| w.debug_a11y_tree_json()).unwrap();
        let tree: serde_json::Value = serde_json::from_str(&json).unwrap();
        let text = |node: &serde_json::Value, key: &str| {
            node["aria"][key].as_str().unwrap_or_default().to_owned()
        };
        tree["nodes"]
            .as_object()
            .unwrap()
            .values()
            .map(|node| Node {
                role: text(node, "role"),
                label: text(node, "label"),
                value: text(node, "value"),
                toggled: match &*text(node, "toggled") {
                    "True" => Some(true),
                    "False" => Some(false),
                    _ => None,
                },
            })
            .collect()
    }
    fn find(&mut self, label: &str) -> Option<Node> {
        self.nodes().into_iter().find(|node| node.label == label)
    }
    fn on(&mut self, label: &str) -> bool {
        let node = self.find(label);
        node.clone()
            .and_then(|node| node.toggled)
            .unwrap_or_else(|| panic!("{label}: {node:?} in {:?}", self.rows()))
    }
    fn focused(&mut self) -> String {
        let json = self.edit(|_, w, _| w.debug_a11y_tree_json()).unwrap();
        let tree: serde_json::Value = serde_json::from_str(&json).unwrap();
        let id = tree["active_descendant_focus"].as_str().unwrap_or_default();
        tree["nodes"][id]["aria"]["label"]
            .as_str()
            .unwrap_or_default()
            .to_owned()
    }
    fn panel(&mut self, panel: Panel) {
        self.edit(|this, _, cx| {
            this.popup(panel, point(px(300.), px(60.)));
            cx.notify();
        });
        self.settle();
    }
    fn header(&mut self) -> (String, String) {
        self.edit(|this, _, _| {
            let (panel, _) = this.menu.as_ref().expect("no menu");
            this.header(panel)
        })
    }
    fn rows(&mut self) -> Vec<String> {
        self.edit(|this, _, _| {
            this.menu.as_ref().map_or(vec![], |(panel, _)| {
                this.items(panel).iter().map(Entry::name).collect()
            })
        })
    }
    /// Walk to a row with the arrow keys and press Enter, as an owner can.
    fn choose(&mut self, label: &str) {
        for _ in 0..40 {
            let focused = self.focused();
            if focused == label || focused.starts_with(&format!("{label}, ")) {
                self.keys("enter");
                return;
            }
            self.keys("down");
        }
        panic!("No row {label} in {:?}", self.rows());
    }
    /// A tab with a loaded page in the named engine.
    fn page(&mut self, engine: &'static str, url: &str) -> Engine {
        let host = Engine::default();
        let attached = host.clone();
        let url = url.to_owned();
        self.edit(move |this, _, cx| {
            let space = this.sidebar.space_id.clone();
            let id = this.core.open_url(space, url.clone()).unwrap().id;
            this.update_side(cx);
            this.select(id.clone(), cx);
            let row = this.row(&id).unwrap().clone();
            let bounds = this.content;
            let page = Page::attach(&row, engine, bounds, 1., Ok(Box::new(attached)));
            this.pages.insert(id, page);
        });
        self.load(&host, &self.address());
        host
    }
    fn address(&self) -> String {
        self.window
            .read_with(&self.cx, |this, _| this.url())
            .unwrap()
    }
    fn load(&mut self, host: &Engine, url: &str) {
        for running in [true, false] {
            if !running {
                host.say(WebEvent::Address {
                    url: url.into(),
                    share: true,
                    same_document: false,
                });
            }
            host.say(WebEvent::Loading {
                running,
                back: false,
                forward: false,
            });
        }
        self.settle();
        host.got.lock().unwrap().clear();
    }
    fn applied(&mut self, host: &Engine) {
        let generation = self.sent.lock().unwrap().generation;
        host.say(WebEvent::RulesApplied(generation));
        self.settle();
    }
    fn message(&mut self) -> String {
        self.edit(|this, _, _| {
            this.message
                .as_ref()
                .map(|(text, _)| text.clone())
                .unwrap_or_default()
        })
    }
}

const SHOP: &str = "https://shop.example.nl/cart";

#[test]
fn the_shield_switches_a_site_or_one_host_and_reloads_once_the_helper_is_ready() {
    let double = Double::new();
    let mut lab = Lab::new(&double);
    let host = lab.page("Chromium", SHOP);
    assert!(lab.find("Blocking on for example.nl").is_some());
    lab.panel(Panel::Protection);
    assert_eq!(lab.header().0, "Blocking on for example.nl");
    assert!(lab.on("Block on example.nl") && lab.on("Only for shop.example.nl"));

    lab.choose("Only for shop.example.nl");
    assert_eq!(double.calls(), ["shop.example.nl exact=true Some(false)"]);
    // The menu stays open and shows the new state.
    assert_eq!(lab.header().0, "Blocking off for shop.example.nl");
    assert!(lab.on("Block on example.nl") && !lab.on("Only for shop.example.nl"));
    // The page waits for the helper, so it never loads with the old rules.
    assert_eq!(host.reloads(), 0);
    lab.applied(&host);
    assert_eq!(host.reloads(), 1);
    lab.applied(&host);
    assert_eq!(host.reloads(), 0);

    // The site switch takes the host along: its own entry would win.
    lab.choose("Turn back on");
    lab.applied(&host);
    assert_eq!(double.calls(), ["shop.example.nl exact=true None"]);
    assert!(lab.on("Only for shop.example.nl"));
    lab.choose("Block on example.nl");
    assert_eq!(double.calls(), ["example.nl exact=false Some(false)"]);
    assert_eq!(lab.header().0, "Blocking off for example.nl");
}

#[test]
fn site_not_working_turns_the_site_off_reloads_and_offers_the_way_back() {
    let double = Double::new();
    let mut lab = Lab::new(&double);
    let host = lab.page("Gecko", SHOP);
    lab.panel(Panel::Protection);
    lab.choose("Site not working?");
    assert_eq!(double.calls(), ["example.nl exact=false Some(false)"]);
    lab.applied(&host);
    assert_eq!(host.reloads(), 1);
    assert!(lab.find("Blocking off for example.nl").is_some());
    assert_eq!(lab.focused(), "Turn back on");
    lab.keys("enter");
    lab.applied(&host);
    assert_eq!(double.calls(), ["example.nl exact=false None"]);
    assert_eq!(host.reloads(), 1);
}

#[test]
fn a_page_with_edits_or_a_silent_helper_is_never_reloaded() {
    let double = Double::new();
    let mut lab = Lab::new(&double);
    let host = lab.page("Chromium", SHOP);
    host.say(WebEvent::Edited);
    lab.settle();
    lab.panel(Panel::Protection);
    lab.choose("Site not working?");
    lab.applied(&host);
    assert_eq!(host.reloads(), 0);
    assert!(lab.message().contains("unsaved edits"));
}

#[test]
fn the_site_switch_works_without_lists_and_says_when_settings_are_unreadable() {
    let double = Double::new();
    let mut lab = Lab::new(&double);
    lab.page("Chromium", SHOP);
    lab.edit(|this, _, _| this.blocker.lists.source = None);
    lab.panel(Panel::Protection);
    lab.choose("Block on example.nl");
    assert_eq!(double.calls(), ["example.nl exact=false Some(false)"]);
    lab.panel(Panel::Filters);
    assert!(lab.header().1.contains("Couldn’t open the lists"));
    assert!(!lab.rows().iter().any(|row| row == "Update now"));

    let broken = Arc::new(Double {
        broken: true,
        settings: Mutex::new(double.settings.lock().unwrap().clone()),
        calls: Default::default(),
    });
    let mut lab = Lab::new(&broken);
    lab.page("Chromium", SHOP);
    assert!(lab.find("Page protections").is_some());
    lab.panel(Panel::Protection);
    assert!(
        lab.header()
            .1
            .contains("Couldn’t read the blocking settings")
    );
}

#[test]
fn the_shield_counts_what_an_engine_reports_and_names_what_it_cannot() {
    let double = Double::new();
    let mut lab = Lab::new(&double);
    let host = lab.page("Chromium", SHOP);
    let hit = |host: &str, kind, count| Hit {
        host: host.into(),
        kind,
        count,
    };
    host.say(WebEvent::Filtering {
        enabled: true,
        blocked: 23,
        recent: vec![
            hit("ads.test", Kind::Script, 2),
            hit("track.test", Kind::Image, 21),
        ],
    });
    lab.settle();
    lab.panel(Panel::Protection);
    assert!(lab.header().1.contains("Chromium can’t block WebSocket"));
    lab.choose("23 blocked on this page");
    assert_eq!(
        lab.rows(),
        [
            "Page protections",
            "track.test, Image, 21",
            "ads.test, Script, 2"
        ]
    );
    // The next document starts at zero.
    lab.load(&host, SHOP);
    assert!(lab.edit(|this, _, _| this.page().unwrap().blocking.rows().is_empty()));

    for engine in ["WebKit", "Ladybird"] {
        let mut lab = Lab::new(&double);
        lab.page(engine, SHOP);
        lab.panel(Panel::Protection);
        assert!(lab.header().1.contains("count what it blocks"), "{engine}");
        assert!(!lab.rows().iter().any(|row| row.contains("blocked on")));
        assert!(lab.on("Block on example.nl"));
    }
}

#[test]
fn lists_and_rules_shows_groups_counts_and_errors_and_switches_by_keyboard() {
    let double = Double::new();
    let mut lab = Lab::new(&double);
    lab.panel(Panel::Settings);
    lab.choose("Lists and rules");
    assert!(lab.header().1.starts_with("1 list couldn’t be updated"));
    assert!(lab.on("Block ads and trackers"));
    lab.choose("Block ads and trackers");
    assert_eq!(double.calls(), ["everywhere false"]);
    assert!(!lab.on("Block ads and trackers"));
    lab.choose("Update now");
    assert_eq!(*lab.shelf.updates.lock().unwrap(), 1);

    lab.choose("Ads");
    let name = "EasyList, Couldn’t reach the server · 71,930 rules · Updated 3 hours ago";
    assert!(lab.on(name), "{:?}", lab.rows());
    assert!(!lab.on("AdGuard Ads"));
    lab.choose("AdGuard Ads");
    assert_eq!(double.calls(), ["list adguard-ads true"]);
    // The highlight stays on the row that was switched.
    assert!(lab.focused().starts_with("AdGuard Ads"));
    assert!(lab.on("AdGuard Ads, Not downloaded yet"));
}

#[test]
fn a_new_list_is_checked_first_and_gets_no_trust_unless_chosen() {
    let double = Double::new();
    let mut lab = Lab::new(&double);
    let add = |lab: &mut Lab, address: &str| {
        lab.edit(|this, w, cx| this.run(Op::Sheet(Sheet::AddList), w, cx));
        lab.write(address);
        lab.keys("enter");
        // The check runs on a thread with its own reactor.
        lab.settle();
    };
    add(&mut lab, "lists.test/offline.txt");
    assert!(lab.header().1.starts_with("Couldn’t reach the server."));
    add(&mut lab, "lists.test/new.txt");
    let (title, detail) = lab.header();
    assert_eq!(title, "Lab list");
    for part in [
        "1,284 rules · 24 KB",
        "1,200 network · 80 cosmetic · 4 scriptlet",
        "3 rules work only if you trust this list",
        "1 rule isn’t supported",
        "https://lists.test/new.txt",
        "A trusted list can change cookies and stored data on the sites you visit.",
    ] {
        assert!(detail.contains(part), "{part} is not in {detail}");
    }
    assert!(lab.on("Standard") && !lab.on("Trusted"));
    assert!(double.calls().is_empty(), "nothing is added by looking");
    lab.choose("Add list");
    assert_eq!(
        double.calls(),
        ["add https://lists.test/new.txt Lab list trusted=false"]
    );
    add(&mut lab, "lists.test/new.txt");
    lab.choose("Trusted");
    assert!(lab.on("Trusted"));
    lab.choose("Add as a trusted list");
    assert_eq!(
        double.calls(),
        ["add https://lists.test/new.txt Lab list trusted=true"]
    );
}

#[test]
fn good_rules_are_saved_and_each_bad_line_keeps_its_error() {
    let double = Double::new();
    let mut lab = Lab::new(&double);
    let open = |lab: &mut Lab| {
        lab.edit(|this, w, cx| this.run(Op::Sheet(Sheet::Rules), w, cx));
        lab.settle();
    };
    open(&mut lab);
    assert_eq!(lab.focused(), "My rules, one per line");
    lab.write("a.test##.ad");
    lab.keys("enter");
    lab.write("bad$$rule");
    lab.keys("enter");
    lab.write("b.test##.ad");
    let text = lab.find("My rules, one per line").unwrap();
    assert_eq!(text.role, "MultilineTextInput");
    assert_eq!(text.value, "a.test##.ad\nbad$$rule\nb.test##.ad");
    lab.keys("ctrl-s");
    assert_eq!(
        double.calls(),
        ["rules \"\" -> \"a.test##.ad\\nbad$$rule\\nb.test##.ad\""]
    );
    let status = "1 line wasn’t saved. The other rules are in use. Line 2: Unknown option.";
    assert!(lab.find(status).is_some(), "{:?}", lab.nodes());
    // The caret waits on the bad line. Fix it and save again.
    lab.keys("backspace backspace backspace backspace backspace backspace");
    lab.keys("ctrl-s");
    assert_eq!(
        double.calls(),
        ["rules \"a.test##.ad\\nb.test##.ad\" -> \"a.test##.ad\\nbad\\nb.test##.ad\""]
    );
    assert!(lab.edit(|this, _, _| this.rules.is_none()));
    assert_eq!(lab.sent.lock().unwrap().ordinary.len(), 2);

    // Escape asks once before it throws changes away.
    open(&mut lab);
    lab.write("x");
    lab.keys("escape");
    assert!(lab.edit(|this, _, _| this.rules_changed()));
    lab.keys("escape");
    assert!(lab.edit(|this, _, _| this.rules.is_none() && this.editing.is_none()));

    // Trust is a switch of its own, two keys away from the text.
    open(&mut lab);
    lab.keys("tab");
    assert!(lab.focused().starts_with("Allow trusted rules."));
    lab.keys("space");
    assert_eq!(double.calls(), ["trust true"]);
    lab.keys("tab tab");
    assert_eq!(lab.focused(), "Save");
}

#[test]
fn sites_that_are_off_can_be_removed_one_by_one() {
    let site = |host: &str, exact| FilterSite {
        host: host.into(),
        exact,
        on: false,
        own: false,
    };
    let double = Double::new().with(|settings| {
        settings.sites = vec![site("shop.example.nl", true), site("news.test", false)];
    });
    let mut lab = Lab::new(&double);
    lab.panel(Panel::FilterSites);
    assert_eq!(
        lab.rows(),
        [
            "news.test, And its subdomains, Remove",
            "shop.example.nl, Only this host, Remove",
            "Lists and rules"
        ]
    );
    lab.choose("shop.example.nl");
    assert_eq!(double.calls(), ["shop.example.nl exact=true None"]);
    assert_eq!(lab.rows().len(), 2);
}

#[test]
fn a_space_follows_the_global_switch_or_has_its_own() {
    let double = Double::new();
    let mut lab = Lab::new(&double);
    let space = lab.edit(|this, _, _| this.sidebar.space_id.clone());
    lab.panel(Panel::Space(space));
    lab.choose("Blocking");
    assert!(lab.on("Follow") && !lab.on("Off"));
    lab.choose("Off");
    assert_eq!(double.calls(), ["space Some(false)"]);
    assert!(lab.on("Off"));
    lab.choose("Follow");
    assert_eq!(double.calls(), ["space None"]);
}

#[test]
fn a_space_with_its_own_rules_never_feeds_the_files_that_engines_share() {
    for protected in [false, true] {
        own_rules(protected);
    }
}

fn own_rules(protected: bool) {
    let double = Double::new();
    let mut lab = Lab::new(&double);
    lab.edit(|this, _, cx| {
        if protected {
            let ticket = this.core.begin_protected().unwrap();
            let password = "a long test password".to_owned();
            let space = this.core.create_protected(ticket, password).unwrap();
            this.enter_kept_partition(&space, cx);
        } else {
            this.open_isolated(None, "Bank".into(), cx);
        }
    });
    lab.settle();
    assert!(lab.edit(|this, _, _| this.core.is_isolated()));
    assert_eq!(lab.edit(|this, _, _| this.core.is_protected()), protected);
    lab.sent.lock().unwrap().ordinary.clear();
    lab.panel(Panel::Filters);
    assert_eq!(lab.header().0, "Only in this Space");
    let rows = lab.rows();
    assert!(
        !rows
            .iter()
            .any(|row| row.contains("Add a list") || row == "Update now")
    );
    assert!(rows.iter().any(|row| row == "My rules…"));
    lab.choose("My rules…");
    lab.write("secret.test##.x");
    lab.keys("ctrl-s");
    assert_eq!(double.calls(), ["rules \"\" -> \"secret.test##.x\""]);
    assert!(lab.sent.lock().unwrap().ordinary.is_empty());
    // A command that reaches the ordinary lists does nothing here.
    lab.edit(|this, w, cx| {
        let all = Op::Filter(Action::Everywhere(false));
        this.run(all, w, cx);
        this.run(Op::Filter(Action::List("easylist".into(), false)), w, cx);
    });
    assert!(double.calls().is_empty());
}

#[test]
fn locking_drops_an_open_editor_and_every_remembered_setting() {
    let double = Double::new();
    let mut lab = Lab::new(&double);
    lab.edit(|this, _, cx| this.open_isolated(None, "Bank".into(), cx));
    lab.settle();
    lab.edit(|this, w, cx| this.run(Op::Sheet(Sheet::Rules), w, cx));
    lab.write("marker.test##.x");
    assert!(lab.nodes().iter().any(|n| n.value.contains("marker")));
    lab.edit(|this, _, cx| this.close_partition(cx));
    lab.edit(|this, _, _| {
        assert!(!this.core.is_isolated());
        assert!(this.rules.is_none() && this.field.line.text().is_empty());
        assert!(this.parked.is_empty());
    });
    assert!(!lab.nodes().iter().any(|n| n.value.contains("marker")));
}

#[test]
fn nothing_opens_a_profile_with_ublock_origin_before_the_owner_continues() {
    let home = tempfile::tempdir().unwrap();
    let old = home.path().join("sites/a1/chromium-ubo");
    std::fs::create_dir_all(&old).unwrap();
    std::fs::write(old.join("Local State"), "{}").unwrap();
    let mut lab = Lab::start(home, Some(Double::new()));
    let card = lab
        .nodes()
        .into_iter()
        .find(|node| node.role == "Dialog")
        .expect("no note");
    assert!(card.label.contains("copy My filters"));
    assert!(card.label.contains(old.to_str().unwrap()));
    assert_eq!(lab.focused(), "Quit");
    // No shortcut, typed text or command gets past it.
    lab.keys("ctrl-t");
    lab.write("example.nl");
    lab.keys("escape");
    lab.edit(|this, w, cx| {
        this.run(Op::Visit(SHOP.into(), false), w, cx);
        let id = this.core.open_url(String::new(), SHOP.into()).unwrap().id;
        this.update_side(cx);
        this.select(id, cx);
        assert!(this.editing.is_none() && this.pages.is_empty());
        assert!(!this.storage.in_use());
    });
    lab.keys("right enter");
    lab.edit(|this, _, cx| {
        assert!(this.blocker.migration.is_none());
        assert!(this.prepare_storage(Some(cx)));
    });
    assert!(notice::Migration::find(lab.home.path()).is_none());
}

/// Every file of a profile with its bytes.
fn contents(dir: &std::path::Path) -> Vec<(std::path::PathBuf, Vec<u8>)> {
    let mut found = vec![];
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            found.extend(contents(&path));
        } else {
            found.push((path.clone(), std::fs::read(path).unwrap()));
        }
    }
    found.sort();
    found
}

#[test]
fn reading_the_note_and_quitting_leaves_the_profile_as_it_was() {
    let home = tempfile::tempdir().unwrap();
    let old = home.path().join("sites/a1/gecko/extensions");
    std::fs::create_dir_all(&old).unwrap();
    std::fs::write(old.join("uBlock0@raymondhill.net.xpi"), "x").unwrap();
    drop(Session::desktop(home.path(), None).unwrap());
    drop(Session::desktop(home.path(), None).unwrap());
    let before = contents(home.path());
    // The real session, so a default that is written by mistake shows up.
    let mut lab = Lab::start(home, None);
    assert_eq!(lab.focused(), "Quit");
    lab.view().simulate_keystrokes("enter");
    assert!(lab.cx.windows().is_empty(), "Quit must close the window");
    let Lab { cx, home, .. } = lab;
    cx.quit();
    drop(cx);
    let names = |files: &[(std::path::PathBuf, Vec<u8>)]| {
        files
            .iter()
            .map(|(path, _)| path.clone())
            .collect::<Vec<_>>()
    };
    let after = contents(home.path());
    assert_eq!(names(&before), names(&after));
    for (old, new) in before.iter().zip(&after) {
        assert!(old == new, "{:?} changed", old.0);
    }
}

#[test]
fn a_dangerous_page_stays_closed_until_a_second_confirmation() {
    let double = Double::new();
    let mut lab = Lab::new(&double);
    let host = lab.page("Chromium", SHOP);
    let bad = "https://malware.test/login";
    host.say(WebEvent::Stopped { url: bad.into() });
    lab.settle();
    let alert = lab.nodes().into_iter().find(|node| node.role == "Alert");
    assert!(alert.unwrap().label.contains("malware.test"));
    assert_eq!(lab.address(), SHOP);
    lab.edit(|this, w, cx| {
        let id = this.active.clone();
        this.run(Op::Menu(Panel::ConfirmStopped(id, bad.into())), w, cx);
    });
    lab.settle();
    assert_eq!(lab.focused(), "Cancel", "Enter must not open it");
    let opened = || {
        host.got
            .lock()
            .unwrap()
            .iter()
            .any(|action| matches!(action, Web::OpenStopped(url) if url == bad))
    };
    assert!(!opened());
    lab.choose("Open anyway");
    assert!(opened());
    // Going back shows the page that was there.
    lab.edit(|this, w, cx| {
        let id = this.active.clone();
        this.run(Op::Filter(Action::Dismiss(id)), w, cx);
        assert!(this.page().unwrap().failure.is_none());
    });
}

#[test]
fn without_rules_a_page_opens_only_after_the_owner_reads_what_is_missing() {
    let double = Double::new();
    let mut lab = Lab::new(&double);
    lab.page("Chromium", SHOP);
    lab.edit(|this, _, cx| {
        this.page_mut().unwrap().blocking.unusable = true;
        cx.notify();
    });
    assert!(lab.find("Try again").is_some());
    assert!(lab.find("Open without blocking…").is_some());
    let id = lab.edit(|this, _, _| this.active.clone());
    lab.panel(Panel::ConfirmUnfiltered(id));
    let (_, detail) = lab.header();
    for part in ["won’t be signed in", "nothing is kept", "Links, downloads"] {
        assert!(detail.contains(part), "{detail}");
    }
    assert_eq!(lab.focused(), "Cancel");
    lab.keys("escape");
    // The label stays on screen for as long as such a page is open.
    lab.edit(|this, _, cx| {
        let page = this.page_mut().unwrap();
        page.blocking.unusable = false;
        page.blocking.unfiltered = true;
        cx.notify();
    });
    assert!(
        lab.find("No blocking · Not signed in · Nothing is kept")
            .is_some()
    );
    assert!(lab.find("Opened without blocking").is_some());
}

#[test]
fn finder_commands_reach_the_lists_the_rules_and_the_shield() {
    let double = Double::new();
    for (command, expected) in [
        ("> lists", "Lists and rules"),
        ("> my rules", "My rules"),
        ("> blocking", "Blocking on this page"),
    ] {
        let mut lab = Lab::new(&double);
        lab.page("Chromium", SHOP);
        lab.keys("ctrl-l");
        lab.write(command);
        let first = lab.edit(|this, _, _| this.choices()[0].label.clone());
        assert_eq!(first, expected);
        lab.keys("enter");
        let shown = lab.edit(|this, _, _| match (&this.menu, &this.editing) {
            (Some((panel, _)), _) => this.header(panel).0,
            (_, Some(Sheet::Rules)) => "My rules".into(),
            _ => String::new(),
        });
        assert_eq!(
            shown,
            if command == "> blocking" {
                "Blocking on for example.nl"
            } else {
                expected
            }
        );
    }
}

#[test]
fn the_cookie_offer_waits_on_the_start_page_and_defaults_to_not_now() {
    let offer = || Double::new().with(|settings| settings.offer_cookie_lists = true);
    let double = offer();
    let mut lab = Lab::new(&double);
    assert!(lab.find("Hide notices").is_some());
    // It takes no keys from the browser.
    lab.keys("enter");
    assert!(lab.edit(|this, _, _| matches!(this.editing, Some(Sheet::New))));
    lab.keys("escape tab");
    assert_eq!(lab.focused(), "Not now");
    lab.keys("enter");
    assert_eq!(double.calls(), ["cookies false"]);
    assert!(lab.find("Hide notices").is_none());

    let double = offer();
    let mut lab = Lab::new(&double);
    lab.keys("tab right enter");
    assert_eq!(double.calls(), ["cookies true"]);
}

/// Draws every screen with the real renderer, in a light and a dark look:
/// `cargo test -p mellow-desktop --bin mellow-desktop draw_every -- --ignored`
#[cfg(target_os = "linux")]
#[test]
#[ignore = "requires a Vulkan adapter (software is sufficient) and writes PNG files"]
fn draw_every_screen() {
    let out = std::path::PathBuf::from(
        std::env::var_os("MELLOW_EVIDENCE").expect("Set MELLOW_EVIDENCE to a folder."),
    );
    std::fs::create_dir_all(&out).unwrap();
    // Four renderers, so that this takes seconds and not minutes.
    std::thread::scope(|threads| {
        for worker in 0..4 {
            let out = &out;
            threads.spawn(move || {
                for look in ["Mist", "Graphite"] {
                    draw(out, look, worker);
                }
            });
        }
    });
}

/// A page that looks like one: bars of text on a plain sheet.
#[cfg(target_os = "linux")]
fn sheet(dark: bool) -> Arc<gpui::RenderImage> {
    let (w, h) = (920_usize, 752_usize);
    let shades: [u8; 2] = if dark { [0x22, 0x3c] } else { [0xfd, 0xdd] };
    let mut bytes = vec![255; w * h * 4];
    for (n, pixel) in bytes.as_chunks_mut::<4>().0.iter_mut().enumerate() {
        let (x, y) = (n % w, n / w);
        let bar = y % 44 > 26 && (90..820 - (y / 44 * 97) % 260).contains(&x) && y > 60;
        pixel[..3].fill(shades[usize::from(bar)]);
    }
    mellow_desktop::page::image(w as u32, h as u32, bytes).unwrap()
}

#[cfg(target_os = "linux")]
fn draw(out: &std::path::Path, look: &str, worker: usize) {
    use gpui::{AppContext as _, HeadlessAppContext};
    use gpui_renderer_wgpu::{CosmicTextSystem, WgpuHeadlessRenderer};
    type Scene = Box<dyn Fn(&mut Browser, &mut Window, &mut Cx)>;
    let menu = |panel: Panel| -> Scene {
        Box::new(move |this, _, _| this.popup(panel.clone(), point(px(20.), px(84.))))
    };
    let offer = |trusted| {
        let mut preview = Preview {
            url: "https://lists.test/new.txt".into(),
            title: "Lab list".into(),
            home: None,
            bytes: 24_000,
            summary: Default::default(),
            sample: vec![],
        };
        preview.summary.network = 1_200;
        preview.summary.cosmetic = 80;
        preview.summary.scriptlets = 4;
        preview.summary.needs_trust = 3;
        preview.summary.unsupported = 1;
        Panel::NewList(Arc::new(preview.into()), trusted)
    };
    let scenes: Vec<(&str, Scene)> = vec![
        ("shield", menu(Panel::Protection)),
        ("blocked", menu(Panel::Blocked)),
        ("lists", menu(Panel::Filters)),
        ("lists-ads", menu(Panel::FilterGroup("Ads".into()))),
        ("new-list", menu(offer(false))),
        ("new-list-trusted", menu(offer(true))),
        ("own-list", menu(Panel::FilterList("own".into()))),
        ("sites-off", menu(Panel::FilterSites)),
        ("space", menu(Panel::SpaceFilter)),
        (
            "rules",
            Box::new(|this, w, cx| {
                this.run(Op::Sheet(Sheet::Rules), w, cx);
                this.fail_rule("||tracker.example^$$third-party", "Unknown option.");
            }),
        ),
        (
            "stopped",
            Box::new(|this, _, _| {
                let page = this.page_mut().unwrap();
                page.failure = Some(String::new());
                page.blocking.stopped = Some("https://malware.test/login".into());
            }),
        ),
        (
            "stopped-confirm",
            Box::new(|this, w, cx| {
                let id = this.active.clone();
                let page = this.page_mut().unwrap();
                page.failure = Some(String::new());
                page.blocking.stopped = Some("https://malware.test/login".into());
                this.run(
                    Op::Menu(Panel::ConfirmStopped(
                        id,
                        "https://malware.test/login".into(),
                    )),
                    w,
                    cx,
                );
            }),
        ),
        (
            "no-rules",
            Box::new(|this, _, _| this.page_mut().unwrap().blocking.unusable = true),
        ),
        (
            "no-rules-confirm",
            Box::new(|this, _, _| {
                this.page_mut().unwrap().blocking.unusable = true;
                let id = this.active.clone();
                this.popup(Panel::ConfirmUnfiltered(id), point(px(20.), px(84.)));
            }),
        ),
        (
            "unfiltered",
            Box::new(|this, _, _| this.page_mut().unwrap().blocking.unfiltered = true),
        ),
        (
            "cookies",
            Box::new(|this, _, _| {
                this.active.clear();
                this.layout = None;
            }),
        ),
        (
            "migration",
            Box::new(|this, _, _| {
                let home = std::path::Path::new("/home/you/.mellow-next");
                this.blocker.migration = Some(notice::Migration::sample(home));
            }),
        ),
    ];
    let only = std::env::var("MELLOW_SCENE").unwrap_or_default();
    let mut cx = HeadlessAppContext::with_platform(
        Arc::new(CosmicTextSystem::new("Noto Sans")),
        Arc::new(crate::assets::Assets),
        || Ok(Some(Box::new(WgpuHeadlessRenderer::new()?) as _)),
    );
    for (name, scene) in scenes.into_iter().skip(worker).step_by(4) {
        if !name.starts_with(&only) {
            continue;
        }
        let home = tempfile::tempdir().unwrap();
        let double = Double::new().with(|settings| {
            settings.offer_cookie_lists = true;
            settings.rules = "! Hide the newsletter box\nexample.nl##.newsletter\n||tracker.example^$$third-party\n@@||cdn.example^$script".into();
            for (host, exact) in [("news.test", false), ("shop.other.test", true)] {
                settings.sites.push(FilterSite {
                    host: host.into(),
                    exact,
                    on: false,
                    own: false,
                });
            }
        });
        let core = Arc::new(Session::desktop(home.path(), None).unwrap());
        core.save_preferences(mellow_session::Preferences {
            appearance: look.into(),
            ..core.preferences()
        })
        .unwrap();
        let data = home.path().to_owned();
        let window = cx
            .open_window(size(px(1170.), px(772.)), |w, cx| {
                cx.new(|cx| {
                    let mut this = Browser::new(core, Inbox::default(), None, data, w, cx);
                    this.blocker.double = Some(double);
                    this.blocker.sent = Some(Default::default());
                    this.blocker.lists.source = Some(Arc::new(Shelf::default()));
                    for (title, url) in [("Shop", SHOP), ("News", "https://news.test/")] {
                        let id = this.core.open_url(String::new(), url.into()).unwrap().id;
                        let (ticket, _) = this.core.rename_field(false, &id).unwrap();
                        ticket.save(title.into()).unwrap();
                    }
                    this.update_side(cx);
                    this
                })
            })
            .unwrap();
        cx.run_until_parked();
        window
            .update(&mut cx, |this, w, cx| {
                let row = this
                    .sidebar
                    .rows
                    .iter()
                    .find(|row| row.url == SHOP)
                    .unwrap()
                    .clone();
                this.select(row.id.clone(), cx);
                let host = Box::new(Engine::default());
                let mut page = Page::attach(&row, "Chromium", this.content, 1., Ok(host));
                page.image = Some(sheet(this.theme.dark));
                page.loading = false;
                for (n, (host, kind)) in [
                    ("ads.example", Kind::Script),
                    ("pixel.tracker.example", Kind::Image),
                    ("stats.example", Kind::Fetch),
                ]
                .into_iter()
                .enumerate()
                {
                    let count = 14 - n as u32 * 6;
                    page.blocking.sample(host, kind, count);
                }
                this.pages.insert(row.id, page);
                scene(this, w, cx);
                cx.notify();
            })
            .unwrap();
        // The text area shapes its lines once its place is known.
        for _ in 0..3 {
            cx.run_until_parked();
            window.update(&mut cx, |_, _, cx| cx.notify()).unwrap();
        }
        let shot = cx.capture_screenshot(window.into()).unwrap();
        let look = if look == "Mist" { "light" } else { "dark" };
        shot.save(out.join(format!("{name}-{look}.png"))).unwrap();
    }
}
