//! Filter settings through the same calls the screens make. A validator
//! stands in for the core where a test needs a specific line to be refused.
use super::{FilterSource, RULES_LIMIT};
use crate::{
    LabError, RuleError, Session,
    peers::{five, paired, wait_for},
    protected::tests::{new_space, unlock},
};
use mellow_blocking::{LineError, Summary, Trust};
use mellow_model::{Command, FilterEdit, Model};
use std::{path::Path, sync::Arc};

const SHOP: &str = "https://www.shop.example.co.uk:8443/cart?id=1#top";

pub(super) fn checker(text: &str, _: Trust) -> Summary {
    Summary {
        errors: text
            .lines()
            .enumerate()
            .filter(|(_, line)| line.starts_with("bad"))
            .take(200)
            .map(|(i, _)| LineError {
                line: i as u32 + 1,
                reason: "Unknown rule.".into(),
            })
            .collect(),
        ..Summary::default()
    }
}

fn save(s: &Session, text: &str) -> Result<Vec<RuleError>, LabError> {
    s.save_rules_using(String::new(), None, text, checker)
}

fn local() -> (tempfile::TempDir, Session) {
    let dir = tempfile::tempdir().unwrap();
    let session = Session::from_path(dir.path(), None).unwrap();
    (dir, session)
}

fn model(s: &Session) -> Arc<Model> {
    s.client.snapshot().model.clone().unwrap()
}

fn pending(s: &Session) -> usize {
    s.client.snapshot().pending
}

fn rules(s: &Session) -> String {
    s.filter_settings(String::new()).unwrap().rules
}

/// Hosts in the overlay with their scope and switch.
fn sites(s: &Session) -> Vec<(String, bool, bool)> {
    s.filter_overlay("")
        .unwrap()
        .sites
        .into_iter()
        .map(|r| (r.host, r.exact, r.on))
        .collect()
}

fn site(s: &Session, url: &str, exact: bool, on: Option<bool>) -> Result<(), LabError> {
    s.set_site_filtering(String::new(), url.into(), exact, on)
}

#[test]
fn defaults_block_everywhere_and_never_write_a_command() {
    let (_dir, s) = local();
    let before = serde_json::to_string(&*model(&s)).unwrap();
    assert_eq!(s.filter_overlay("").unwrap(), Default::default());
    let view = s.filter_settings(String::new()).unwrap();
    assert!(view.enabled && view.space_enabled.is_none() && view.sites.is_empty());
    assert!(view.rules.is_empty() && !view.rules_trusted);
    s.set_filtering(true).unwrap();
    s.set_space_filtering(String::new(), None).unwrap();
    site(&s, SHOP, false, None).unwrap();
    s.set_rules_trusted(String::new(), false).unwrap();
    assert!(
        s.save_rules(String::new(), "\n\n".into())
            .unwrap()
            .is_empty()
    );
    assert_eq!(pending(&s), 0);
    // An older build can still read this device's stream and checkpoint.
    assert_eq!(serde_json::to_string(&*model(&s)).unwrap(), before);
    assert!(!before.contains("filters"));
}

#[test]
fn a_site_covers_its_registrable_domain_unless_one_host_is_chosen() {
    let (_dir, s) = local();
    for (url, host) in [
        (SHOP, "example.co.uk"),
        ("http://deep.sub.example.nl", "example.nl"),
        ("https://someone.github.io/page", "someone.github.io"),
        ("https://bücher.example/", "xn--bcher-kva.example"),
        ("https://EXAMPLE.org./", "example.org"),
    ] {
        site(&s, url, false, Some(false)).unwrap();
        assert_eq!(sites(&s), [(host.into(), false, false)], "{url}");
        site(&s, url, false, None).unwrap();
        assert!(sites(&s).is_empty());
    }
    // None of these own their subdomains.
    for (url, host) in [
        ("http://localhost:3000/", "localhost"),
        ("http://app.localhost/", "app.localhost"),
        ("http://192.168.1.4:8080/", "192.168.1.4"),
        ("http://[::1]:99/", "[::1]"),
        ("http://intranet/", "intranet"),
        ("https://github.io/", "github.io"),
    ] {
        site(&s, url, false, Some(false)).unwrap();
        assert_eq!(sites(&s), [(host.into(), true, false)], "{url}");
        site(&s, url, false, None).unwrap();
    }
    // A very long query, or one with a pasted code, still has a usable host.
    let long = format!("https://example.nl/?q={}", "a".repeat(20_000));
    site(&s, &long, false, Some(false)).unwrap();
    assert_eq!(sites(&s), [("example.nl".into(), false, false)]);
    for bad in [
        "about:blank",
        "file:///etc/hosts",
        "",
        "https://a@b.test/",
        "example.nl",
    ] {
        let err = site(&s, bad, false, Some(false)).unwrap_err();
        assert!(matches!(err, LabError::Address), "{bad}");
    }
}

#[test]
fn the_most_specific_entry_decides_for_the_page() {
    let (_dir, s) = local();
    site(&s, SHOP, false, Some(false)).unwrap();
    site(&s, SHOP, true, Some(true)).unwrap();
    assert_eq!(
        sites(&s),
        [
            ("example.co.uk".into(), false, false),
            ("www.shop.example.co.uk".into(), true, true),
        ]
    );
    let check = |url: &str| s.filter_site(String::new(), url.into()).unwrap();
    let shop = check(SHOP);
    assert!(shop.on);
    assert_eq!(shop.site, "example.co.uk");
    assert_eq!(shop.host.as_deref(), Some("www.shop.example.co.uk"));
    assert_eq!((shop.site_on, shop.host_on), (Some(false), Some(true)));
    assert_eq!(shop.decided_by, FilterSource::Host);
    let other = check("https://example.co.uk/");
    assert!(!other.on && other.host.is_none());
    assert_eq!(other.decided_by, FilterSource::Site);
    let ip = check("http://10.0.0.7/");
    assert!(ip.on && ip.site == "10.0.0.7" && ip.host.is_none());
    assert_eq!(ip.decided_by, FilterSource::Global);
    assert!(s.filter_site(String::new(), "about:blank".into()).is_none());
    assert!(check("https://notexample.co.uk/").on);
    assert!(!check("https://a.b.example.co.uk/").on);

    // A switched-off browser can still have a site switched on.
    s.set_filtering(false).unwrap();
    assert!(check(SHOP).on && !check("https://else.test/").on);
    s.set_space_filtering(String::new(), Some(true)).unwrap();
    let other = check("https://else.test/");
    assert!(other.on && other.decided_by == FilterSource::Space);
    let view = s.filter_settings(String::new()).unwrap();
    assert!(!view.enabled && view.space_enabled == Some(true));
    assert!(view.sites.iter().all(|entry| !entry.own));
}

#[test]
fn an_override_belongs_to_one_ordinary_space() {
    let (_dir, s) = local();
    let work = s.create_space("Work".into()).unwrap();
    s.set_space_filtering(work.clone(), Some(false)).unwrap();
    assert!(!s.filter_overlay(&work).unwrap().enabled);
    assert!(s.filter_overlay("").unwrap().enabled);
    site(&s, SHOP, false, Some(false)).unwrap();
    save(&s, "||ads.test^").unwrap();
    let there = s.filter_overlay(&work).unwrap();
    assert_eq!(there.sites.len(), 1);
    assert_eq!(there.rules, "||ads.test^");
    let unknown = mellow_model::Id::new_v4().to_string();
    for bad in [unknown.as_str(), "work"] {
        assert!(matches!(s.filter_overlay(bad), Err(LabError::Space)));
    }
}

#[test]
fn good_lines_survive_bad_ones_and_keep_their_numbers() {
    let (_dir, s) = local();
    let long = "x".repeat(4097);
    let text = format!("! Mine\r\n||a.test^\nbad one\n\n{long}\n||b.test^\nbad two\n\n");
    let errors = save(&s, &text).unwrap();
    let lines: Vec<_> = errors.iter().map(|e| e.line).collect();
    assert_eq!(lines, [3, 5, 7]);
    assert!(errors.iter().all(|e| !e.reason.is_empty()));
    assert_eq!(rules(&s), "! Mine\n||a.test^\n\n||b.test^");
    assert_eq!(s.filter_overlay("").unwrap().rules, rules(&s));

    // The core reports at most 200 errors for one text.
    let many = "bad\n||ok.test^\n".repeat(450);
    let errors = save(&s, &many).unwrap();
    assert_eq!(errors.len(), 450);
    assert_eq!(errors[449].line, 899);
    assert_eq!(rules(&s).lines().count(), 450);
}

#[test]
fn the_validator_of_the_core_decides_which_lines_are_saved() {
    let (_dir, s) = local();
    let text = "||one.test^\n||two.test^";
    let expected = mellow_blocking::inspect(text, Trust::Standard);
    let errors = s.save_rules(String::new(), text.into()).unwrap();
    assert_eq!(
        errors.iter().map(|e| e.line).collect::<Vec<_>>(),
        expected.errors.iter().map(|e| e.line).collect::<Vec<_>>()
    );
    for error in &expected.errors {
        let line = text.lines().nth(error.line as usize - 1).unwrap();
        assert!(!rules(&s).contains(line));
    }
}

#[test]
fn an_edit_touches_only_the_lines_that_changed() {
    let (_dir, s) = local();
    let mut lines: Vec<_> = (0..300).map(|n| format!("||n{n}.test^")).collect();
    save(&s, &lines.join("\n")).unwrap();
    let before = model(&s).filters.rules.clone();
    let sent = pending(&s);
    assert_eq!(sent, 1);
    lines[150] = "||changed.test^".into();
    lines.remove(20);
    lines.push("||last.test^".into());
    save(&s, &lines.join("\n")).unwrap();
    assert_eq!(pending(&s), sent + 3);
    assert_eq!(rules(&s), lines.join("\n"));
    let after = &model(&s).filters.rules;
    let kept = after.iter().filter(|line| before.contains(line)).count();
    assert_eq!(kept, 298);
    save(&s, &lines.join("\n")).unwrap();
    assert_eq!(pending(&s), sent + 3);
    save(&s, "").unwrap();
    assert!(model(&s).filters.rules.is_empty());
    // Repeated lines and a complete reversal still give the exact text.
    for text in [
        "a\nb\na\nb\na",
        "b\na\n\n\nb",
        "a\na\nb\nc\nb\na",
        "c\nb\na",
        "a\nb\nc",
    ] {
        save(&s, text).unwrap();
        assert_eq!(rules(&s), text);
    }
}

#[test]
fn limits_stop_an_edit_on_this_device_with_a_clear_error() {
    let (_dir, s) = local();
    // The largest text needs several commands. Quotes double in JSON.
    let line = "\"".repeat(1023);
    let full = vec![line.as_str(); RULES_LIMIT / 1024].join("\n");
    assert_eq!(full.len(), RULES_LIMIT - 1);
    save(&s, &full).unwrap();
    assert_eq!(rules(&s), full);
    let commands = pending(&s);
    assert_eq!(commands, 4);
    let over = format!("{full}\nbb");
    assert!(matches!(save(&s, &over), Err(LabError::RulesTooLong)));
    assert_eq!((pending(&s), rules(&s)), (commands, full.clone()));
    // Growing early and shrinking late never passes through a larger total.
    let mut lines: Vec<String> = full.lines().map(str::to_owned).collect();
    lines[0] = "b".repeat(3000);
    lines.truncate(45);
    save(&s, &lines.join("\n")).unwrap();
    assert_eq!(rules(&s), lines.join("\n"));
    save(&s, "").unwrap();
    // A full text of very short lines is mostly identifiers.
    let short = vec!["a"; 3000].join("\n");
    save(&s, &short).unwrap();
    assert_eq!(rules(&s), short);
    save(&s, "").unwrap();

    for n in 0..64 {
        s.add_filter_list(format!("https://lists.test/{n}.txt"), String::new(), false)
            .unwrap();
    }
    let more = || s.add_filter_list("https://lists.test/more".into(), "More".into(), false);
    assert!(matches!(more(), Err(LabError::TooManyLists)));
    let first = s.filter_selection().unwrap().sources[0].0.to_string();
    s.remove_filter_list(first).unwrap();
    more().unwrap();
}

#[test]
fn every_site_and_rule_within_the_limits_fits_one_update() {
    let (_dir, s) = local();
    let add = |range: std::ops::Range<usize>, name: &str| {
        s.client
            .edit_batch(|_, push| {
                for n in range {
                    push(Command::Filter(FilterEdit::Site {
                        site: format!("{name}-{n}.nl"),
                        prior: None,
                        on: Some(false),
                    }));
                }
                Ok(())
            })
            .unwrap();
    };
    add(0..2000, "a-realistic-name");
    save(&s, &vec!["a\"".repeat(511); 48].join("\n")).unwrap();
    let overlay = s.filter_overlay("").unwrap();
    assert_eq!(overlay.sites.len(), 2000);
    let update = mellow_surface::RulesUpdate {
        generation: u64::MAX,
        base: "0".repeat(64),
        lists: (0..32).map(|n| format!("{n:064x}")).collect(),
        overlay,
    };
    assert!(update.valid());
    let room = mellow_surface::MAX_RULES_UPDATE - super::OVERLAY_LIMIT;
    assert!((2048..4096).contains(&room));
    let new = || site(&s, "https://new.test/", false, Some(false));
    assert!(matches!(new(), Err(LabError::TooManySites)));
    // An existing entry can still change, and its place can be reused.
    site(&s, "https://a-realistic-name-1.nl/", false, Some(true)).unwrap();
    site(&s, "https://a-realistic-name-2.nl/", false, None).unwrap();
    new().unwrap();
    assert!(matches!(new(), Ok(())));
}

#[test]
fn names_too_long_for_one_update_are_refused_but_can_be_removed() {
    let (_dir, s) = local();
    let name = ["x".repeat(60), "y".repeat(60), "z".repeat(60)].join(".");
    s.client
        .edit_batch(|_, push| {
            for n in 0..1150 {
                push(Command::Filter(FilterEdit::Site {
                    site: format!("{name}.n{n}.nl"),
                    prior: None,
                    on: Some(false),
                }));
            }
            Ok(())
        })
        .unwrap();
    // Only a merge can get here. Pages need a complete set or none.
    assert!(matches!(
        s.filter_overlay(""),
        Err(LabError::FiltersTooLarge)
    ));
    let add = || site(&s, "https://new.test/", false, Some(false));
    assert!(matches!(add(), Err(LabError::FiltersTooLarge)));
    assert!(matches!(
        save(&s, "||a.test^"),
        Err(LabError::FiltersTooLarge)
    ));
    for n in 0..60 {
        s.client
            .edit_batch(|model, push| {
                let site = format!("{name}.n{n}.nl");
                push(Command::Filter(FilterEdit::Site {
                    prior: Some(model.filters.sites[&site].revision),
                    site,
                    on: None,
                }));
                Ok(())
            })
            .unwrap();
    }
    add().unwrap();
    assert!(s.filter_overlay("").is_ok());
}

#[test]
fn a_custom_list_has_one_identity_on_every_device() {
    let (_dir, s) = local();
    let add = |url: &str, title: &str| s.add_filter_list(url.into(), title.into(), false);
    add(" https://Lists.test/ads.txt ", "  Ads ").unwrap();
    let (id, source) = s.filter_selection().unwrap().sources.remove(0);
    assert_eq!(source.title, "Ads");
    assert_eq!(source.url, "https://lists.test/ads.txt");
    assert!(matches!(
        add("https://lists.test/ads.txt", "Again"),
        Err(LabError::ListExists)
    ));
    for bad in ["http://lists.test/a", "ftp://a.test/", "https://", "ads"] {
        assert!(matches!(add(bad, "Ads"), Err(LabError::ListAddress)));
    }
    let row = s
        .filter_settings(String::new())
        .unwrap()
        .lists
        .pop()
        .unwrap();
    assert_eq!(
        (row.id.clone(), row.group.as_str()),
        (id.to_string(), "Custom")
    );
    assert!(row.on && !row.trusted);
    s.set_filter_list(row.id.clone(), false).unwrap();
    assert!(s.filter_selection().unwrap().sources.is_empty());
    assert!(
        !s.filter_settings(String::new())
            .unwrap()
            .lists
            .pop()
            .unwrap()
            .on
    );
    s.remove_filter_list(row.id.clone()).unwrap();
    assert!(
        !s.filter_settings(String::new())
            .unwrap()
            .lists
            .iter()
            .any(|l| l.group == "Custom")
    );
    assert!(matches!(
        s.set_filter_list(row.id.clone(), true),
        Err(LabError::FilterList)
    ));
    assert!(matches!(
        s.remove_filter_list(row.id),
        Err(LabError::FilterList)
    ));
    assert!(matches!(
        s.set_filter_list("no-such-list".into(), true),
        Err(LabError::FilterList)
    ));
    add("https://lists.test/ads.txt", "").unwrap();
    let (again, source) = s.filter_selection().unwrap().sources.remove(0);
    assert_eq!((again, source.title.as_str()), (id, "lists.test"));
}

#[test]
fn saving_from_an_older_text_keeps_what_another_device_changed_meanwhile() {
    let (_dir, s) = local();
    let opened = "! top\n||a.test^\n||b.test^\n||c.test^";
    save(&s, opened).unwrap();
    // Another device appends, changes b and removes c.
    save(&s, "! top\n||a.test^\n||b.test^$image\n||peer.test^").unwrap();
    let merge = |text: &str| {
        s.save_rules_using(String::new(), Some(opened), text, checker)
            .unwrap();
        rules(&s)
    };
    let current = rules(&s);
    assert_eq!(merge(opened), current);
    let merged = merge("! top\n||a.test^$script\n||b.test^\n||c.test^\n||mine.test^");
    let mut lines: Vec<_> = merged.lines().collect();
    assert_eq!(lines.remove(0), "! top");
    lines.sort();
    assert_eq!(
        lines,
        [
            "||a.test^$script",
            "||b.test^$image",
            "||mine.test^",
            "||peer.test^"
        ]
    );
    // Changing the same line keeps both versions.
    let merged = merge("! top\n||a.test^\n||b.test^$font\n||c.test^");
    assert!(merged.contains("||b.test^$image") && merged.contains("||b.test^$font"));
    // Typing what the other device already added does not repeat it.
    let merged = merge(&format!("{opened}\n||peer.test^"));
    assert_eq!(merged.matches("||peer.test^").count(), 1);
}

#[test]
fn a_screen_that_did_not_refresh_cannot_remove_a_rule_it_never_showed() {
    let dir = tempfile::tempdir().unwrap();
    let (_service, task, a, b) = paired(dir.path());
    save(&a, "||a.test^").unwrap();
    wait_for("the first rule", || rules(&b) == "||a.test^");
    save(&a, "||a.test^\n||peer.test^").unwrap();
    wait_for("the second rule", || model(&b).filters.rules.len() == 2);
    save(&b, "||a.test^\n||mine.test^").unwrap();
    let text = rules(&b);
    assert!(text.contains("||peer.test^") && text.contains("||mine.test^"));
    // Now it has been shown, so the same text removes it.
    save(&b, "||a.test^").unwrap();
    assert_eq!(rules(&b), "||a.test^");
    task.abort();
}

const PRIVATE_RULE: &str = "||marker-orchard.test^$script";
const PRIVATE_SITE: &str = "marker-window.nl";

fn assert_clean(model: &Model) {
    let text = serde_json::to_string(model).unwrap();
    assert!(!text.contains("marker-"), "{text}");
}

fn scan(dir: &Path) {
    crate::protected::tests::scan_for(dir, &["marker-orchard", "marker-window"]);
}

#[test]
fn a_protected_space_inherits_settings_and_never_gives_its_own_back() {
    let dir = tempfile::tempdir().unwrap();
    let (_service, task, root, peer) = paired(dir.path());
    site(&root, "https://news.nl/", false, Some(false)).unwrap();
    save(&root, "||shared.test^").unwrap();
    let child = new_space(&root);
    let id = child.partition_id().unwrap();
    let before = model(&root).filters.clone();
    let page = format!("https://www.{PRIVATE_SITE}/diary");
    site(&child, &page, false, Some(false)).unwrap();
    site(&child, &page, true, Some(true)).unwrap();
    site(&child, "https://news.nl/", false, Some(true)).unwrap();
    save(&child, PRIVATE_RULE).unwrap();
    child.set_space_filtering(id.clone(), Some(false)).unwrap();
    child.set_rules_trusted(String::new(), true).unwrap();

    let own = child.filter_overlay(&id).unwrap();
    assert!(!own.enabled);
    assert_eq!(own.rules, format!("||shared.test^\n{PRIVATE_RULE}"));
    assert_eq!(
        own.sites
            .iter()
            .map(|r| (r.host.as_str(), r.on))
            .collect::<Vec<_>>(),
        [
            (PRIVATE_SITE, false),
            ("news.nl", true),
            ("www.marker-window.nl", true)
        ]
    );
    // One untrusted part keeps the privileged resources out of both.
    assert!(!own.trusted);
    let view = child.filter_settings(String::new()).unwrap();
    assert!(view.enabled && view.space_enabled == Some(false) && view.rules_trusted);
    assert_eq!(view.rules, PRIVATE_RULE);
    assert!(view.lists.is_empty() && !view.offer_cookie_lists);
    assert!(view.sites.iter().all(|entry| entry.own));
    // Later changes outside are inherited, unless this Space has its own.
    site(&root, "https://late.nl/", false, Some(false)).unwrap();
    let view = child.filter_settings(String::new()).unwrap();
    assert!(
        view.sites
            .iter()
            .any(|e| e.host == "late.nl" && !e.own && !e.on)
    );

    // Everything shared is refused here. The lists come from outside.
    assert!(matches!(
        child.set_filtering(false),
        Err(LabError::FilterScope)
    ));
    assert!(matches!(
        child.answer_cookie_lists(true),
        Err(LabError::FilterScope)
    ));
    assert!(matches!(
        child.add_filter_list("https://marker-list.test/".into(), "x".into(), false),
        Err(LabError::FilterScope)
    ));
    assert!(matches!(
        child.set_filter_list("easylist".into(), false),
        Err(LabError::FilterScope)
    ));
    assert!(matches!(
        child.remove_filter_list(id.clone()),
        Err(LabError::FilterScope)
    ));
    assert_eq!(
        child.filter_selection().unwrap(),
        root.filter_selection().unwrap()
    );

    site(&root, "https://late.nl/", false, None).unwrap();
    assert_eq!(model(&root).filters.rules, before.rules);
    assert_eq!(model(&root).spaces, peer_spaces(&root, &peer));
    wait_for("the shared settings", || {
        pending(&root) == 0 && pending(&child) == 0 && model(&peer).filters == model(&root).filters
    });
    // The search below does find the markers where they belong.
    let own = serde_json::to_string(&*model(&child)).unwrap();
    assert!(own.contains("marker-orchard") && own.contains("marker-window"));
    // WebKit's form of the private rules exists in memory only.
    for list in child.private_webkit_rules("").into_iter().flatten() {
        assert!(!list.json.is_empty());
    }
    assert!(root.private_webkit_rules("").unwrap().is_empty());
    for s in [&root, &peer] {
        assert_clean(&model(s));
        for space in ["", &id] {
            if let Ok(overlay) = s.filter_overlay(space) {
                assert!(!format!("{overlay:?}").contains("marker-"));
            }
        }
        assert!(matches!(s.filter_overlay(&id), Err(LabError::Space)));
        assert!(!format!("{:?}", s.edit_reviews(String::new())).contains("marker-"));
    }
    // Live databases, write-ahead logs and the relay included.
    scan(dir.path());

    root.lock_protected_spaces().unwrap();
    assert!(matches!(child.filter_overlay(""), Err(LabError::Locked)));
    assert!(matches!(
        child.filter_settings(String::new()),
        Err(LabError::Locked)
    ));
    assert!(matches!(save(&child, ""), Err(LabError::Locked)));
    assert!(matches!(
        site(&child, &page, false, None),
        Err(LabError::Locked)
    ));
    assert!(matches!(
        child.private_webkit_rules(""),
        Err(LabError::Locked)
    ));
    assert!(child.rules_shown.lock().unwrap().is_none());
    assert_clean(&model(&root));
    root.checkpoint().unwrap();
    scan(dir.path());
    drop(child);

    // The other device gets them only by opening the Space.
    let there = unlock(&peer, &id).unwrap();
    wait_for("the private settings", || {
        there
            .filter_settings(String::new())
            .is_ok_and(|v| v.rules == PRIVATE_RULE && v.sites.len() == 3)
    });
    assert!(!there.filter_overlay("").unwrap().enabled);
    task.abort();
}

fn peer_spaces(
    root: &Session,
    peer: &Session,
) -> std::collections::BTreeMap<mellow_model::Id, mellow_model::Space> {
    wait_for("the Space list", || {
        model(peer).spaces == model(root).spaces
    });
    model(peer).spaces.clone()
}

#[test]
fn an_isolated_space_keeps_its_settings_in_its_own_stream() {
    let (dir, s) = local();
    let child = s.create_isolated("Shopping".into()).unwrap();
    save(&child, PRIVATE_RULE).unwrap();
    site(
        &child,
        &format!("https://{PRIVATE_SITE}/"),
        false,
        Some(false),
    )
    .unwrap();
    assert_clean(&model(&s));
    assert!(s.filter_overlay("").unwrap().sites.is_empty());
    let other = s.create_isolated("Other".into()).unwrap();
    assert!(other.filter_overlay("").unwrap().rules.is_empty());
    scan(dir.path());
    // Losing the vault leaves nothing to inherit from, so nothing may load.
    drop(s);
    assert!(matches!(child.filter_overlay(""), Err(LabError::Locked)));
}

#[test]
fn a_child_notices_when_an_inherited_setting_changes() {
    let (_dir, s) = local();
    let child = new_space(&s);
    let before = child.revision();
    assert_eq!(child.revision(), before);
    let changed = child.filters_changed();
    s.open_url(String::new(), "https://tab.test/".into())
        .unwrap();
    assert_eq!(child.revision(), before);
    site(&s, "https://news.nl/", false, Some(false)).unwrap();
    assert_ne!(child.revision(), before);
    s._runtime.block_on(async {
        tokio::time::timeout(std::time::Duration::from_secs(1), changed)
            .await
            .unwrap();
    });
}

fn offline(peers: &[&Session], on: bool) {
    for peer in peers {
        peer.set_online(!on);
    }
    wait_for("the connections", || {
        peers.iter().all(|p| p.sidebar().connected != on)
    });
}

fn settled(peers: &[&Session]) {
    wait_for("every device to agree", || {
        peers.iter().all(|p| {
            let side = p.sidebar();
            side.connected && side.pending == 0
        }) && peers
            .windows(2)
            .all(|two| two[0].sidebar().sequence == two[1].sidebar().sequence)
    });
    let first = model(peers[0]);
    for peer in peers {
        assert_eq!(model(peer).filters, first.filters);
        assert_eq!(model(peer).spaces, first.spaces);
    }
}

/// One row of a review as its screen shows it.
fn reviews(s: &Session) -> Vec<(String, String, String)> {
    s.edit_reviews(String::new())
        .into_iter()
        .map(|r| (r.kind, r.current, r.mine))
        .collect()
}

#[test]
fn a_losing_switch_is_reviewed_unless_both_devices_chose_the_same() {
    let dir = tempfile::tempdir().unwrap();
    let (_service, task, a, b) = paired(dir.path());
    let list = "https://lists.test/ads";
    offline(&[&b], true);
    // The same choice on both devices is no conflict, whatever its order.
    for s in [&a, &b] {
        s.set_filtering(false).unwrap();
        site(s, "https://same.nl/", false, Some(false)).unwrap();
        s.add_filter_list("https://lists.test/same".into(), "Same".into(), false)
            .unwrap();
    }
    // Different choices. The other device's edit reaches the relay first.
    a.set_space_filtering(String::new(), Some(true)).unwrap();
    b.set_space_filtering(String::new(), Some(false)).unwrap();
    site(&a, SHOP, false, Some(false)).unwrap();
    site(&b, SHOP, false, Some(true)).unwrap();
    a.add_filter_list(list.into(), "Ads".into(), false).unwrap();
    b.add_filter_list(list.into(), "Ads".into(), true).unwrap();
    // This device changed its mind and ends where the other one did.
    site(&a, "https://mind.nl/", false, Some(false)).unwrap();
    site(&b, "https://mind.nl/", false, Some(true)).unwrap();
    site(&b, "https://mind.nl/", false, Some(false)).unwrap();
    wait_for("the first device", || a.sidebar().pending == 0);
    offline(&[&b], false);
    settled(&[&a, &b]);
    assert!(a.edit_reviews(String::new()).is_empty());
    let all = reviews(&b);
    assert_eq!(all.len(), 3, "{all:?}");
    let overlay = b.filter_overlay("").unwrap();
    assert!(overlay.enabled);
    assert!(overlay.sites.iter().all(|entry| !entry.on));
    assert!(!model(&b).filters.enabled.value);

    // Keep one. Apply the other two against the version just reviewed.
    for review in b.edit_reviews(String::new()) {
        assert_eq!(review.blocked, None);
        let mut altered = review.clone();
        altered.mine.push('!');
        assert!(matches!(
            b.resolve_edit(altered, true),
            Err(LabError::Changed)
        ));
        let mine = !review.current.contains("example.co.uk");
        b.resolve_edit(review.clone(), mine).unwrap();
        assert!(matches!(
            b.resolve_edit(review, true),
            Err(LabError::Changed)
        ));
    }
    assert!(b.edit_reviews(String::new()).is_empty());
    settled(&[&a, &b]);
    let overlay = a.filter_overlay("").unwrap();
    assert!(!overlay.enabled);
    assert!(
        overlay
            .sites
            .iter()
            .any(|e| e.host == "example.co.uk" && !e.on)
    );
    assert!(
        a.filter_selection()
            .unwrap()
            .sources
            .iter()
            .any(|(_, s)| s.url == list && s.trusted)
    );
    task.abort();
}

#[test]
fn rules_that_no_longer_fit_after_a_merge_wait_for_a_review() {
    let dir = tempfile::tempdir().unwrap();
    let (_service, task, a, b) = paired(dir.path());
    offline(&[&b], true);
    let text = |c: &str| vec![c.repeat(1000); 20].join("\n");
    save(&a, &format!("{}\n{}", text("a"), text("b"))).unwrap();
    save(&b, &text("c")).unwrap();
    wait_for("the first device", || a.sidebar().pending == 0);
    offline(&[&b], false);
    settled(&[&a, &b]);
    assert!(!rules(&b).contains('c'));
    let review = b.edit_reviews(String::new()).remove(0);
    assert!(review.mine.contains("20"), "{review:?}");
    assert!(review.blocked.is_some());
    assert!(matches!(
        b.resolve_edit(review, true),
        Err(LabError::Changed)
    ));
    save(&a, &text("a")).unwrap();
    settled(&[&a, &b]);
    let review = b.edit_reviews(String::new()).remove(0);
    assert_eq!(review.blocked, None);
    b.resolve_edit(review, true).unwrap();
    settled(&[&a, &b]);
    assert_eq!(rules(&a).lines().count(), 40);
    assert!(b.edit_reviews(String::new()).is_empty());
    task.abort();
}

#[test]
fn five_devices_merge_concurrent_switches_sites_and_the_same_rule() {
    let dir = tempfile::tempdir().unwrap();
    let (_service, task, peers) = five(dir.path());
    let all: Vec<&Session> = peers.iter().map(|p| &**p).collect();
    save(all[0], "! shared\n||old.test^\n||keep.test^").unwrap();
    settled(&all);
    for peer in &all {
        assert_eq!(rules(peer), "! shared\n||old.test^\n||keep.test^");
    }
    offline(&all, true);
    for (n, peer) in all.iter().enumerate() {
        // Two devices leave the switch on, three turn it off.
        peer.set_filtering(n < 2).unwrap();
        site(peer, &format!("https://only{n}.nl/"), false, Some(false)).unwrap();
        site(peer, "https://contested.nl/", false, Some(n % 2 == 0)).unwrap();
        save(peer, &format!("! shared\n||new{n}.test^\n||keep.test^")).unwrap();
    }
    offline(&all, false);
    settled(&all);
    let view = all[0].filter_settings(String::new()).unwrap();
    assert!(!view.enabled);
    for n in 0..5 {
        assert!(
            view.sites
                .iter()
                .any(|e| e.host == format!("only{n}.nl") && !e.on)
        );
        assert_eq!(view.rules.matches(&format!("||new{n}.test^")).count(), 1);
    }
    assert!(!view.rules.contains("||old.test^"));
    assert!(view.rules.starts_with("! shared\n") && view.rules.ends_with("\n||keep.test^"));
    assert_eq!(view.rules.lines().count(), 7);
    // Only a device whose own choice differs from the result is asked.
    let winner = view
        .sites
        .iter()
        .find(|e| e.host == "contested.nl")
        .unwrap()
        .on;
    for (n, peer) in all.iter().enumerate() {
        let expected = usize::from((n % 2 == 0) != winner);
        assert_eq!(reviews(peer).len(), expected, "{n}: {:?}", reviews(peer));
    }
    task.abort();
}
