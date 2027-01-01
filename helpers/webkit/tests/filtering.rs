//! Blocking in the real helper, from the rules message to the page.
//! Run with the WebKitGTK runtime: cargo test --test filtering -- --ignored
#[path = "filtering/harness.rs"]
mod harness;

use anyhow::{Result, ensure};
use harness::{Helper, Published, Site, ahead, library, source, stored, view};
use mellow_blocking::Source;
use mellow_surface::{ProfileCommand, RULES_UNUSABLE, SiteRule, WebAction, WebEvent};
use std::{
    fs,
    time::{Duration, Instant},
};

const ADS: &str = "||ads.localhost^\n||late.localhost^";
const UNBREAK: &str = "@@/needed.js|";

/// Reports which of its scripts ran. A failed one still fires an event.
const PAGE: &str = r#"<!doctype html><title>…</title><body><script>
const names = ["ads.localhost:PORT/a.js", "ads.localhost:PORT/needed.js", "new.localhost:PORT/n.js", "free.localhost:PORT/f.js"];
const got = []; let left = names.length;
for (const name of names) {
    const s = document.createElement("script");
    const done = ok => { if (ok) got.push(name.split("/")[1][0]); if (!--left) document.title = "ran " + got.sort().join(""); };
    s.onload = () => done(true); s.onerror = () => done(false);
    s.src = "http://" + name; document.body.append(s);
}
</script>"#;

const SITE: &[(&str, &str)] = &[
    (
        "page/jump",
        r#"<!doctype html><script>onload=()=>setTimeout(()=>location.href="http://evil.localhost:PORT/")</script>"#,
    ),
    (
        "page/embeds",
        r#"<!doctype html><title>around it</title><iframe src="http://evil.localhost:PORT/"></iframe>"#,
    ),
    (
        "page/scripts",
        r#"<!doctype html><title>…</title><script>const early = window.flag;</script>
<style>div{width:9px;height:9px}</style><body>
<iframe id=blank></iframe><iframe id=doc srcdoc="<div class=generic-advert>x</div><div id=named>x</div>"></iframe>
<div id=named></div><div id=far><span>Sponsored</span></div><div id=late></div>
<iframe src="http://inner.localhost:PORT/plain"></iframe><script>
const shown = id => getComputedStyle(document.getElementById(id)).display !== "none";
let inner = "?";
onmessage = e => inner = e.data;
late.className = "generic-advert";
blank.contentDocument.body.innerHTML = doc.srcdoc;
const inside = frame => [...frame.contentDocument.querySelectorAll("div")].map(e => +(frame.contentWindow.getComputedStyle(e).display !== "none")).join("");
setInterval(() => document.title = ["run", early, inner, shown("named"), shown("far"), shown("late"), inside(blank), inside(doc), typeof mellowTarget].join(" "), 20);
</script>"#,
    ),
    (
        "inner/plain",
        r#"<!doctype html><script>parent.postMessage(window.flag ?? "unset", "*")</script>"#,
    ),
    ("page/", PAGE),
    ("page/two", PAGE),
    ("page/three", PAGE),
    ("other/", PAGE),
    (
        "page/frame",
        r#"<!doctype html><script>onmessage=e=>document.title=e.data</script><iframe src="http://inner.localhost:PORT/"></iframe>"#,
    ),
    (
        "inner/",
        r#"<!doctype html><script>const s=document.createElement("script");s.src="http://ads.localhost:PORT/frame.js";s.onload=()=>parent.postMessage("frame open","*");s.onerror=()=>parent.postMessage("frame blocked","*");document.documentElement.append(s)</script>"#,
    ),
    (
        "page/typed",
        r#"<!doctype html><script>(async () => {
for (const name of ["ads", "new", "free"]) {
    const at = name + ".localhost:PORT/";
    navigator.sendBeacon("http://" + at + "ping", "x");
    await fetch("http://" + at + "fetch").catch(() => {});
    await new Promise(done => { new WebSocket("ws://" + at + "socket").onerror = done; });
}
setTimeout(() => document.title = "typed done", 300);
})()</script>"#,
    ),
    (
        "evil/",
        r#"<!doctype html><title>evil</title><script src="/evil.js"></script>"#,
    ),
];

#[test]
#[ignore = "Requires the WebKitGTK runtime"]
fn no_request_before_verified_rules() -> Result<()> {
    for case in [
        "missing",
        "damaged",
        "list missing",
        "list damaged",
        "no lists",
        "library",
        "late",
        "absent",
    ] {
        let site = Site::new(SITE)?;
        let published = Published::new()?;
        let mut update = published.add(1, &[source("ads", ADS)])?;
        let rules = published.rules();
        let base = rules.join(format!("{}.rules", update.base));
        let list = rules.join(format!("{}.json", update.lists[0]));
        let mut script = library();
        match case {
            "missing" => fs::remove_file(base)?,
            "damaged" => fs::write(base, b"damaged")?,
            "list missing" => fs::remove_file(list)?,
            "list damaged" => fs::write(list, "[]")?,
            "no lists" => update.lists.clear(),
            "library" => {
                script = published.rules().join("library.json");
                fs::write(&script, "[]")?;
            }
            _ => {}
        }
        let mut helper = Helper::with(&published, &script)?;
        if !matches!(case, "late" | "absent") {
            helper.rules(&update)?;
        }
        // The helper may already have stopped reading.
        let _ = helper.open(1, site.url("page/"), None);
        if case == "late" {
            let _ = helper.rules(&update);
        }
        let status = helper.exit()?;
        assert_eq!(status.code(), Some(RULES_UNUSABLE), "{case}");
        assert_eq!(site.total(), 0, "{case}");
    }
    Ok(())
}

#[test]
#[ignore = "Requires the WebKitGTK runtime"]
fn the_first_page_is_blocked_and_an_exception_reaches_another_list() -> Result<()> {
    let site = Site::new(SITE)?;
    let published = Published::new()?;
    let update = published.add(1, &[source("ads", ADS), source("unbreak", UNBREAK)])?;
    let mut helper = Helper::start(&published)?;
    helper.rules(&update)?;
    helper.open(1, site.url("page/"), None)?;
    helper.applied(1, 1)?;
    helper.title(1, "ran fnn")?;
    assert_eq!(site.count("ads/a.js"), 0);
    helper.load(1, site.url("page/frame"), "frame blocked")?;
    assert_eq!(site.count("ads/frame.js"), 0);
    Ok(())
}

/// Rules for one type must reach that type and leave the others alone.
#[test]
#[ignore = "Requires the WebKitGTK runtime"]
fn rules_for_sockets_and_pings_apply_to_just_those() -> Result<()> {
    let site = Site::new(SITE)?;
    let published = Published::new()?;
    let rules =
        "||ads.localhost^$websocket\n||new.localhost^$ping\n||free.localhost^$~websocket,~ping";
    let update = published.add(1, &[source("typed", rules)])?;
    let mut helper = Helper::start(&published)?;
    helper.rules(&update)?;
    helper.open(1, site.url("page/typed"), None)?;
    helper.title(1, "typed done")?;
    helper.pump(Duration::from_millis(300))?;
    for (name, arrived) in [
        ("ads/socket", false),
        ("ads/ping", true),
        ("ads/fetch", true),
        ("new/socket", true),
        ("new/ping", false),
        ("new/fetch", true),
        ("free/socket", true),
        // A beacon has WebKit's type "other". Excluding pings can't spare it.
        ("free/ping", false),
        ("free/fetch", false),
    ] {
        assert_eq!(site.count(name) > 0, arrived, "{name}");
    }
    Ok(())
}

fn off(host: &str) -> Vec<SiteRule> {
    vec![SiteRule {
        host: format!("{host}.localhost"),
        exact: false,
        on: false,
    }]
}

#[test]
#[ignore = "Requires the WebKitGTK runtime"]
fn a_site_switch_applies_from_the_next_document_and_only_there() -> Result<()> {
    let site = Site::new(SITE)?;
    let published = Published::new()?;
    let mut update = published.add(1, &[source("ads", ADS)])?;
    let mut helper = Helper::start(&published)?;
    helper.rules(&update)?;
    helper.open(1, site.url("page/"), None)?;
    helper.title(1, "ran fn")?;
    update.generation = 2;
    update.overlay.sites = off("page");
    helper.rules(&update)?;
    helper.applied(1, 2)?;
    helper.web(1, WebAction::Reload { fresh: true })?;
    helper.title(1, "ran afnn")?;
    helper.load(1, site.url("page/frame"), "frame open")?;
    // A different site in the same view gets its lists back.
    helper.load(1, site.url("other/"), "ran fn")?;
    // The page cache restores a document without a response.
    helper.web(1, WebAction::Back)?;
    helper.until("lists off again", |_, e| {
        matches!(e, WebEvent::Filtering { enabled: false, .. })
    })?;
    update.generation = 3;
    update.overlay.sites.clear();
    helper.rules(&update)?;
    helper.applied(1, 3)?;
    helper.load(1, site.url("page/two"), "ran fn")?;
    // The whole Space off, then one view with its own choice.
    update.generation = 4;
    update.overlay.enabled = false;
    helper.rules(&update)?;
    helper.applied(1, 4)?;
    helper.load(1, site.url("page/three"), "ran afnn")?;
    helper.open(2, site.url("page/"), Some(true))?;
    helper.applied(2, 4)?;
    helper.title(2, "ran fn")
}

#[test]
#[ignore = "Requires the WebKitGTK runtime"]
fn an_important_block_beats_an_exception_from_another_list() -> Result<()> {
    let site = Site::new(SITE)?;
    let published = Published::new()?;
    let update = published.add(
        1,
        &[
            source("ads", "||ads.localhost^\n||new.localhost^$important"),
            source("unbreak", "@@||ads.localhost^\n@@||new.localhost^"),
        ],
    )?;
    let mut helper = Helper::start(&published)?;
    helper.rules(&update)?;
    helper.open(1, site.url("page/"), None)?;
    helper.title(1, "ran afn")?;
    assert_eq!(site.count("new/n.js"), 0);
    Ok(())
}

/// Enough rules to keep WebKit busy while a page opens.
fn many() -> String {
    (0..39_000)
        .map(|i| format!("||host{i}.example/banner{}/*.gif\n", i * 7919))
        .collect()
}

#[test]
#[ignore = "Requires the WebKitGTK runtime"]
fn old_lists_stay_attached_until_every_new_one_is_ready() -> Result<()> {
    let site = Site::new(SITE)?;
    let published = Published::new()?;
    let first = published.add(1, &[source("ads", ADS)])?;
    let big = many();
    let next = published.add(
        2,
        &[
            source("ads", ADS),
            source("new", "||new.localhost^"),
            source("big", &big),
        ],
    )?;
    let mut helper = Helper::start(&published)?;
    helper.rules(&first)?;
    helper.open(1, site.url("page/"), None)?;
    helper.title(1, "ran fn")?;
    helper.rules(&next)?;
    helper.load(1, site.url("page/two"), "ran fn")?;
    ensure!(
        !helper
            .seen
            .iter()
            .any(|(_, e)| *e == WebEvent::RulesApplied(2)),
        "The compile finished before the page. Use more rules."
    );
    assert_eq!(site.count("ads/a.js"), 0);
    helper.applied(1, 2)?;
    helper.load(1, site.url("page/three"), "ran f")?;
    helper.shutdown()?;

    // A new process starts on complete lists, even if newer ones are not.
    let third = published.add(
        3,
        &[source("big", &big), source("free", "||free.localhost^")],
    )?;
    let mut helper = Helper::start(&published)?;
    let start = Instant::now();
    helper.rules(&third)?;
    helper.open(1, site.url("page/"), None)?;
    helper.title(1, "ran f")?;
    ensure!(
        !helper
            .seen
            .iter()
            .any(|(_, e)| *e == WebEvent::RulesApplied(3))
    );
    eprintln!("First page on the previous lists: {:?}", start.elapsed());
    helper.applied(1, 3)?;
    eprintln!("New lists ready: {:?}", start.elapsed());
    helper.load(1, site.url("page/two"), "ran ann")
}

#[test]
#[ignore = "Requires the WebKitGTK runtime"]
fn a_spaces_own_rules_never_reach_the_shared_folder() -> Result<()> {
    const MARK: &str = "marker-7c1f";
    let site = Site::new(SITE)?;
    let published = Published::new()?;
    let mut update = published.add(1, &[source("ads", ADS)])?;
    update.overlay.rules = format!("||free.localhost^\n||{MARK}.example^\n{UNBREAK}");
    let mut helper = Helper::start(&published)?;
    helper.rules(&update)?;
    helper.open(1, site.url("page/"), None)?;
    helper.applied(1, 1)?;
    // WebKit keeps an exception inside its own list. The screen says so.
    helper.title(1, "ran n")?;
    assert!(stored(published.rules().parent().unwrap(), MARK)?.is_empty());
    assert!(stored(helper.home.path(), MARK)?.is_empty());
    helper.pump(Duration::from_millis(200))?;
    helper.shutdown()?;
    assert!(stored(helper.home.path(), MARK)?.is_empty());
    Ok(())
}

/// WebKitGTK names no frame before a request. The helper knows better for
/// most navigations, and those send nothing. A script can still start one
/// request. Nothing of its answer opens. Keep both halves as they are.
#[test]
#[ignore = "Requires the WebKitGTK runtime"]
fn a_stopped_page_never_opens_and_rarely_gets_a_request() -> Result<()> {
    let site = Site::new(SITE)?;
    let published = Published::new()?;
    let stop = Source {
        stop: true,
        ..source("badware", "||evil.localhost^")
    };
    let update = published.add(1, &[source("ads", ADS), stop])?;
    let mut helper = Helper::start(&published)?;
    helper.rules(&update)?;
    helper.open(1, site.url("page/"), None)?;
    helper.title(1, "ran fn")?;
    let evil = site.url("evil/");
    let hop = format!("{}http://evil.localhost:PORT/", site.url("page/go?"));
    for (first, requests) in [
        (evil.clone(), 0),
        (hop, 0),
        // A script changes the address. This one request is the limit.
        (site.url("page/jump"), 1),
    ] {
        helper.seen.clear();
        helper.web(1, WebAction::Load(first.clone()))?;
        helper.until("Stopped", |_, e| {
            *e == WebEvent::Stopped { url: evil.clone() }
        })?;
        helper.pump(Duration::from_millis(400))?;
        ensure!(!helper.seen.iter().any(|(_, e)| matches!(
            e,
            WebEvent::Address { url, .. } | WebEvent::Title { url, .. } if *url == evil
        )));
        assert!(site.count("evil/") <= requests, "{first}");
        assert_eq!(site.count("evil/evil.js"), 0);
    }
    // An embedded one is blocked without covering the page around it.
    helper.seen.clear();
    helper.load(1, site.url("page/embeds"), "around it")?;
    helper.pump(Duration::from_millis(400))?;
    ensure!(
        !helper
            .seen
            .iter()
            .any(|(_, e)| matches!(e, WebEvent::Stopped { .. }))
    );
    assert!(site.count("evil/") <= 1);
    helper.web(1, WebAction::Load(evil.clone()))?;
    helper.until("Stopped", |_, e| {
        *e == WebEvent::Stopped { url: evil.clone() }
    })?;
    helper.seen.clear();
    // Only a page that was just stopped can be confirmed, and only once. Its
    // other requests stay blocked.
    helper.web(1, WebAction::OpenStopped(site.url("other/")))?;
    helper.web(1, WebAction::OpenStopped(evil.clone()))?;
    helper.title(1, "evil")?;
    assert_eq!(site.count("other/") + site.count("evil/evil.js"), 0);
    helper.load(1, site.url("page/"), "ran fn")?;
    helper.web(1, WebAction::Load(evil.clone()))?;
    helper.until("Stopped again", |_, e| {
        *e == WebEvent::Stopped { url: evil.clone() }
    })
}

#[test]
#[ignore = "Requires the WebKitGTK runtime"]
fn a_damaged_update_keeps_the_rules_in_use() -> Result<()> {
    let site = Site::new(SITE)?;
    let published = Published::new()?;
    let update = published.add(1, &[source("ads", ADS)])?;
    let mut helper = Helper::start(&published)?;
    helper.rules(&update)?;
    helper.open(1, site.url("page/"), None)?;
    helper.title(1, "ran fn")?;
    let mut bad = update.clone();
    bad.generation = 2;
    bad.base = "0".repeat(64);
    helper.rules(&bad)?;
    bad.base = update.base.clone();
    bad.generation = 3;
    bad.lists = vec!["1".repeat(64)];
    helper.rules(&bad)?;
    helper.load(1, site.url("page/two"), "ran fn")?;
    helper.pump(Duration::from_millis(300))?;
    ensure!(
        !helper
            .seen
            .iter()
            .any(|(_, e)| matches!(e, WebEvent::RulesApplied(_)))
    );
    helper.send(ProfileCommand::Send {
        id: view(1),
        command: mellow_surface::Control::Close,
    })?;
    Ok(())
}

/// Scriptlets run before the page's own code, in every frame, and nothing
/// of the isolated world shows up in the page.
#[test]
#[ignore = "Requires the WebKitGTK runtime"]
fn document_rules_are_in_place_before_the_page_runs() -> Result<()> {
    let site = Site::new(SITE)?;
    let published = Published::new()?;
    let rules = "page.localhost##+js(set-constant, flag, true)
inner.localhost##+js(set-constant, flag, false)
page.localhost###named
page.localhost###far:has-text(Sponsored)
##.generic-advert";
    let mut update = published.add(1, &[source("ads", ADS), source("cosmetic", rules)])?;
    let mut helper = Helper::start(&published)?;
    helper.rules(&update)?;
    helper.open(1, site.url("page/scripts"), None)?;
    helper.title(1, "run true false false false false 00 00 undefined")?;
    update.generation = 2;
    update.overlay.sites = off("page");
    helper.rules(&update)?;
    helper.applied(1, 2)?;
    helper.load(
        1,
        site.url("page/scripts"),
        "run unset true true true 11 11 undefined",
    )
}

#[test]
#[ignore = "Requires the WebKitGTK runtime"]
fn the_largest_update_arrives_whole() -> Result<()> {
    let site = Site::new(SITE)?;
    let published = Published::new()?;
    let mut update = published.add(1, &[source("ads", ADS)])?;
    update.overlay.sites = (0..1_999)
        .map(|i| SiteRule {
            host: format!("section-{i}.a-rather-long-newspaper-name-{i}.example"),
            exact: false,
            on: false,
        })
        .chain(off("page"))
        .collect();
    let line = "||tracker.example^$third-party,image\n";
    update.overlay.rules = line.repeat(48 * 1024 / line.len());
    let only = update.lists[0].clone();
    update.lists = (0..31)
        .map(|i| format!("{i:064x}"))
        .chain([only.clone()])
        .collect();
    assert!(update.valid());
    // Missing lists are refused only after the whole command was read.
    let mut helper = Helper::start(&published)?;
    helper.rules(&update)?;
    assert_eq!(helper.exit()?.code(), Some(RULES_UNUSABLE));
    update.lists = vec![only];
    let mut helper = Helper::start(&published)?;
    helper.rules(&update)?;
    helper.open(1, site.url("page/"), None)?;
    helper.applied(1, 1)?;
    helper.title(1, "ran afnn")
}

/// Every list of the real conversion must pass WebKit's own compiler. The
/// printed time is what a first start without compiled lists would wait.
/// Set MELLOW_TEST_LISTS to a folder of .txt files to measure another choice.
#[test]
#[ignore = "Requires the WebKitGTK runtime"]
fn webkit_accepts_all_of_the_real_lists() -> Result<()> {
    use std::io::Read;
    let mut lists = Vec::new();
    if let Some(folder) = std::env::var_os("MELLOW_TEST_LISTS") {
        for entry in fs::read_dir(folder)? {
            lists.push(fs::read_to_string(entry?.path())?);
        }
    } else {
        for name in ["easylist", "easyprivacy"] {
            let path = format!("../../crates/blocking/data/{name}.txt.gz");
            let mut text = String::new();
            flate2::read::GzDecoder::new(fs::File::open(path)?).read_to_string(&mut text)?;
            lists.push(text);
        }
    }
    lists.extend([ADS.into(), UNBREAK.into()]);
    let sources: Vec<_> = lists.iter().map(|text| source("list", text)).collect();
    let site = Site::new(SITE)?;
    let published = Published::new()?;
    let small = published.add(1, &[source("ads", ADS), source("unbreak", UNBREAK)])?;
    let update = published.add(1, &sources)?;
    ensure!(update.lists.len() > 1, "These lists should be split.");
    for name in &update.lists {
        let json = fs::read_to_string(published.rules().join(format!("{name}.json")))?;
        let list: Vec<serde_json::Value> = serde_json::from_str(&json)?;
        let blocks = list.iter().filter(|r| r["action"]["type"] == "block");
        ensure!(list.len() <= 40_000, "{} entries", list.len());
        eprintln!("start: {} entries, {} blocks", list.len(), blocks.count());
    }
    for (name, rules, page) in [
        ("first", &update, "page/"),
        ("later", &update, "page/two"),
        ("small", &small, "page/three"),
    ] {
        // No older set may hide the wait.
        if name == "first" {
            assert!(!published.rules().with_file_name("webkit").exists());
        }
        let start = Instant::now();
        let mut helper = Helper::start(&published)?;
        helper.rules(rules)?;
        helper.open(1, site.url(page), None)?;
        helper.applied(1, 1)?;
        let ready = start.elapsed();
        helper.title(1, "ran fnn")?;
        helper.pump(Duration::from_secs(1))?;
        eprintln!(
            "{name} start: {} lists, ready after {ready:?}, {}",
            rules.lists.len(),
            helper.memory()
        );
    }
    Ok(())
}

#[test]
#[ignore = "Requires the WebKitGTK runtime"]
fn a_crash_leaves_no_own_rules_behind_after_the_next_start() -> Result<()> {
    const MARK: &str = "marker-51ab";
    let site = Site::new(SITE)?;
    let published = Published::new()?;
    let mut update = published.add(1, &[source("ads", ADS)])?;
    // Long enough for WebKit to be at work when the helper is killed.
    update.overlay.rules = (0..900)
        .map(|i| format!("||{MARK}-{i}.example/*banner{i}*.gif\n"))
        .collect();
    let shared = published.rules().parent().unwrap().to_owned();
    let mut helper = Helper::start(&published)?;
    helper.rules(&update)?;
    let folder = helper.home.path().join("own-rules");
    let start = Instant::now();
    while !folder.exists() {
        ensure!(start.elapsed() < Duration::from_secs(15), "No compile.");
        std::thread::sleep(Duration::from_micros(200));
    }
    let home = helper.crash()?;
    assert!(folder.exists(), "The helper finished before it was killed.");
    fs::write(folder.join("rest"), MARK)?;
    assert!(stored(&shared, MARK)?.is_empty());
    fs::remove_file(home.path().join("wayland-0")).ok();

    update.overlay.rules.clear();
    let mut helper = Helper::at(home, &published, &library())?;
    helper.rules(&update)?;
    helper.open(1, site.url("page/"), None)?;
    helper.applied(1, 1)?;
    assert!(stored(helper.home.path(), MARK)?.is_empty());
    assert!(stored(&shared, MARK)?.is_empty());
    Ok(())
}

#[test]
#[ignore = "Requires the WebKitGTK runtime"]
fn lists_compiled_ahead_serve_the_first_tab() -> Result<()> {
    let site = Site::new(SITE)?;
    let published = Published::new()?;
    let big = many();
    let update = published.add(1, &[source("big", &big), source("ads", ADS)])?;
    let start = Instant::now();
    assert!(ahead(&published, &update.lists).status()?.success());
    let compiled = start.elapsed();
    let start = Instant::now();
    let mut helper = Helper::start(&published)?;
    helper.rules(&update)?;
    helper.open(1, site.url("page/"), None)?;
    helper.applied(1, 1)?;
    eprintln!(
        "New lists ahead: {compiled:?}, first tab: {:?}",
        start.elapsed()
    );
    helper.title(1, "ran fn")?;
    helper.shutdown()?;

    // A tab that asks first does not wait for the process in the background.
    let next = published.add(2, &[source("new", "||new.localhost^"), source("big", &big)])?;
    fs::remove_dir_all(published.rules().with_file_name("webkit"))?;
    let before = site.count("new/n.js");
    let mut background = ahead(&published, &next.lists).spawn()?;
    let mut helper = Helper::start(&published)?;
    helper.rules(&next)?;
    helper.open(1, site.url("page/"), None)?;
    helper.applied(1, 2)?;
    helper.title(1, "ran afn")?;
    assert_eq!(site.count("new/n.js"), before);
    assert!(background.wait()?.success());
    // Nothing is started for names that can't be lists.
    assert!(!ahead(&published, &["../../etc".into()]).status()?.success());
    Ok(())
}

/// A separator ends a host and can stand in the middle of a rule. Real
/// lists depend on both. Without them a rule blocks a longer name, or nothing.
#[test]
#[ignore = "Requires the WebKitGTK runtime"]
fn separators_keep_their_meaning() -> Result<()> {
    let site = Site::new(SITE)?;
    let published = Published::new()?;
    for (rules, title) in [
        ("||ads.localhost^*/a.js|", "ran fnn"),
        ("||new.local^\n||fre.localhost^", "ran afnn"),
        ("/n.js^\n||free.localhost^", "ran an"),
    ] {
        let update = published.add(1, &[source("rules", rules)])?;
        let mut helper = Helper::start(&published)?;
        helper.rules(&update)?;
        helper.open(1, site.url("page/"), None)?;
        helper.title(1, title)?;
    }
    Ok(())
}

/// Ordinary Spaces share one profile. Whatever one of them chose must never
/// reach a page of another, least of all a page in the background.
#[test]
#[ignore = "Requires the WebKitGTK runtime"]
fn spaces_in_one_profile_keep_their_own_rules() -> Result<()> {
    let site = Site::new(SITE)?;
    let published = Published::new()?;
    let start = published.add(1, &[source("ads", ADS)])?;
    let mut blocking = start.clone();
    blocking.overlay.rules = "||free.localhost^".into();
    let mut off = start.clone();
    off.generation = 9;
    off.overlay.enabled = false;
    let mut helper = Helper::start(&published)?;
    helper.rules(&start)?;
    helper.rules_in(7, &blocking)?;
    helper.rules_in(8, &off)?;
    helper.open_in(7, 1, site.url("page/"))?;
    helper.applied(1, 1)?;
    helper.title(1, "ran n")?;
    helper.open_in(8, 2, site.url("page/"))?;
    helper.applied(2, 9)?;
    helper.title(2, "ran afnn")?;
    // The Space in front has blocking off while the other one loads.
    helper.load(1, site.url("page/two"), "ran n")?;
    helper.load(2, site.url("page/two"), "ran afnn")?;

    // One Space turns a site off. Only its own view hears of it.
    blocking.generation = 2;
    blocking.overlay.sites = self::off("page");
    helper.seen.clear();
    helper.rules_in(7, &blocking)?;
    helper.applied(1, 2)?;
    helper.pump(Duration::from_millis(200))?;
    ensure!(
        !helper
            .seen
            .iter()
            .any(|(_, e)| matches!(e, WebEvent::RulesApplied(_)))
    );
    helper.load(1, site.url("page/three"), "ran afnn")?;

    // A key without rules opens nothing, and the others go on.
    let before = site.total();
    helper.open_in(5, 3, site.url("page/"))?;
    helper.until("no rules", |id, e| {
        id == 3
            && matches!(
                e,
                WebEvent::Failure {
                    code: RULES_UNUSABLE,
                    ..
                }
            )
    })?;
    let mut bad = start.clone();
    bad.base = "0".repeat(64);
    helper.rules_in(6, &bad)?;
    helper.open_in(6, 4, site.url("page/"))?;
    helper.until("bad rules", |id, e| {
        id == 4
            && matches!(
                e,
                WebEvent::Failure {
                    code: RULES_UNUSABLE,
                    ..
                }
            )
    })?;
    helper.web(4, WebAction::Load(site.url("page/")))?;
    for id in [3, 4] {
        helper.send(ProfileCommand::Send {
            id: view(id),
            command: mellow_surface::Control::Close,
        })?;
    }
    helper.pump(Duration::from_millis(200))?;
    assert_eq!(site.total(), before);

    // A Space that closed takes its views and its rules with it.
    helper.send(ProfileCommand::DropSpace(8.try_into()?))?;
    helper.open_in(8, 5, site.url("page/"))?;
    helper.until("a retired key", |id, e| {
        id == 5
            && matches!(
                e,
                WebEvent::Failure {
                    code: RULES_UNUSABLE,
                    ..
                }
            )
    })?;
    helper.load(1, site.url("page/"), "ran afnn")?;
    Ok(())
}
