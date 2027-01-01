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
