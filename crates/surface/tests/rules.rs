use mellow_surface::*;

fn update() -> RulesUpdate {
    RulesUpdate {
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
    assert_eq!(WEB_PROTOCOL, "MellowNext-Web-v32");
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
    rules.overlay.rules = ("\"".repeat(4000) + "\n").repeat(12);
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
