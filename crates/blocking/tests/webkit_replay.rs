//! Engine-free check of the JSON sent to WebKit, run by parity.sh.
//! These are the trigger fields we emit, not a general WebKit interpreter.
#![cfg(not(target_arch = "wasm32"))]
use adblock::request::Request;
use mellow_blocking::{Flavor, Kind, Target, Verdict, WebKitList, webkit_lists};
use mellow_probe::corpus::{Page, replay};
use regex::bytes::RegexSetBuilder;
use serde_json::Value;
use std::{
    env,
    path::{Path, PathBuf},
    time::Instant,
};

struct Load {
    id: String,
    url: String,
    top_host: String,
    kind: &'static str,
    original: Kind,
    party: &'static str,
    expected: bool,
    preflight: bool,
}

fn applies(trigger: &Value, load: &Load) -> bool {
    let matches = |field: &str, value: &str| {
        trigger[field]
            .as_array()
            .is_none_or(|a| a.iter().any(|v| v == value))
    };
    let domain = |names: &Vec<Value>| {
        names.iter().any(|name| {
            let d = name.as_str().unwrap();
            if let Some(suffix) = d.strip_prefix('*') {
                load.top_host == suffix
                    || load
                        .top_host
                        .strip_suffix(suffix)
                        .is_some_and(|s| s.ends_with('.'))
            } else {
                load.top_host == d
            }
        })
    };
    // WebKit's "other" includes hyperlink auditing pings.
    (matches("resource-type", load.kind)
        || (load.kind == "ping" && matches("resource-type", "other")))
        && matches("load-type", load.party)
        && matches(
            "load-context",
            if load.original == Kind::Document {
                "top-frame"
            } else {
                "child-frame"
            },
        )
        && trigger["if-domain"].as_array().is_none_or(domain)
        && !trigger["unless-domain"].as_array().is_some_and(domain)
}

fn evaluate(lists: &[WebKitList], loads: &[Load]) -> Vec<bool> {
    let mut blocked = vec![false; loads.len()];
    let mut total = 0;
    for list in lists {
        let entries: Vec<Value> = serde_json::from_str(&list.json).unwrap();
        assert!(entries.len() <= 40_000);
        let blocks = entries
            .iter()
            .filter(|e| e["action"]["type"] == "block")
            .count();
        eprintln!("{} entries, {blocks} blocks", entries.len());
        total += blocks;
        let mut local = vec![false; loads.len()];
        // Match a bounded set at a time, keeping source order. Each list has
        // its own ignore-previous-rules scope. Any list can block a load.
        for batch in entries.chunks(256) {
            let patterns = batch.iter().map(|e| {
                let t = &e["trigger"];
                let pattern = t["url-filter"].as_str().unwrap();
                if t["url-filter-is-case-sensitive"] == true {
                    pattern.to_owned()
                } else {
                    format!("(?i){pattern}")
                }
            });
            let set = RegexSetBuilder::new(patterns)
                .unicode(false)
                .build()
                .unwrap();
            for (load, result) in loads.iter().zip(&mut local) {
                for i in set.matches(load.url.as_bytes()) {
                    if applies(&batch[i]["trigger"], load) {
                        *result = batch[i]["action"]["type"] == "block";
                    }
                }
            }
        }
        for (result, hit) in blocked.iter_mut().zip(local) {
            *result |= hit;
        }
    }
    eprintln!("{total} blocks across {} lists", lists.len());
    blocked
}

fn resource(kind: Kind) -> &'static str {
    match kind {
        Kind::Document | Kind::Frame => "document",
        Kind::Style => "style-sheet",
        Kind::Fetch => "fetch",
        Kind::Other | Kind::Object => "other",
        Kind::Script => "script",
        Kind::Image => "image",
        Kind::Font => "font",
        Kind::Media => "media",
        Kind::Ping => "ping",
        Kind::WebSocket => "websocket",
        Kind::Popup => "popup",
    }
}

#[test]
#[ignore = "Run parity.sh with the audited corpus in release mode"]
fn webkit_matches_recorded_network_decisions() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let pages = env::var_os("MELLOW_PARITY_PAGES")
        .map(PathBuf::from)
        .unwrap_or_else(|| root.join("crates/host/tests/corpus/pages"));
    let core = replay::core(&root, "gecko").unwrap();
    let mut loads = Vec::new();
    for page in Page::read_all(&pages).unwrap() {
        let top_host = Request::new(&page.top, "", "document", "GET")
            .unwrap()
            .hostname;
        for (index, q) in page.queries().enumerate() {
            let req = Request::new(q.url, q.top, "other", q.method).unwrap();
            loads.push(Load {
                id: format!("{}#{index}", page.id),
                url: q.url.to_owned(),
                top_host: top_host.clone(),
                original: q.kind,
                preflight: q.kind == Kind::Other && q.method == "OPTIONS",
                kind: resource(q.kind),
                party: if req.is_third_party {
                    "third-party"
                } else {
                    "first-party"
                },
                // A replacement also prevents the original network request.
                // Document stops are handled separately in the helper.
                expected: matches!(core.check(&q), Verdict::Block | Verdict::Replace { .. }),
            });
        }
    }
    assert!(!loads.is_empty());
    let lists = replay::default_lists(&root.join("resources/lists")).unwrap();
    let target = Target {
        flavor: Flavor::WebKit,
        mobile: false,
    };
    let start = Instant::now();
    let chunks = webkit_lists(target, &replay::sources(&lists), "").unwrap();
    eprintln!("WebKit export {:?}", start.elapsed());

    // The seven cross-site OPTIONS loads name the destination as their
    // own source. The core sees a first-party request. WebKit compares to
    // the top page, so an untyped third-party rule still blocks it.
    const PREFLIGHTS: &[&str] = &[
        "9292#59",
        "9292#80",
        "linda#100",
        "ns#93",
        "rtl#157",
        "weather#35",
        "weather#79",
    ];
    let mut differences = 0;
    let mut unexpected = Vec::new();
    for (load, blocked) in loads.iter().zip(evaluate(&chunks, &loads)) {
        if blocked != load.expected {
            differences += 1;
            if !(blocked && load.preflight && PREFLIGHTS.contains(&load.id.as_str())) {
                unexpected.push((&load.id, blocked));
            }
        }
    }
    eprintln!("{differences} differences in {} requests", loads.len());
    assert!(unexpected.is_empty(), "{unexpected:?}");
}
