use mellow_passwords::{
    connector::{Behavior::*, Site},
    policy::*,
};

fn site(url: &str, behavior: mellow_passwords::connector::Behavior) -> Site {
    Site {
        origin: url.into(),
        behavior,
    }
}

#[test]
fn web_origins_are_verified_before_matching() {
    for unsafe_url in [
        "http://example.org",
        "https://a@b.org",
        "https://a:b@c.org",
        "file:///test",
        "https:example.org",
        "https:///example.org",
        "https://example.org\n.evil.org",
        "https://@example.org/",
        "https://example.org\\@evil.org",
        "https://.example.org",
        "https://example..org",
    ] {
        assert!(destination(unsafe_url).is_none(), "{unsafe_url}");
    }
    let d = destination("HTTPS://ExAmple.Org:443/path?p=private#login").unwrap();
    assert_eq!(d.origin, "https://example.org");
    assert_eq!(d.domain.as_deref(), Some("example.org"));
    assert_eq!(
        destination("https://bücher.example").unwrap().origin,
        "https://xn--bcher-kva.example"
    );
}

#[test]
fn website_rules_respect_private_suffixes_and_exact_ports() {
    let a = site("https://one.github.io", Anywhere);
    assert!(matches(
        &a,
        &destination("https://www.one.github.io:444").unwrap()
    ));
    assert!(!matches(&a, &destination("https://two.github.io").unwrap()));
    for host in [
        "localhost",
        "app.localhost",
        "127.0.0.1",
        "[::1]",
        "com",
        "github.io",
        "intranet",
    ] {
        let d = destination(&format!("https://{host}")).unwrap();
        assert_eq!(d.domain, None);
        assert!(matches(&site(&d.origin, Anywhere), &d));
        assert!(!matches(
            &site(&format!("https://{host}:444"), Anywhere),
            &d
        ));
    }
    let d = destination("https://www.example.org").unwrap();
    assert!(!matches(&site("https://example.org", Exact), &d));
    assert!(!matches(&site("https://www.example.org:444", Exact), &d));
    assert!(!matches(&site("https://www.example.org", Never), &d));
}

#[test]
fn a_manual_choice_cannot_relax_an_explicit_restriction() {
    let d = destination("https://other.example").unwrap();
    let saved = "https://login.example";
    assert_eq!(
        manual_origin(&[site(saved, Anywhere)], &d).as_deref(),
        Some(saved)
    );
    assert_eq!(manual_origin(&[site(saved, Exact)], &d), None);
    assert_eq!(
        manual_origin(
            &[
                site(saved, Anywhere),
                site("https://accounts.example.org", Exact)
            ],
            &destination("https://www.example.org").unwrap()
        ),
        None
    );
    assert_eq!(
        manual_origin(&[site(saved, Anywhere), site(&d.origin, Never)], &d),
        None
    );
    assert_eq!(manual_origin(&[site(&d.origin, Anywhere)], &d), None);
    assert_eq!(manual_origin(&[], &d), None);
    assert_eq!(
        manual_origin(&[site("http://login.example", Anywhere)], &d),
        None
    );
}

#[test]
fn generated_login_respects_safe_lengths_and_character_groups() {
    assert_eq!(generate(None, None).unwrap().expose().len(), 20);
    assert!(generate(Some(24), Some(18)).is_none());
    assert!(generate(None, Some(12)).is_none());
    assert!(generate(Some(u32::MAX), None).is_none());
    for (min, max, size) in [(16, 16, 16), (18, 100, 20), (25, 32, 25)] {
        let s = generate(Some(min), Some(max)).unwrap();
        assert_eq!(s.expose().len(), size);
        assert!(s.expose().iter().any(u8::is_ascii_uppercase));
        assert!(s.expose().iter().any(u8::is_ascii_lowercase));
        assert!(s.expose().iter().any(u8::is_ascii_digit));
        assert!(s.expose().iter().any(u8::is_ascii_punctuation));
        assert!(!format!("{s:?}").contains(std::str::from_utf8(s.expose()).unwrap()));
    }
}
