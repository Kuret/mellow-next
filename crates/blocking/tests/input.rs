use mellow_blocking::*;

const GECKO: Target = Target {
    flavor: Flavor::Gecko,
    mobile: false,
};

#[test]
fn nested_conditions_select_the_engine_and_form_factor() {
    let rules = "!#if (env_chromium || env_firefox) && !env_safari\nx\n!#if env_mobile\ny\n!#else\nz\n!#endif\n!#else\nw\n!#endif";
    for (flavor, mobile, expected) in [
        (Flavor::Chromium, true, "xy"),
        (Flavor::Gecko, false, "xz"),
        (Flavor::WebKit, false, "w"),
        (Flavor::Ladybird, false, "w"),
    ] {
        assert_eq!(
            preprocess(rules, Target { flavor, mobile })
                .lines()
                .collect::<String>(),
            expected
        );
    }
    for bad in [
        "!#else\nx",
        "a\n!#if env_firefox\nx",
        "a\n!#include x",
        "!#if (\nx\n!#endif",
    ] {
        assert!(preprocess(bad, GECKO).is_empty());
    }
}

#[test]
fn list_preview_reports_original_lines_without_echoing_content() {
    let summary = inspect(
        "! comment\n127.0.0.1 ads.test\n\nshop.test##.ad\nshop.test##+js(noop)\nshop.test##+js(trusted-set-cookie)\nshop.test##.ad:style(background:url(secret))",
        Trust::Standard,
    );
    assert_eq!(
        (
            summary.network,
            summary.cosmetic,
            summary.scriptlets,
            summary.needs_trust,
            summary.unsupported
        ),
        (1, 1, 1, 1, 1)
    );
    assert_eq!(summary.errors.last().unwrap().line, 7);
    assert!(!summary.errors.last().unwrap().reason.contains("secret"));
    let bad = "shop.test##.ad:style(background:url(secret))\n".repeat(220);
    assert_eq!(inspect(&bad, Trust::Trusted).errors.len(), 200);
}

#[test]
fn malformed_or_deep_rules_do_not_abort_the_compiler() {
    for s in [
        "#".repeat(2048),
        "(".repeat(8192),
        format!("a.test##{}a{}", ":is(".repeat(1000), ")".repeat(1000)),
        "!#if env_mobile\n".repeat(5000),
        "\0\r\n\u{202e}".repeat(50),
        "x.test##+js(a,\\".repeat(200),
        "/(".repeat(20000),
        "||😀.test^$csp=report-to x".to_owned(),
    ] {
        let _ = inspect(&s, Trust::Trusted);
        let sources = [Source {
            id: "bad",
            text: &s,
            trust: Trust::Trusted,
            stop: false,
        }];
        let _ = compile(GECKO, &sources);
        let _ = webkit_lists(GECKO, &sources, "");
        let _ = ladybird_text(GECKO, &sources);
    }
}

#[test]
fn peter_lowe_hosts_and_scriptlet_objects() {
    // Peter Lowe's hosts format, including its initial comment.
    let excerpt = "# Blocklist for use with hosts files to block ads, trackers, and other nasty things\n#\n127.0.0.1 1-1ads.com\n127.0.0.1 101com.com\n127.0.0.1 180hits.de\n0.0.0.0 ads.example # local";
    assert_eq!(inspect(excerpt, Trust::Standard).network, 4);
    let unsupported = r#"x.com##+js(proxy-apply-config, {"skipToString":true})"#;
    assert_eq!(inspect(unsupported, Trust::Trusted).unsupported, 1);
}

#[test]
fn no_truncation_or_single_bit_damage_is_accepted() {
    let source = Source {
        id: "test",
        text: "||ads.test^\nexample.test##.ad",
        trust: Trust::Standard,
        stop: false,
    };
    let compiled = compile(GECKO, &[source]).unwrap();
    let mut bytes = compiled.bytes;
    assert!(Base::open(bytes.clone(), compiled.sha256).is_ok());
    for end in (0..bytes.len()).step_by(7).chain([bytes.len() - 1]) {
        assert!(Base::open(bytes[..end].to_vec(), compiled.sha256).is_err());
    }
    for i in (0..bytes.len()).step_by(11) {
        bytes[i] ^= 1 << (i % 8);
        assert!(matches!(
            Base::open(bytes.clone(), compiled.sha256),
            Err(OpenError::Checksum)
        ));
        bytes[i] ^= 1 << (i % 8);
    }
    bytes[0] ^= 1;
    use sha2::Digest;
    let digest = sha2::Sha256::digest(&bytes).into();
    assert!(matches!(Base::open(bytes, digest), Err(OpenError::Version)));
}

#[test]
fn compile_applies_conditions_before_counting_hosts() {
    let source = Source {
        id: "test",
        text: "!#if env_firefox\n127.0.0.1 1-1ads.com\n!#else\n##.hide\n!#endif",
        trust: Trust::Standard,
        stop: false,
    };
    let result = compile(GECKO, &[source]).unwrap();
    assert_eq!(result.lists["test"].network, 1);
    assert_eq!(result.lists["test"].cosmetic, 0);
}

#[test]
fn a_broken_directive_cannot_silently_drop_one_list() {
    let source = Source {
        id: "ok",
        text: "||ad.test^",
        trust: Trust::Standard,
        stop: false,
    };
    for text in [
        "!#if env_mobile\n||bad.test^",
        "!#include unresolved.txt",
        "!#else",
    ] {
        let sources = [
            source,
            Source {
                id: "broken",
                text,
                ..source
            },
        ];
        assert!(compile(GECKO, &sources).is_err());
        assert!(webkit_lists(GECKO, &sources, "").is_err());
        assert!(ladybird_text(GECKO, &sources).is_empty());
    }
}

#[test]
fn damaged_lengths_are_rejected_even_with_a_new_digest() {
    use sha2::{Digest, Sha256};
    let compiled = compile(
        GECKO,
        &[Source {
            id: "list",
            text: "||ads.test^",
            trust: Trust::Standard,
            stop: false,
        }],
    )
    .unwrap();
    for pos in [68, 72, 76] {
        for size in [0u32, 1, 39, 40, 41, u32::MAX] {
            let mut bytes = compiled.bytes.clone();
            bytes[pos..pos + 4].copy_from_slice(&size.to_le_bytes());
            let sha256 = Sha256::digest(&bytes).into();
            assert!(Base::open(bytes, sha256).is_err());
        }
    }
}

#[test]
fn directive_errors_name_the_original_list_and_line() {
    let source = Source {
        id: "ok",
        text: "||ad.test^",
        trust: Trust::Standard,
        stop: false,
    };
    for (text, line) in [
        ("! comment\n\n!#if (\n!#endif", 3),
        ("! comment\n!#if env_chromium\n||bad.test^", 2),
        ("!#if env_mobile\n!#else\n!#else\n!#endif", 3),
        ("!#if env_mobile\n!#include unresolved.txt\n!#endif", 2),
        ("\n!#endif", 2),
    ] {
        let sources = [
            source,
            Source {
                id: "custom-7",
                text,
                ..source
            },
        ];
        for error in [
            compile(GECKO, &sources).err(),
            webkit_lists(GECKO, &sources, "").err(),
        ] {
            assert!(
                matches!(error,Some(CompileError::Directive{id,line:n}) if id=="custom-7"&&n==line)
            );
        }
    }
}

#[test]
fn preview_reads_the_permission_of_each_pinned_name_and_alias() {
    let bytes = include_bytes!("../../../resources/ublock/library.json");
    let resources: Vec<adblock::resources::Resource> = serde_json::from_slice(bytes).unwrap();
    let mut unprefixed = Vec::new();
    for r in resources
        .into_iter()
        .filter(|r| r.permission.to_bits() == 1)
    {
        if !r.name.starts_with("trusted-") {
            unprefixed.push(r.name.clone());
        }
        for name in std::iter::once(&r.name).chain(&r.aliases) {
            let rule = format!("example.test##+js({name}, arg)");
            assert_eq!(inspect(&rule, Trust::Standard).needs_trust, 1, "{name}");
            assert_eq!(inspect(&rule, Trust::Trusted).needs_trust, 0, "{name}");
        }
    }
    assert!(
        unprefixed
            .iter()
            .any(|name| name == "prevent-clipboard-write.js")
    );
    assert!(unprefixed.iter().any(|name| name == "google-ima-dai.js"));
}
