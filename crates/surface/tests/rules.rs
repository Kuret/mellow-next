use mellow_surface::*;

fn update() -> RulesUpdate {
    RulesUpdate {
        lists: Vec::new(),
        generation: u64::MAX,
        base: "ab".repeat(32),
        overlay: Overlay {
            sites: vec![SiteRule {
                host: "shop.example.test".into(),
                exact: true,
                on: false,
            }],
            ..Default::default()
        },
    }
}

#[test]
fn rules_use_the_same_validation_on_both_routes() {
    assert_eq!(WEB_PROTOCOL, "MellowNext-Web-v33");
    let mut rules = update();
    let mut bytes = vec![];
    let message = ProfileCommand::Rules(rules.clone());
    message.write(&mut bytes).unwrap();
    assert_eq!(
        ProfileCommand::read(&mut bytes.as_slice()).unwrap(),
        message
    );
    let command = Control::Rules(rules.clone());
    assert_eq!(Control::read(&mut bytes.as_slice()).unwrap(), command);
    for bad in [
        "../rules",
        &"ab".repeat(31),
        &"AB".repeat(32),
        &"z".repeat(64),
    ] {
        rules.base = bad.into();
        let mut bytes = serde_json::to_vec(&Control::Rules(rules.clone())).unwrap();
        bytes.push(b'\n');
        assert!(Control::read(&mut bytes.as_slice()).is_err());
        assert!(ProfileCommand::read(&mut bytes.as_slice()).is_err());
    }
    let mut rules = update();
    for host in [
        "",
        "a..b",
        "bad host",
        "user@host",
        "a/b",
        "foo:80",
        ".test",
        "foo?x",
        "*",
    ] {
        rules.overlay.sites[0].host = host.into();
        assert!(!rules.valid(), "{host}");
    }
    let mut rules = update();
    rules.overlay.rules = "a".repeat(4097);
    assert!(!rules.valid());
    rules.overlay.rules = ("\u{1}".repeat(4000) + "\n").repeat(12);
    assert!(rules.overlay.rules.len() < 48 * 1024);
    assert!(!rules.valid());
}

#[test]
fn a_stopped_address_is_still_an_ordinary_web_address() {
    for url in [
        "file:///etc/hosts",
        "javascript:void(0)",
        "https://u@bad.test",
    ] {
        assert!(!WebAction::OpenStopped(url.into()).valid());
        assert!(!WebEvent::Stopped { url: url.into() }.valid());
    }
    let url = "https://bad.test/";
    assert!(WebAction::OpenStopped(url.into()).valid());
    assert!(WebEvent::Stopped { url: url.into() }.valid());
}

#[test]
fn reports_carry_only_bounded_host_counts() {
    let report = |host: &str, n| WebEvent::Filtering {
        enabled: true,
        blocked: 42,
        recent: vec![
            Hit {
                host: host.into(),
                kind: Kind::Image,
                count: 1
            };
            n
        ],
    };
    assert!(report("ad.test", 20).valid());
    assert!(!report("ad.test", 21).valid());
    assert!(!report("ad.test/private", 1).valid());
}

#[test]
fn legacy_opens_and_space_overrides_stay_distinct() {
    for filtering in [None, Some(false), Some(true)] {
        let message = ProfileCommand::Open {
            id: ViewId::MIN,
            space: None,
            size: Size::new(720, 460),
            url: "https://shop.example.test/".into(),
            shield: true,
            filtering,
            linked: false,
        };
        let mut bytes = vec![];
        message.write(&mut bytes).unwrap();
        let json: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(json["Open"]["shield"], true);
        assert!(json["Open"].get("space").is_none());
        assert_eq!(
            json["Open"].get("filtering").map(|v| v.as_bool().unwrap()),
            filtering
        );
        assert_eq!(
            ProfileCommand::read(&mut bytes.as_slice()).unwrap(),
            message
        );
    }
}

#[test]
fn bad_rule_updates_do_not_reach_standalone_helpers() {
    let mut bad = update();
    bad.base = "../rules".into();
    let mut out = vec![];
    assert!(Control::Rules(bad).write(&mut out).is_err());
    assert!(out.is_empty());
}

#[test]
fn webkit_lists_are_ordered_bounded_unique_digests() {
    let mut rules = update();
    let json = serde_json::to_value(&rules).unwrap();
    assert!(json.get("lists").is_none());
    assert_eq!(serde_json::from_value::<RulesUpdate>(json).unwrap(), rules);
    rules.lists = (0..32).rev().map(|n| format!("{n:064x}")).collect();
    rules.overlay.rules = ("a".repeat(4095) + "\n").repeat(12);
    assert!(rules.valid());
    let mut bytes = Vec::new();
    ProfileCommand::Rules(rules.clone())
        .write(&mut bytes)
        .unwrap();
    assert!(bytes.len() <= MAX_RULES_UPDATE);
    assert_eq!(
        ProfileCommand::read(&mut bytes.as_slice()).unwrap(),
        ProfileCommand::Rules(rules.clone())
    );
    rules.lists.push("ab".repeat(32));
    assert!(!rules.valid());
    rules.lists.pop();
    for invalid in [rules.lists[1].clone(), "../file".into(), "AB".repeat(32)] {
        rules.lists[0] = invalid;
        assert!(!rules.valid());
    }
}

#[test]
fn full_overlay_fits_both_command_routes() {
    let mut rules = update();
    rules.lists = (0..32).map(|n| format!("{n:064x}")).collect();
    rules.overlay.sites = (0..2000)
        .map(|i| SiteRule {
            host: format!("news-{i}.regional.example.test"),
            exact: false,
            on: true,
        })
        .collect();
    rules.overlay.rules = ("a".repeat(4095) + "\n").repeat(12);
    let len = serde_json::to_vec(&rules).unwrap().len();
    assert!(len > MAX_PACKET && len <= MAX_RULES_UPDATE);
    let standalone = Control::Rules(rules.clone());
    let mut bytes = Vec::new();
    standalone.write(&mut bytes).unwrap();
    assert_eq!(Control::read(&mut bytes.as_slice()).unwrap(), standalone);
    let profile = ProfileCommand::Rules(rules.clone());
    bytes.clear();
    profile.write(&mut bytes).unwrap();
    assert_eq!(
        ProfileCommand::read(&mut bytes.as_slice()).unwrap(),
        profile
    );
    for site in &mut rules.overlay.sites {
        site.host = format!("{}.{}", "s".repeat(63), site.host);
    }
    assert!(!rules.valid());
    assert!(Control::Rules(rules).write(&mut Vec::new()).is_err());
}

#[test]
fn keyed_profile_commands_require_valid_rules_and_a_nonzero_key() {
    let space = std::num::NonZeroU32::MAX;
    for command in [
        ProfileCommand::RulesFor {
            space,
            update: update(),
        },
        ProfileCommand::Open {
            id: ViewId::MIN,
            space: Some(space),
            size: Size::new(720, 460),
            url: "https://shop.example.test/".into(),
            shield: true,
            filtering: None,
            linked: true,
        },
        ProfileCommand::DropSpace(space),
    ] {
        let mut bytes = vec![];
        command.write(&mut bytes).unwrap();
        assert_eq!(
            ProfileCommand::read(&mut bytes.as_slice()).unwrap(),
            command
        );
        let invalid = String::from_utf8(bytes)
            .unwrap()
            .replace(&space.to_string(), "0");
        assert!(ProfileCommand::read(&mut invalid.as_bytes()).is_err());
    }
    let mut invalid = update();
    invalid.base.clear();
    let command = ProfileCommand::RulesFor {
        space,
        update: invalid,
    };
    assert!(command.write(&mut vec![]).is_err());
    let mut bytes = serde_json::to_vec(&command).unwrap();
    bytes.push(b'\n');
    assert!(ProfileCommand::read(&mut bytes.as_slice()).is_err());
}
