use super::*;
use std::io::Cursor;

fn frame(kind: u8, data: &[u8]) -> Vec<u8> {
    let mut b = ((data.len() + 1) as u32).to_le_bytes().to_vec();
    b.push(kind);
    b.extend_from_slice(data);
    b
}
fn reply(json: &str) -> Vec<u8> {
    frame(0, json.as_bytes())
}
const READY: &str = r#"{"id":1,"op":"ready","data":{"protocol":"MellowNext-Passwords-v1","helper":"1","sdk":"v0.5.0"}}"#;
fn client(input: Vec<u8>) -> Client {
    Client::new(Cursor::new(input), std::io::sink())
}

#[test]
fn rejects_bad_handshake_and_discards_pipes() {
    for (index, input) in [
        reply(&READY.replace("v1", "v2")),
        reply(&READY.replace("v0.5.0", "v0.4.0")),
        reply(&READY.replace("ready", "unknown")),
        reply(&READY.replace("1,", "2,")),
        reply(&READY.replace("1,", r#"1,"id":1,"#)),
        reply(&READY.replace("1,", r#"1,"op":"ready","#)),
        reply(&READY.replace("1,", r#"1,"extra":false,"#)),
        reply(&READY.replace(r#""helper":"1""#, r#""helper":"1","helper":"1""#)),
        reply(&READY.replace(r#""helper":"1""#, r#""helper":"1","extra":false"#)),
        frame(1, b"private"),
        frame(0, &[255]),
        vec![255; 5],
        vec![0; 5],
        vec![2, 0, 0, 0, 0],
    ]
    .into_iter()
    .enumerate()
    {
        let mut c = client([input, reply(READY)].concat());
        assert!(c.hello("sample", "1").is_err(), "case {index}");
        assert!(c.hello("sample", "1").is_err(), "case {index}");
        assert!(c.connect().is_err());
    }
}

#[test]
fn sensitive_records_are_redacted() {
    assert!(Secret::new(vec![b'x'; 4097]).is_err());
    assert!(Secret::new(vec![255]).is_err());
    assert!(Secret::new(vec![]).is_err());
    let secret = Secret::new(b"private".to_vec()).unwrap();
    let vault = Vault {
        id: "private".into(),
        label: "private".into(),
    };
    assert!(!format!("{secret:?}{vault:?}").contains("private"));
}

fn session(rest: Vec<u8>) -> Client {
    let mut c=client([reply(READY),reply(r#"{"id":2,"op":"ok","data":{}}"#),
    reply(r#"{"id":3,"op":"vault","data":{"vault":{"id":"a","label":"A"},"snapshot":4,"sites":[],"more":false}}"#),
    reply(r#"{"id":3,"op":"complete","data":{"partial":false}}"#),rest].concat());
    c.hello("sample", "1").unwrap();
    c.connect().unwrap();
    assert_eq!(c.load(|_, _| {}).unwrap().vaults.len(), 1);
    c
}

fn dest() -> Destination {
    Destination {
        origin: "https://login.example.test".into(),
        domain: Some("example.test".into()),
    }
}
fn item() -> ItemRef {
    ItemRef {
        vault: "a".into(),
        item: "b".into(),
        snapshot: 4,
    }
}

#[test]
fn values_are_all_or_nothing() {
    let header = r#"{"id":4,"op":"value","data":{"role":"password","length":7}}"#;
    let ok = reply(r#"{"id":4,"op":"ok","data":{}}"#);
    for frames in [
        vec![reply(header), frame(1, b"private")],
        vec![reply(header), frame(1, b"short"), ok.clone()],
        vec![
            reply(&header.replace("password", "otp")),
            frame(1, b"private"),
            ok.clone(),
        ],
        vec![
            reply(header),
            frame(1, b"private"),
            frame(1, b"private"),
            ok.clone(),
        ],
        vec![
            reply(header),
            frame(1, b"private"),
            reply(r#"{"id":5,"op":"ok","data":{}}"#),
        ],
    ] {
        let mut c = session(frames.concat());
        assert!(c.get(&item(), &dest(), &[Role::Password], None).is_err());
        assert!(c.matches(&dest(), 0).is_err());
    }
    let mut c = session([reply(header), frame(1, b"private"), ok].concat());
    let values = c.get(&item(), &dest(), &[Role::Password], None).unwrap();
    assert!(values[0].1.expose() == b"private");
}

#[test]
fn unknown_write_outcome_is_never_retried() {
    for frames in [
        vec![],
        reply(r#"{"id":3,"op":"saved","data":{"vault":"a","item":"b","snapshot":5}}"#),
    ] {
        let mut c = session(frames);
        let secret = Secret::new(b"private".to_vec()).unwrap();
        assert_eq!(
            c.save("a", &dest().origin, "Title", "", &secret),
            Err(Error::UnknownOutcome)
        );
        assert_eq!(
            c.save("a", &dest().origin, "Title", "", &secret),
            Err(Error::Stale)
        );
    }
}

#[test]
fn go_transcript() {
    use std::{
        io::Write,
        sync::{Arc, Mutex},
    };
    #[derive(Clone, Default)]
    struct Capture(Arc<Mutex<Vec<u8>>>);
    impl Write for Capture {
        fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(data);
            Ok(data.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    let lines = include_str!("../../../../helpers/passwords/testdata/contracts.jsonl");
    let mut replies = Vec::new();
    let mut requests = Vec::new();
    let mut id = 0;
    let mut sending = false;
    for line in lines.lines() {
        let json: serde_json::Value = serde_json::from_str(line).unwrap();
        let data = if let Some(value) = json.as_str() {
            frame(1, value.as_bytes())
        } else {
            let next = json["id"].as_u64().unwrap();
            sending = next != id;
            id = next;
            frame(0, line.as_bytes())
        };
        if sending {
            requests.push(json)
        } else {
            replies.extend(data)
        }
    }

    let sent = Capture::default();
    let mut c = Client::new(Cursor::new(replies), sent.clone());
    c.hello("fixture", "1").unwrap();
    c.connect().unwrap();
    let mut count = 0;
    c.load(|_, sites| count += sites.len()).unwrap();
    assert_eq!(count, 1);
    let p = c.matches(&dest(), 0).unwrap();
    assert_eq!(p, c.search("fixture", 0).unwrap());
    let r = &p.items[0].reference;
    assert!(c.names(std::slice::from_ref(r)).unwrap()[0].is_some());
    let values = c
        .get(
            r,
            &dest(),
            &[Role::Username, Role::Password, Role::Otp],
            None,
        )
        .unwrap();
    assert_eq!(values.len(), 3);
    c.save(
        "vault",
        &dest().origin,
        "Saved",
        "fixture-user",
        &values[1].1,
    )
    .unwrap();
    c.dismiss().unwrap();
    assert!(matches!(
        c.get(r, &dest(), &[Role::Password], None),
        Err(Error::Stale)
    ));
    c.forget().unwrap();

    let bytes = sent.0.lock().unwrap();
    let mut input = &bytes[..];
    for expected in requests {
        let n = u32::from_le_bytes(input[..4].try_into().unwrap()) as usize;
        let (body, rest) = input[4..].split_at(n);
        if body[0] == 1 {
            assert!(body[1..] == *expected.as_str().unwrap().as_bytes());
        } else {
            assert_eq!(body[0], 0);
            let actual: serde_json::Value = serde_json::from_slice(&body[1..]).unwrap();
            assert!(actual == expected);
        }
        input = rest;
    }
    assert!(input.is_empty());
}

#[test]
fn rejects_stale_pages_and_wrong_site_matches() {
    let page = r#"{"id":4,"op":"page","data":{"items":[{"reference":{"vault":"a","item":"b","snapshot":4},"title":"A","vault_label":"A","sites":[{"origin":"https://login.example.test","behavior":"exact"}]}],"next":null}}"#;
    for msg in [
        page.replace("login.example.test", "unrelated.test"),
        page.replace("exact", "never"),
        page.replace(r#""snapshot":4"#, r#""snapshot":5"#),
        page.replace("https:", "http:"),
        page.replace("login.example.test", "login.example.test/private"),
    ] {
        let mut c = session(reply(&msg));
        assert_eq!(c.matches(&dest(), 0), Err(Error::Protocol));
        assert_eq!(c.names(&[item()]), Err(Error::Stale));
    }
}

#[test]
fn permission_refusal_purges_snapshots_and_unknown_errors_are_private() {
    for (reason, expected) in [
        ("locked", Error::Locked),
        ("denied", Error::Denied),
        ("raw-private", Error::Protocol),
    ] {
        let mut c = session(reply(&format!(
            r#"{{"id":4,"op":"error","data":"{reason}"}}"#
        )));
        assert_eq!(c.names(&[item()]), Err(expected));
        assert_eq!(c.names(&[item()]), Err(Error::Stale));
    }
}
