use mellow_blocking::*;
use std::sync::Arc;

const GECKO: Target = Target {
    flavor: Flavor::Gecko,
    mobile: false,
};
const TOP: &str = "https://shop.example.test/";
const AD: &str = "https://ad.test/ad.js";

fn list(text: &str) -> Source<'_> {
    Source {
        id: "fixture",
        text,
        trust: Trust::Standard,
        stop: false,
    }
}

fn library_bytes() -> Vec<u8> {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../resources/ublock/library.json"
    );
    std::fs::read(path).expect("WP2 shipped library")
}

fn library() -> Arc<Library> {
    Library::open(&library_bytes()).unwrap()
}

fn policy(sources: &[Source<'_>], overlay: Overlay) -> Arc<Policy> {
    let compiled = compile(GECKO, sources).unwrap();
    let base = Base::open(compiled.bytes, compiled.sha256).unwrap();
    Policy::new(base, library(), &overlay).unwrap()
}

fn query(url: &str, kind: Kind) -> Query<'_> {
    Query {
        url,
        source: "https://frame.test/",
        top: TOP,
        kind,
        method: "GET",
    }
}

#[test]
fn a_list_cannot_supply_code() {
    for trust in [Trust::Standard, Trust::Trusted] {
        let text = r#"||ad.test^
shop.example.test##+js(window.LIST_CODE=42)
shop.example.test##^script:has-text(LIST_CODE)
shop.example.test##.ad{background:url(javascript:LIST_CODE)}
||ad.test^$redirect=data:text/javascript,LIST_CODE"#;
        let p = policy(
            &[Source {
                trust,
                ..list(text)
            }],
            Overlay::default(),
        );
        let d = p.document(TOP, TOP);
        assert!(d.scriptlets.is_empty());
        let scripts = page_scripts(TOP, &d);
        assert!(!scripts.main.contains("LIST_CODE"));
        assert!(!scripts.isolated.contains("LIST_CODE"));
        assert_eq!(p.check(&query(AD, Kind::Script)), Verdict::Block);
    }
}

#[test]
fn only_trusted_sources_get_privileged_scriptlets() {
    let text = "||ad.test^\nshop.example.test##+js(trusted-set-cookie, optin, yes)";
    assert_eq!(inspect(text, Trust::Standard).needs_trust, 1);
    for trust in [Trust::Standard, Trust::Trusted] {
        let p = policy(
            &[Source {
                trust,
                ..list(text)
            }],
            Overlay::default(),
        );
        assert_eq!(
            p.document(TOP, TOP).isolated_scriptlets.is_empty(),
            trust == Trust::Standard
        );
    }
}

#[test]
fn cosmetic_rules_cannot_send_page_data() {
    for value in [
        "url(https://leak.test)",
        "UrL(x)",
        "src(x)",
        "image(x)",
        "image-set(x)",
        "@import",
        r"u\72l(x)",
        "{color:red}",
        "u/**/rl(x)",
        "red;--leak:'private'",
    ] {
        let rule = format!("shop.example.test##.ad:style(background:{value})");
        for trust in [Trust::Standard, Trust::Trusted] {
            let result = inspect(&rule, trust);
            assert_eq!(result.cosmetic, 0, "{rule}");
            assert_eq!(result.errors[0].line, 1, "{rule}");
        }
    }
    for directive in ["report-uri", "report-to"] {
        let rule =
            format!("||shop.example.test^$csp=default-src 'none'; {directive} https://leak.test");
        assert_eq!(inspect(&rule, Trust::Trusted).unsupported, 1);
    }
    assert_eq!(
        inspect("shop.example.test##.ad", Trust::Standard).cosmetic,
        1
    );
}

#[test]
fn site_then_stop_then_owner_then_removeparam_exceptions() {
    let p = policy(
        &[
            list("||ad.test^\n||shop.example.test^$document\n||track.test^$removeparam=tag"),
            Source {
                id: "stop",
                stop: true,
                ..list("||bad.test^\n||other.example.test^")
            },
        ],
        Overlay {
            sites: vec![
                SiteRule {
                    host: "example.test".into(),
                    exact: false,
                    on: false,
                },
                SiteRule {
                    host: "shop.example.test".into(),
                    exact: true,
                    on: true,
                },
            ],
            rules: "@@||ad.test^\n||mine.test^\n@@||track.test/keep$removeparam=tag".into(),
            ..Default::default()
        },
    );
    let bad = Query {
        top: "https://bad.test/",
        ..query("https://bad.test/", Kind::Document)
    };
    assert_eq!(p.check(&bad), Verdict::Stop);
    let disabled = "https://other.example.test/";
    assert_eq!(
        p.check(&Query {
            url: disabled,
            top: disabled,
            ..bad
        }),
        Verdict::Allow
    );
    assert_eq!(p.check(&query(TOP, Kind::Document)), Verdict::Allow);
    assert_eq!(p.check(&query(AD, Kind::Script)), Verdict::Allow);
    let mine = query("https://mine.test/", Kind::Image);
    assert_eq!(p.check(&mine), Verdict::Block);
    assert_eq!(
        p.check(&Query {
            top: "https://other.example.test/",
            ..mine
        }),
        Verdict::Allow
    );
    assert_eq!(
        p.check(&query("https://track.test/keep?tag=1", Kind::Fetch)),
        Verdict::Allow
    );
    assert_eq!(
        p.check(&query("https://track.test/drop?tag=1&x=2", Kind::Fetch)),
        Verdict::Rewrite("https://track.test/drop?x=2".into())
    );
}

#[test]
fn self_check_requires_working_network_and_cosmetic_engines() {
    let p = policy(
        &[list("||ad.test^\nshop.example.test##.ad")],
        Overlay::default(),
    );
    assert!(p.self_check());
    assert_eq!(p.check(&query(AD, Kind::Script)), Verdict::Block);
    assert_eq!(
        p.check(&query("https://good.test/", Kind::Script)),
        Verdict::Allow
    );
    assert!(p.document(TOP, TOP).css.contains(".ad"));
}

#[test]
fn a_flipped_byte_is_refused_before_deserialization() {
    let mut c = compile(GECKO, &[list("||ad.test^")]).unwrap();
    c.bytes[0] ^= 1;
    assert!(matches!(
        Base::open(c.bytes, c.sha256),
        Err(OpenError::Checksum)
    ));
}

#[test]
fn a_changed_library_is_refused() {
    assert!(matches!(Library::open(b"[]"), Err(OpenError::Library)));
}

#[test]
#[cfg(target_pointer_width = "64")]
fn native_index_carries_the_portable_hash_fingerprint() {
    // The full parity check is tests/parity.sh. It runs the WP6 extension
    // against this crate's native output and the shared WP11 corpus.
    let mut file = compile(GECKO, &[list("||ad.test^$script")]).unwrap();
    assert!(file.bytes.starts_with(FORMAT.as_bytes()));
    let offset = FORMAT.find("fx64-").unwrap();
    file.bytes[offset + 2..offset + 4].copy_from_slice(b"32");
    // A perfectly intact file made with the wrong hasher must still fail.
    use sha2::Digest;
    let digest = sha2::Sha256::digest(&file.bytes).into();
    assert!(matches!(
        Base::open(file.bytes, digest),
        Err(OpenError::Version)
    ));
}

#[test]
fn an_unusable_base_cannot_start_a_helper() {
    assert!(Base::open(Vec::new(), [0; 32]).is_err());
}

#[test]
fn the_pinned_library_cannot_be_substituted_even_with_valid_json() {
    let mut bytes = library_bytes();
    assert!(Library::open(&bytes).is_ok());
    bytes.push(b' ');
    assert!(matches!(Library::open(&bytes), Err(OpenError::Library)));
}

#[test]
fn a_new_overlay_cannot_change_an_existing_document() {
    let c = compile(GECKO, &[list("||ad.test^")]).unwrap();
    let base = Base::open(c.bytes, c.sha256).unwrap();
    let library = library();
    let old = Policy::new(base.clone(), library.clone(), &Overlay::default()).unwrap();
    let new = Policy::new(
        base,
        library,
        &Overlay {
            rules: "@@||ad.test^".into(),
            ..Default::default()
        },
    )
    .unwrap();
    let script = query(AD, Kind::Script);
    assert_eq!(new.check(&script), Verdict::Allow);
    assert_eq!(old.check(&script), Verdict::Block);
}

#[test]
fn compiler_rejects_excessive_input_before_building_an_engine() {
    let oversized = "x".repeat(16 * 1024 * 1024 + 1);
    assert!(matches!(
        compile(GECKO, &[list(&oversized)]),
        Err(CompileError::TooLarge(_))
    ));
    let too_many = "||ad.test^\n".repeat(500_001);
    assert!(matches!(
        compile(GECKO, &[list(&too_many)]),
        Err(CompileError::TooManyRules(_))
    ));
}

#[test]
fn the_two_script_worlds_run_safe_self_independently() {
    let rules =
        "shop.example.test##+js(set, fixture, true)\nshop.example.test##+js(set-cookie, ad, 1)";
    let p = policy(&[list(rules)], Overlay::default());
    let scripts = page_scripts(TOP, &p.document(TOP, TOP));
    assert!(scripts.main.contains("function setConstant("));
    assert!(!scripts.main.contains("function setCookie("));
    assert!(scripts.isolated.contains("function setCookie("));
    assert!(!scripts.isolated.contains("function setConstant("));
    let code = format!(
        r#"
        const assert=require('node:assert/strict');
        globalThis.self=globalThis;
        globalThis.window=globalThis;
        globalThis.XMLHttpRequest=class {{ open(){{}} send(){{}} }};
        globalThis.document={{cookie:"",currentScript:null,readyState:"complete"}};
        globalThis.location=new URL("https://else.test/");
        {}
        {}
        assert.equal(document.cookie,"");
        assert.equal(self.fixture,undefined);
        globalThis.location=new URL("{TOP}#hash");
        {}
        {}
        assert.equal(self.fixture,true);
        assert.match(document.cookie,/^ad=1/);
        assert.equal(self.scriptletGlobals,undefined);
    "#,
        scripts.main, scripts.isolated, scripts.main, scripts.isolated
    );
    use std::{
        io::Write,
        process::{Command, Stdio},
    };
    let mut child = Command::new("node").stdin(Stdio::piped()).spawn().unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(code.as_bytes())
        .unwrap();
    assert!(child.wait().unwrap().success());
}

#[test]
fn redirect_resources_must_be_named_public_replacements() {
    for name in [
        "noop.js",
        "google-ima-dai.js",
        "click2load.html",
        "set-constant.js",
    ] {
        let rule = format!("||ad.test^$redirect={name}");
        let p = policy(
            &[Source {
                trust: Trust::Trusted,
                ..list(&rule)
            }],
            Overlay::default(),
        );
        let verdict = p.check(&query(AD, Kind::Script));
        if name == "noop.js" {
            assert!(matches!(verdict,Verdict::Replace{mime,..} if mime=="application/javascript"));
        } else {
            assert_eq!(verdict, Verdict::Block, "{name}");
        }
    }
}

#[test]
fn isolated_procedures_observe_the_frame_under_the_top_site_switch() {
    let rules = "shop.example.test##.sponsor:has-text(Paid):remove()\nshop.example.test##.hide\n##.dynamic\n##.excepted\nshop.example.test#@#.excepted\n||shop.example.test^$csp=script-src 'none'";
    let p = policy(
        &[list(rules)],
        Overlay {
            sites: vec![SiteRule {
                host: "disabled.test".into(),
                exact: false,
                on: false,
            }],
            ..Default::default()
        },
    );
    let off = p.document(TOP, "https://disabled.test/");
    assert!(off.css.is_empty() && off.procedural.is_empty() && off.csp.is_none() && !off.generic);
    let doc = p.document(TOP, TOP);
    assert_eq!(doc.csp.as_deref(), Some("script-src 'none'"));
    assert_eq!(
        p.selectors(&doc, &["dynamic", "excepted"], &[]),
        [".dynamic"]
    );
    assert_eq!(doc.procedural.len(), 1);
    let scripts = page_scripts(TOP, &doc);
    assert!(scripts.main.is_empty());
    let code = format!(
        r#"
        const assert=require('node:assert/strict');
        const location=new URL("{TOP}");
        let removed=false, css="";
        const ad={{textContent:"Paid",remove(){{removed=true;}}}};
        const document={{
            documentElement:{{append(style){{css=style.textContent;}}}},
            querySelectorAll(s){{return s===".sponsor"?[ad]:[];}},
            createElement(){{return {{}};}}
        }};
        class MutationObserver{{observe(){{}} disconnect(){{}}}}
        {}
        assert.match(css,/\.hide/);
        assert.equal(removed,true);
    "#,
        scripts.isolated
    );
    assert!(
        std::process::Command::new("node")
            .args(["-e", &code])
            .status()
            .unwrap()
            .success()
    );
}

#[test]
fn the_same_source_respects_each_adapters_limits() {
    let rules = "||ad.test^$redirect=google-analytics_ga.js\n||track.test^$removeparam=tag\n||shop.example.test^$csp=script-src 'none'\nshop.example.test##+js(set, prop, false)\nshop.example.test##.ad\nshop.example.test##.notice:remove()";
    for flavor in [
        Flavor::Chromium,
        Flavor::Gecko,
        Flavor::Ladybird,
        Flavor::WebKit,
    ] {
        for mobile in [false, true] {
            let compiled = compile(
                Target { flavor, mobile },
                &[
                    list(rules),
                    Source {
                        id: "malware",
                        stop: true,
                        ..list("||bad.test^")
                    },
                ],
            )
            .unwrap();
            let base = Base::open(compiled.bytes, compiled.sha256).unwrap();
            let p = Policy::new(base, library(), &Overlay::default()).unwrap();
            assert!(p.self_check());
            let frame = p.document(TOP, TOP);
            assert!(frame.css.contains(".ad"));
            assert_eq!(
                frame.csp.is_some(),
                matches!(flavor, Flavor::Ladybird | Flavor::Gecko)
            );
            assert_eq!(frame.scriptlets.is_empty(), flavor == Flavor::Ladybird);
            assert_eq!(frame.procedural.is_empty(), flavor == Flavor::Ladybird);
            assert_eq!(
                p.check(&query("https://bad.test/", Kind::Document)),
                Verdict::Stop
            );
            assert_eq!(
                matches!(
                    p.check(&query("https://track.test/?tag=1", Kind::Fetch)),
                    Verdict::Rewrite(_)
                ),
                flavor != Flavor::WebKit && !(mobile && flavor == Flavor::Chromium)
            );
            assert_eq!(
                matches!(p.check(&query(AD, Kind::Script)), Verdict::Replace { .. }),
                matches!(flavor, Flavor::Chromium | Flavor::Gecko)
            );
        }
    }
}

#[test]
fn aliases_and_unprefixed_privileged_scriptlets_also_need_trust() {
    for name in [
        "trusted-prevent-xhr",
        "prevent-clipboard-write",
        "replace-node-text",
        "rpnt",
    ] {
        let rule = format!("shop.example.test##+js({name}, arg)");
        assert_eq!(inspect(&rule, Trust::Standard).needs_trust, 1, "{name}");
        let p = policy(
            &[list("||ad.test^")],
            Overlay {
                rules: rule,
                ..Default::default()
            },
        );
        let d = p.document(TOP, TOP);
        assert!(d.scriptlets.is_empty() && d.isolated_scriptlets.is_empty());
    }
}

#[test]
fn cert_pl_bare_domains_are_hosts_even_among_ordinary_rules() {
    let rules = "! CERT.PL format\nFraud.Example.test\n||tracker.test^$script\n127.0.0.1 ads.test\n/banner.js$script\nshop.example.test##.ad";
    assert_eq!(inspect(rules, Trust::Standard).network, 4);
    let p = policy(&[list(rules)], Overlay::default());
    for url in [
        "https://fraud.example.test/a",
        "https://cdn.fraud.example.test:8080/",
        "https://tracker.test/a",
        "https://ads.test/",
        "https://cdn.test/banner.js",
    ] {
        assert_eq!(p.check(&query(url, Kind::Script)), Verdict::Block, "{url}");
    }
    for url in [
        "https://notfraud.example.test/",
        "https://fraud.example.test.other/",
        "https://other.test/fraud.example.test",
        "https://other.test/?url=fraud.example.test",
    ] {
        assert_eq!(p.check(&query(url, Kind::Script)), Verdict::Allow, "{url}");
    }
    assert!(p.document(TOP, TOP).css.contains(".ad"));
}
