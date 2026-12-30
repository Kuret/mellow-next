//! Build the subset that WebKit can enforce without observing requests
//! from another process. Keep the same allow-list ordering as adblock-rust.
use adblock::{content_blocking::CbType, lists::FilterSet};
use flate2::{Compression, write::GzEncoder};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{fs, path::Path};

pub fn compile(filters: FilterSet, output: &Path) {
    let (converted, _) = filters.into_content_blocking().unwrap();
    let mut rules = Vec::new();
    for rule in converted {
        if !matches!(rule.action.typ, CbType::Block | CbType::IgnorePreviousRules) {
            continue;
        }
        let mut value = serde_json::to_value(rule).unwrap();
        // adblock-rust uses a HashSet for this field. Byte-identical
        // inputs should reuse the same compiled native list.
        if let Some(Value::Array(types)) = value["trigger"].get_mut("resource-type") {
            types.sort_unstable_by(|a, b| a.as_str().cmp(&b.as_str()));
        }
        rules.push(value);
    }
    assert!(rules.len() > 100_000);
    // As with the shared blocker, a list exception never re-enables a
    // request to a blocked host. Escape all dots in the host, including
    // the boundary before it, and reject lookalike domain suffixes.
    for domain in mellow_address::filter_domains() {
        let host = domain.replace('.', r"\.");
        rules.push(json!({
            "trigger":{
                "url-filter":format!(r"^https?://([^/:?#@]+\.)?{host}\.?[:/]"),
                "url-filter-is-case-sensitive":true,
                "resource-type":["image","style-sheet","script","font","raw","media"]
            },
            "action":{"type":"block"}
        }));
    }
    // A site may itself have a URL that matches a subresource pattern.
    // Always permit the top-level document the user navigates to.
    rules.push(json!({
        "trigger":{"url-filter":".*", "resource-type":["document"], "load-context":["top-frame"]},
        "action":{"type":"ignore-previous-rules"}
    }));
    // WebCore rejects the complete list above this count, including exceptions.
    assert!(rules.len() <= 150_000);
    let mut writer = GzEncoder::new(Vec::new(), Compression::fast());
    serde_json::to_writer(&mut writer, &rules).unwrap();
    let data = writer.finish().unwrap();
    println!(
        "cargo:rustc-env=MELLOW_FILTER_ID={:x}",
        Sha256::digest(&data)
    );
    fs::write(output.join("webkit.json.gz"), data).unwrap();
}
