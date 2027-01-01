use mellow_blocking::*;
use serde_json::Value;
use sha2::{Digest, Sha256};

const WEBKIT: Target = Target {
    flavor: Flavor::WebKit,
    mobile: false,
};
fn source(text: &str) -> Source<'_> {
    Source {
        id: "list",
        text,
        trust: Trust::Standard,
        stop: false,
    }
}

#[test]
fn webkit_never_broadens_document_or_method_rules() {
    let rules =
        "||doc.test^$document\n||method.test^$method=POST\n||hidden.test^$image\nshop.test##.ad";
    let lists = webkit_lists(WEBKIT, &[], rules).unwrap();
    assert_eq!(lists.len(), 1);
    let list = &lists[0];
    assert!(list.json.contains("hidden"));
    assert!(!list.json.contains("doc\\\\."));
    assert!(!list.json.contains("method"));
    assert!(!list.json.contains(".ad"));
    assert!(list.json.contains("top-frame"));
    assert_eq!(
        list.id,
        format!("{:x}", Sha256::digest(list.json.as_bytes()))
    );
    assert!(
        webkit_lists(WEBKIT, &[], "shop.test##.ad")
            .unwrap()
            .is_empty()
    );
}

#[test]
fn webkit_repeats_exceptions_after_blocks_in_every_chunk() {
    use std::fmt::Write;
    let mut rules = String::from("@@||allowed.test^\n");
    for i in 0..40001 {
        writeln!(rules, "||ad{i}.test^$image").unwrap();
    }
    let lists = webkit_lists(WEBKIT, &[source(&rules)], "@@||owner.test^").unwrap();
    assert!(lists.len() >= 2);
    let mut blocks = 0;
    for list in lists {
        let json: Vec<Value> = serde_json::from_str(&list.json).unwrap();
        assert!(json.len() <= 40000);
        let mut exception = false;
        for rule in &json {
            if rule["action"]["type"] == "block" {
                assert!(!exception);
                blocks += 1;
            } else {
                assert_eq!(rule["action"]["type"], "ignore-previous-rules");
                exception = true;
            }
        }
        assert!(list.json.contains("allowed") && list.json.contains("owner"));
    }
    assert_eq!(blocks, 40001);
}

#[test]
fn ladybird_keeps_only_supported_resources_and_plain_styles() {
    let text = "||one.test^$redirect=noop.js\n||two.test^$image,redirect=unavailable\n||three.test^$redirect-rule=unavailable\nshop.test##.ad\nshop.test##.a:has-text(ad)\nshop.test##+js(set, prop, false)\n127.0.0.1 ads.test";
    let result = ladybird_text(
        Target {
            flavor: Flavor::Ladybird,
            mobile: false,
        },
        &[source(text)],
    );
    assert_eq!(
        result,
        "||one.test^$redirect=noop.js\n||two.test^$image\nshop.test##.ad\n||ads.test^\n"
    );
}

#[test]
fn webkit_important_beats_a_list_exception_in_every_chunk() {
    use std::fmt::Write;
    let mut rules = String::from("||priority.test^$script,important\n");
    for i in 0..40001 {
        writeln!(rules, "||ad{i}.test^$image").unwrap();
    }
    let lists = webkit_lists(
        WEBKIT,
        &[
            source(&rules),
            Source {
                id: "exception",
                ..source("@@||priority.test^$script")
            },
        ],
        "",
    )
    .unwrap();
    assert!(lists.len() > 1);
    for list in lists {
        let json: Vec<Value> = serde_json::from_str(&list.json).unwrap();
        assert!(json.len() <= 40000);
        let matching: Vec<_> = json
            .iter()
            .filter(|rule| {
                rule["trigger"]["url-filter"]
                    .as_str()
                    .unwrap()
                    .contains("priority")
            })
            .map(|r| r["action"]["type"].as_str().unwrap())
            .collect();
        assert_eq!(matching, ["ignore-previous-rules", "block"]);
        assert_eq!(
            json.last().unwrap()["trigger"]["load-context"][0],
            "top-frame"
        );
    }
}

#[test]
fn webkit_owner_overrides_still_win_over_a_list() {
    let rules = "||priority.test^$script,important\n@@||ordinary.test^$script";
    let lists = webkit_lists(
        WEBKIT,
        &[source(rules)],
        "@@||priority.test^$script\n||ordinary.test^$script",
    )
    .unwrap();
    let json: Vec<Value> = serde_json::from_str(&lists[0].json).unwrap();
    for (name, expected) in [("priority", "ignore-previous-rules"), ("ordinary", "block")] {
        let last = json
            .iter()
            .rev()
            .find(|r| r["trigger"]["url-filter"].as_str().unwrap().contains(name))
            .unwrap();
        assert_eq!(last["action"]["type"], expected);
    }
}

fn triggers(text: &str) -> Vec<Value> {
    let list = webkit_lists(WEBKIT, &[], text).unwrap().pop().unwrap();
    let mut entries: Vec<Value> = serde_json::from_str(&list.json).unwrap();
    entries.pop(); // The final top-frame exception.
    entries
}

#[test]
fn webkit_preserves_separators_in_blocks_and_exceptions() {
    let entries = triggers("||t.co^$image\n@@||new.local^\n||ads.localhost^*/a.js|\n/n.js^");
    let patterns: Vec<_> = entries
        .iter()
        .map(|r| r["trigger"]["url-filter"].as_str().unwrap())
        .collect();
    let host = r"^[^:]+:(//)?([^/]+\.)?";
    let sep = "[^a-zA-Z0-9_.%-]";
    assert_eq!(
        patterns,
        [
            format!(r"{host}t\.co{sep}"),
            format!(r"{host}ads\.localhost{sep}.*/a\.js$"),
            format!(r"/n\.js{sep}"),
            r"/n\.js$".to_owned(),
            format!(r"{host}new\.local{sep}"),
        ]
    );
    assert_eq!(
        entries.last().unwrap()["action"]["type"],
        "ignore-previous-rules"
    );
}

#[test]
fn webkit_distinguishes_fetch_from_beacons_and_imports() {
    for (options, expected) in [
        ("ping", vec!["other", "ping"]),
        ("beacon", vec!["other", "ping"]),
        ("other", vec!["other"]),
        ("script,other", vec!["other", "script"]),
        ("xmlhttprequest", vec!["fetch"]),
        ("script", vec!["script"]),
        ("websocket", vec!["websocket"]),
        (
            "ping,websocket,script",
            vec!["other", "ping", "script", "websocket"],
        ),
        ("ping,xhr", vec!["fetch", "other", "ping"]),
    ] {
        let entries = triggers(&format!("||ads.localhost^${options}"));
        assert_eq!(
            entries[0]["trigger"]["resource-type"],
            serde_json::json!(expected)
        );
    }
    let entries = triggers("||ads.localhost^$subdocument,websocket\n@@||ads.localhost^$ping");
    assert_eq!(
        entries[0]["trigger"]["resource-type"],
        serde_json::json!(["websocket"])
    );
    assert_eq!(
        entries[1]["trigger"]["resource-type"],
        serde_json::json!(["document"])
    );
    assert_eq!(
        entries[2]["trigger"]["resource-type"],
        serde_json::json!(["other", "ping"])
    );
    assert_eq!(entries[2]["action"]["type"], "ignore-previous-rules");
}

#[test]
fn webkit_does_not_add_xhr_for_negated_or_patternless_types() {
    let rules = triggers("||ads.localhost^$~xhr\n*$websocket,domain=shop.test");
    let types = rules[0]["trigger"]["resource-type"].as_array().unwrap();
    assert!(types.iter().any(|t| t == "ping"));
    assert!(types.iter().any(|t| t == "websocket"));
    assert!(!types.iter().any(|t| t == "raw" || t == "fetch"));
    let last = &rules.last().unwrap()["trigger"];
    assert_eq!(last["url-filter"], ".*");
    assert_eq!(last["resource-type"], serde_json::json!(["websocket"]));
}

#[test]
fn ladybird_filter_set_preserves_separators() {
    // The pinned LibFetch feeds the exported text directly to FilterSet.
    let text = ladybird_text(
        Target {
            flavor: Flavor::Ladybird,
            mobile: false,
        },
        &[source(
            "||t.co^\n||ads.localhost^*/a.js|\n/n.js^\n@@||new.local^",
        )],
    );
    let mut set = adblock::lists::FilterSet::new(false);
    set.add_filter_list(text, Default::default());
    let engine = adblock::Engine::new_with_filter_set(set);
    for (url, blocked) in [
        ("https://t.co/", true),
        ("https://t.com/", false),
        ("http://ads.localhost:123/a.js", true),
        ("http://new.localhost/n.js", true),
        ("http://new.local/n.js", false),
        ("http://ads.localhost/n.js?x", true),
        ("http://ads.localhost/n.jsx", false),
    ] {
        let request =
            adblock::request::Request::new(url, "https://example.org/", "script", "GET").unwrap();
        assert_eq!(
            engine.check_network_request(&request).should_block(),
            blocked,
            "{url}"
        );
    }
}

#[test]
fn webkit_never_widens_a_patternless_ping_rule_to_worker_imports() {
    for line in [
        "*$ping,third-party",
        "$ping,domain=shop.test",
        "*$beacon,domain=shop.test",
        "|https://$ping",
    ] {
        let rules = triggers(line);
        assert_eq!(
            rules[0]["trigger"]["resource-type"],
            serde_json::json!(["ping"]),
            "{line}"
        );
    }
    let rules = triggers("/track^$ping");
    assert_eq!(
        rules[0]["trigger"]["resource-type"],
        serde_json::json!(["other", "ping"])
    );
}

const LADYBIRD: Target = Target {
    flavor: Flavor::Ladybird,
    mobile: false,
};

fn ladybird_engine(text: &str) -> adblock::Engine {
    let mut set = adblock::lists::FilterSet::new(false);
    set.add_filter_list(format!("{text}\n@@*$document\n"), Default::default());
    adblock::Engine::new_with_filter_set(set)
}

#[test]
fn ladybird_stops_malicious_documents_despite_the_blanket_page_exception() {
    let text = ladybird_text(
        LADYBIRD,
        &[
            Source {
                stop: true,
                ..source(
                    "||evil.test^\n||limited.test^$document,domain=shop.test\n||asset.test^$script\n@@||exception.test^\n/evil[0-9]+$/",
                )
            },
            source("||ordinary.test^"),
        ],
    );
    assert!(text.contains("||evil.test^$document,important\n"));
    assert!(text.contains("||limited.test^$document,important,domain=shop.test\n"));
    assert_eq!(text.matches("$document,important").count(), 2);
    let engine = ladybird_engine(&text);
    for (host, blocked) in [
        ("evil", true),
        ("limited", false),
        ("ordinary", false),
        ("asset", false),
        ("exception", false),
    ] {
        let request = adblock::request::Request::new(
            &format!("https://{host}.test/"),
            "https://other.test/",
            "document",
            "GET",
        )
        .unwrap();
        assert_eq!(
            engine.check_network_request(&request).should_block(),
            blocked,
            "{host}"
        );
    }
}

#[test]
fn ladybird_keeps_parameters_on_excepted_sites_across_lists() {
    let text = ladybird_text(
        LADYBIRD,
        &[
            source("*$removeparam=ref"),
            source("@@||keep.test^$removeparam=ref"),
        ],
    );
    assert!(text.contains("to=~keep.test"));
    let engine = ladybird_engine(&text);
    for (host, rewrite) in [("sub.keep.test", false), ("elsewhere.test", true)] {
        let request = adblock::request::Request::new(
            &format!("https://{host}/?ref=123&x=1"),
            "https://other.test/",
            "xhr",
            "GET",
        )
        .unwrap();
        assert_eq!(
            engine
                .check_network_request(&request)
                .rewritten_url
                .is_some(),
            rewrite,
            "{host}"
        );
    }
    for rules in [
        "*$removeparam=ref\n@@/checkout/$removeparam=ref",
        "*$removeparam=ref,to=keep.test\n@@||keep.test^$removeparam",
    ] {
        assert!(!ladybird_text(LADYBIRD, &[source(rules)]).contains("removeparam=ref"));
    }
}
