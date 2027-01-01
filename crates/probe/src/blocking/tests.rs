use super::*;
use adblock::{
    Engine,
    lists::{FilterSet, ParseOptions},
    request::Request as AdRequest,
    resources::PermissionMask,
};
use mellow_blocking::{
    Base, Flavor, Library, Overlay, Policy, Query, SiteRule, Target, Verdict, compile, page_scripts,
};
use std::io::{Read, Write};

/// What `adblock` itself says, so the tiny lists are real rules and not only
/// text that the stand-in understands.
fn engine(lists: &Lists) -> Engine {
    let mut set = FilterSet::new(true);
    set.add_filter_list(lists.standard.clone(), ParseOptions::default());
    set.add_filter_list(
        lists.trusted.clone(),
        ParseOptions {
            permissions: PermissionMask::from_bits(1),
            ..ParseOptions::default()
        },
    );
    Engine::new_with_filter_set(set)
}

fn adblock_kind(kind: Kind) -> &'static str {
    match kind {
        Kind::Document => "document",
        Kind::Frame => "sub_frame",
        Kind::Style => "stylesheet",
        Kind::Fetch => "xhr",
        kind => crate::corpus::kind_name(kind),
    }
}

/// Every request in the table, with the answer the core should give.
fn requests(site: &Site) -> Vec<(String, String, String, Kind, Answer)> {
    let mut all = Vec::new();
    for fixture in FIXTURES {
        let visit = site.open(fixture.name);
        for part in fixture.parts {
            let Some(request) = part.request else {
                continue;
            };
            let (url, source) = site.request(&visit, &request);
            all.push((url, source, visit.url.clone(), request.kind, request.answer));
        }
    }
    all
}

#[test]
fn the_rules_give_the_expected_answer_in_adblock() {
    for names in [Names::Localhost, Names::Loopback] {
        let site = Site::start(names).unwrap();
        let first = engine(&site.lists());
        let second = engine(&site.updated_lists());
        for (url, source, _, kind, answer) in requests(&site) {
            let engine = match url.contains("/update-next/") {
                true => &second,
                false => &first,
            };
            let request = AdRequest::new(&url, &source, adblock_kind(kind), "GET").unwrap();
            let result = engine.check_network_request(&request);
            let blocks = matches!(answer, Answer::Block | Answer::Replace);
            // A plain rule does match a document. The core ignores that.
            if kind != Kind::Document {
                assert_eq!(result.should_block(), blocks, "{kind:?} {url} {result:?}");
            }
            // adblock has no exceptions to removeparam. The core adds them.
            if !url.contains("/kept.json") {
                let rewritten = result.rewritten_url.is_some();
                assert_eq!(rewritten, answer == Answer::Rewrite, "{url}");
            }
        }
    }
}

#[test]
fn the_stand_in_gives_the_expected_answer() {
    let site = Site::start(Names::Localhost).unwrap();
    let first = StandIn::new(site.names(), false, false);
    let second = StandIn::new(site.names(), true, false);
    let off = StandIn::new(site.names(), false, true);
    for (url, source, top, kind, answer) in requests(&site) {
        let query = Query {
            url: &url,
            source: &source,
            top: &top,
            kind,
            method: "GET",
        };
        let policy = match url.contains("/update-next/") {
            true => &second,
            false => &first,
        };
        let same = match policy.check(&query) {
            Verdict::Allow => answer == Answer::Allow,
            Verdict::Block => answer == Answer::Block,
            Verdict::Stop => answer == Answer::Stop,
            Verdict::Rewrite(to) => answer == Answer::Rewrite && to.ends_with("?keep=1"),
            Verdict::Replace { .. } => answer == Answer::Replace,
        };
        assert!(same, "{kind:?} {url}");
        if top.contains("switched.localhost") {
            assert_eq!(off.check(&query), Verdict::Allow);
        }
    }
}

#[test]
fn rules_and_files_name_their_fixture() {
    for fixture in FIXTURES {
        for rule in fixture.rules.lines() {
            if rule.contains("||") {
                assert!(rule.contains(&format!("/{}", fixture.name)) || fixture.name == "update");
            }
        }
        for part in fixture.parts {
            // A part without any signal proves nothing.
            assert!(!part.off.is_empty() || part.request.is_some());
        }
    }
    let lists = Lists::new(Names::Localhost);
    assert_ne!(lists, Lists::updated(Names::Localhost));
    for text in [&lists.standard, &lists.trusted, &lists.stop] {
        assert!(!text.contains("{page}") && !text.contains("{ads}") && !text.contains("{stop}"));
    }
}

fn get(url: &str) -> (u16, String) {
    let rest = url.strip_prefix("http://").unwrap();
    let (host, path) = rest.split_once('/').unwrap();
    let port = host.split_once(':').unwrap().1;
    let mut stream = std::net::TcpStream::connect(format!("127.0.0.1:{port}")).unwrap();
    let head = format!("GET /{path} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n\r\n");
    stream.write_all(head.as_bytes()).unwrap();
    let mut answer = Vec::new();
    stream.read_to_end(&mut answer).unwrap();
    let answer = String::from_utf8_lossy(&answer).into_owned();
    (answer[9..12].parse().unwrap(), answer)
}

#[test]
fn the_site_serves_every_file_in_the_table() {
    let site = Site::start(Names::Localhost).unwrap();
    for fixture in FIXTURES.iter().filter(|f| !f.holds) {
        let visit = site.open(fixture.name);
        let (status, page) = get(&visit.url);
        assert_eq!(status, 200, "{}", fixture.name);
        for mark in ["@lib", "'@here'", "'@ads'", "'@far'", "'@home'"] {
            assert!(!page.contains(mark), "{}: {mark}", fixture.name);
        }
        for part in fixture.parts {
            let Some(request) = part.request else {
                continue;
            };
            let (url, _) = site.request(&visit, &request);
            let (status, _) = get(&url);
            let expected = match request.file {
                file if file.ends_with("-socket") => 426,
                file if file.starts_with("hop-") => 307,
                file if file.ends_with("-ping") => 204,
                _ => 200,
            };
            assert_eq!(status, expected, "{url}");
            assert!(site.seen(&visit).iter().any(|s| s.file == request.file));
        }
    }
}

#[test]
fn a_wrong_or_missing_signal_fails_the_check() {
    let site = Site::start(Names::Localhost).unwrap();
    let none = Limits::none();
    let visit = site.open("websocket");
    let note = |part: &str, value: &str| {
        let url = format!("{}note?part={part}&value={value}", visit.url);
        assert_eq!(get(&url).0, 204);
    };
    assert!(site.check(&visit, true, &none).is_err());
    note("socket", "blocked");
    note("control", "loaded");
    // The control never reached the server.
    let text = site.check(&visit, true, &none).unwrap_err().to_string();
    assert!(text.contains("allowed-socket"), "{text}");
    get(&format!(
        "{}/websocket/{}/allowed-socket",
        site.origin(Role::Ads),
        visit.id
    ));
    site.check(&visit, true, &none).unwrap();
    // The declared limit of stock CEF is not true for this visit.
    let limits = Limits::of("chromium").unwrap();
    assert!(site.check(&visit, true, &limits).is_err());
    note("socket", "loaded");
    get(&format!(
        "{}/websocket/{}/blocked-socket",
        site.origin(Role::Ads),
        visit.id
    ));
    site.check(&visit, true, &limits).unwrap();
    assert!(site.check(&visit, true, &none).is_err());
    site.check(&visit, false, &limits).unwrap();
}

#[test]
fn a_stopped_page_may_not_send_a_single_request() {
    let site = Site::start(Names::Localhost).unwrap();
    let visit = site.open("stop");
    site.check(&visit, true, &Limits::none()).unwrap();
    get(&visit.url);
    assert!(site.check(&visit, true, &Limits::none()).is_err());
    // WebKitGTK may send the first request, but no other one.
    let webkit = Limits::of("webkit").unwrap();
    site.check(&visit, true, &webkit).unwrap();
    get(&format!("{}favicon.ico", visit.url));
    assert!(site.check(&visit, true, &webkit).is_err());
    let other = site.open("stop");
    get(&format!("{}favicon.ico", other.url));
    assert!(site.check(&other, true, &Limits::none()).is_err());
    let ran = site.open("stop");
    get(&format!("{}note?part=page&value=loaded", ran.url));
    assert!(site.check(&ran, true, &webkit).is_err());
}

#[test]
fn a_held_page_sends_no_script_before_the_release() {
    let site = Site::start(Names::Localhost).unwrap();
    let visit = site.open("update");
    let port = site.ports()[0];
    let mut stream = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
    let path = visit.url.splitn(4, '/').nth(3).unwrap();
    write!(
        stream,
        "GET /{path} HTTP/1.1\r\nHost: a\r\nConnection: close\r\n\r\n"
    )
    .unwrap();
    site.holding(&visit, std::time::Duration::from_secs(5))
        .unwrap();
    let mut first = vec![0; 16 * 1024];
    let n = stream.read(&mut first).unwrap();
    assert!(!String::from_utf8_lossy(&first[..n]).contains("before.js"));
    site.release(&visit);
    let mut rest = String::new();
    stream.read_to_string(&mut rest).unwrap();
    assert!(rest.contains("before.js"));
}

fn library() -> std::sync::Arc<Library> {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    Library::open(&std::fs::read(root.join("resources/ublock/library.json")).unwrap()).unwrap()
}

fn core(lists: &Lists, flavor: Flavor, off: bool) -> std::sync::Arc<Policy> {
    let target = Target {
        flavor,
        mobile: false,
    };
    let compiled = compile(target, &lists.sources()).unwrap();
    for (name, summary) in &compiled.lists {
        // Only the privileged scriptlet in the standard list is refused.
        assert_eq!(summary.unsupported, 0, "{name} {summary:?}");
        let refused = u32::from(name == "fixtures");
        assert_eq!(summary.needs_trust, refused, "{name} {summary:?}");
    }
    let base = Base::open(compiled.bytes, compiled.sha256).unwrap();
    let switch = SiteRule {
        host: "switched.localhost".into(),
        exact: false,
        on: false,
    };
    let overlay = Overlay {
        sites: off.then_some(switch).into_iter().collect(),
        ..Overlay::default()
    };
    Policy::new(base, library(), &overlay).unwrap()
}

#[test]
fn the_core_gives_the_expected_answer() {
    for names in [Names::Localhost, Names::Loopback] {
        let site = Site::start(names).unwrap();
        let first = core(&site.lists(), Flavor::Gecko, false);
        let second = core(&site.updated_lists(), Flavor::Gecko, false);
        let off = core(&site.lists(), Flavor::Gecko, true);
        let mut wrong = Vec::new();
        for (url, source, top, kind, answer) in requests(&site) {
            let query = Query {
                url: &url,
                source: &source,
                top: &top,
                kind,
                method: "GET",
            };
            let policy = match url.contains("/update-next/") {
                true => &second,
                false => &first,
            };
            let verdict = policy.check(&query);
            let same = match &verdict {
                Verdict::Allow => answer == Answer::Allow,
                Verdict::Block => answer == Answer::Block,
                Verdict::Stop => answer == Answer::Stop,
                Verdict::Rewrite(to) => answer == Answer::Rewrite && to.ends_with("?keep=1"),
                Verdict::Replace { .. } => answer == Answer::Replace,
            };
            if !same {
                wrong.push(format!("{kind:?} {url}: {verdict:?}, expected {answer:?}"));
            }
            if top.contains("switched.localhost") {
                assert_eq!(off.check(&query), Verdict::Allow);
            }
        }
        assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    }
}

#[test]
fn the_core_gives_each_document_its_rules() {
    let site = Site::start(Names::Localhost).unwrap();
    let policy = core(&site.lists(), Flavor::Gecko, false);
    let document = |name: &str| {
        let url = site.open(name).url;
        policy.document(&url, &url)
    };
    let page = document("cosmetic");
    assert!(page.css.contains(".mellow-specific"));
    assert!(!page.css.contains(".mellow-excepted") && !page.css.contains(".mellow-ordinary"));
    assert!(!page.procedural.is_empty());
    assert!(page.generic);
    let classes = [
        "mellow-generic-class",
        "mellow-generic-later",
        "mellow-generic-excepted",
    ];
    let found = policy
        .selectors(&page, &classes, &["mellow-generic-id"])
        .join(" ");
    for name in [
        ".mellow-generic-class",
        ".mellow-generic-later",
        "#mellow-generic-id",
    ] {
        assert!(
            found.contains(name) || page.css.contains(name),
            "{name}: {found}"
        );
    }
    assert!(!found.contains("excepted"));
    assert!(document("csp").csp.unwrap().contains("img-src 'none'"));
    assert!(page.csp.is_none());
    let scripts = page_scripts(&site.open("trust").url, &document("trust")).main;
    assert!(scripts.contains("mellowScriptlet") && scripts.contains("mellowTrustedList"));
    assert!(!scripts.contains("mellowStandardList"));
}

#[test]
fn the_navigation_fixture_requires_the_original_post_body() {
    let site = Site::start(Names::Localhost).unwrap();
    let visit = site.open("navigation");
    let send = |method: &str, body: &str| {
        let mut stream = std::net::TcpStream::connect(("127.0.0.1", site.ports()[0])).unwrap();
        write!(stream, "{method} /navigation/{}/post.html HTTP/1.1\r\nHost: page.localhost\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}", visit.id, body.len()).unwrap();
        let mut response = String::new();
        stream.read_to_string(&mut response).unwrap();
        response.split_whitespace().nth(1).unwrap().to_owned()
    };
    assert_eq!(send("GET", ""), "400");
    assert_eq!(send("POST", ""), "400");
    assert_eq!(send("POST", "via=form"), "200");
}
