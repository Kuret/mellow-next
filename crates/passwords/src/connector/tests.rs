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
