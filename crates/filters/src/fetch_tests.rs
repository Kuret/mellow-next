use super::*;
use crate::testing::{Reply, Server, fetcher};
use flate2::{Compression, write::GzEncoder};
use std::io::Write;

const LIST: &str = "! Title: Test\n||ad.test^\n";

async fn fetch(server: &Server, path: &str) -> Result<Fetched, FetchError> {
    fetch_from(
        &server.url("lists.test", path),
        Origin::Catalog,
        &Parts::new(),
    )
    .await
}

async fn fetch_from(url: &str, origin: Origin, known: &Parts) -> Result<Fetched, FetchError> {
    fetcher().list(&address(url)?, origin, known).await
}

fn text(fetched: Result<Fetched, FetchError>) -> String {
    match fetched {
        Ok(Fetched::New(document)) => document.text,
        other => panic!("{other:?}"),
    }
}

#[tokio::test]
async fn a_request_says_nothing_about_the_owner() {
    let server = Server::start().await;
    // A host that tries to recognise the browser the next time.
    let cookie = |reply: Reply| reply.header("Set-Cookie", "id=owner; Secure; Path=/");
    server.set("/a/list.txt", cookie(Reply::redirect("/a/moved.txt")));
    server.set(
        "/a/moved.txt",
        cookie(Reply::text("||ad.test^\n!#include more.txt\n")),
    );
    server.set("/a/more.txt", cookie(Reply::text("||more.test^\n")));
    assert_eq!(
        text(fetch(&server, "/a/list.txt").await),
        "||ad.test^\n||more.test^\n"
    );
    fetch(&server, "/a/list.txt").await.unwrap();
    let seen = server.seen();
    assert_eq!(seen.len(), 6);
    for request in seen {
        let mut names: Vec<_> = request
            .head
            .lines()
            .skip(1)
            .filter_map(|line| Some(line.split_once(':')?.0))
            .collect();
        names.sort_unstable();
        // The complete list. A cookie, referrer, language, date, platform or
        // version would be one more name here.
        assert_eq!(names, ["accept", "accept-encoding", "host", "user-agent"]);
        assert_eq!(request.header("user-agent"), Some("mozilla/5.0"));
        assert_eq!(request.header("accept"), Some("*/*"));
        assert!(request.head.starts_with("get /a/"));
    }
}

#[tokio::test]
async fn a_public_host_cannot_send_us_to_a_private_address() {
    let server = Server::start().await;
    server.set("/secret.txt", Reply::text(LIST));
    let port = server.url("", "/secret.txt");
    let port = port.trim_start_matches("https://");
    for target in [
        format!("https://127.0.0.1{port}"),
        format!("https://[::1]{port}"),
        format!("https://[::ffff:127.0.0.1]{port}"),
        // Also in its less obvious forms.
        format!("https://2130706433{port}"),
        format!("https://inner.test{port}"),
        "http://other.test/list.txt".into(),
        "file:///etc/passwd".into(),
        format!("https://user@other.test{port}"),
    ] {
        server.set("/list.txt", Reply::redirect(target.clone()));
        for origin in [Origin::Catalog, Origin::Owner] {
            let url = server.url("lists.test", "/list.txt");
            let result = fetch_from(&url, origin, &Parts::new()).await;
            assert_eq!(result, Err(FetchError::Refused), "{target}");
        }
        assert_eq!(server.take(), ["/list.txt", "/list.txt"], "{target}");
    }
    // Also through a second public host, and in an include.
    server.set(
        "/list.txt",
        Reply::redirect(server.url("other.test", "/second.txt")),
    );
    server.set(
        "/second.txt",
        Reply::redirect(server.url("127.0.0.1", "/secret.txt")),
    );
    assert_eq!(fetch(&server, "/list.txt").await, Err(FetchError::Refused));
    server.set(
        "/list.txt",
        Reply::text("||ad.test^\n!#include second.txt\n"),
    );
    assert_eq!(fetch(&server, "/list.txt").await, Err(FetchError::Refused));
    assert!(!server.take().contains(&"/secret.txt".into()));
}

#[tokio::test]
async fn only_the_owner_may_use_a_private_host() {
    let server = Server::start().await;
    server.set("/list.txt", Reply::text(LIST));
    for host in ["home.test", "127.0.0.1"] {
        let url = server.url(host, "/list.txt");
        assert!(fetch_from(&url, Origin::Owner, &Parts::new()).await.is_ok());
        assert_eq!(
            fetch_from(&url, Origin::Catalog, &Parts::new()).await,
            Err(FetchError::Refused)
        );
    }
    // From there to another private host is fine, and to a public one. Back
    // from the public one is not.
    server.set(
        "/a.txt",
        Reply::redirect(server.url("inner.test", "/list.txt")),
    );
    let start = server.url("home.test", "/a.txt");
    assert!(
        fetch_from(&start, Origin::Owner, &Parts::new())
            .await
            .is_ok()
    );
    server.set(
        "/a.txt",
        Reply::redirect(server.url("lists.test", "/b.txt")),
    );
    server.set(
        "/b.txt",
        Reply::redirect(server.url("home.test", "/list.txt")),
    );
    let result = fetch_from(&start, Origin::Owner, &Parts::new()).await;
    assert_eq!(result, Err(FetchError::Refused));
}

#[tokio::test]
async fn a_page_is_not_a_list() {
    let server = Server::start().await;
    for reply in [
        Reply::typed("text/html", "||ad.test^"),
        Reply::text("<!DOCTYPE html><title>Sign in</title>"),
        Reply::text("\u{feff}\r\n  <html>"),
        Reply::typed("application/octet-stream", "<?xml version='1.0'?>"),
        Reply::typed("image/png", "||ad.test^"),
        Reply::typed("application/json", "{}"),
        Reply::text(LIST).header("Content-Encoding", "br"),
        Reply::text(LIST).header("Content-Encoding", "gzip"),
        Reply {
            headers: Vec::new(),
            ..Reply::text(LIST)
        },
    ] {
        server.set("/list.txt", reply);
        assert_eq!(fetch(&server, "/list.txt").await, Err(FetchError::NotAList));
    }
    for (status, error) in [
        (204, FetchError::Refused),
        (206, FetchError::Refused),
        // We asked without an ETag, so this answer makes no sense.
        (304, FetchError::Refused),
        (403, FetchError::Refused),
        (404, FetchError::Refused),
        (429, FetchError::Offline),
        (503, FetchError::Offline),
    ] {
        server.set(
            "/list.txt",
            Reply {
                status,
                ..Reply::text(LIST)
            },
        );
        assert_eq!(fetch(&server, "/list.txt").await, Err(error), "{status}");
    }
    server.set("/list.txt", Reply::redirect("/list.txt"));
    assert_eq!(fetch(&server, "/list.txt").await, Err(FetchError::Refused));
    let url = "https://missing.test/list.txt";
    let result = fetch_from(url, Origin::Owner, &Parts::new()).await;
    assert_eq!(result, Err(FetchError::Offline));
}

#[tokio::test]
async fn a_huge_body_is_cut_off() {
    let server = Server::start().await;
    let line = "||ad.test^\n".repeat(95_326);
    assert!(line.len() > 1024 * 1024);
    // 100 MiB, once announced and once not.
    let mut stream = Reply::text(line.clone());
    stream.chunks = 100;
    server.set("/list.txt", stream);
    assert_eq!(fetch(&server, "/list.txt").await, Err(FetchError::TooLarge));
    // Stopped on the way, give or take what the sockets hold.
    assert!(server.sent() < 32 * 1024 * 1024, "{} bytes", server.sent());
    server.set("/list.txt", Reply::text(line.repeat(17)));
    assert_eq!(fetch(&server, "/list.txt").await, Err(FetchError::TooLarge));
    // The same in a few kilobytes.
    let mut gzip = GzEncoder::new(Vec::new(), Compression::best());
    for _ in 0..100 {
        gzip.write_all(line.as_bytes()).unwrap();
    }
    let gzip = gzip.finish().unwrap();
    assert!(gzip.len() < 1024 * 1024);
    let bomb = Reply::typed("text/plain", gzip).header("Content-Encoding", "gzip");
    server.set("/list.txt", bomb);
    assert_eq!(fetch(&server, "/list.txt").await, Err(FetchError::TooLarge));
    // Small files that add up, and files that only include each other.
    server.set("/list.txt", Reply::text("!#include big.txt\n".repeat(17)));
    server.set("/big.txt", Reply::text(line));
    assert_eq!(fetch(&server, "/list.txt").await, Err(FetchError::TooLarge));
    server.set("/0.txt", Reply::text("!#include 1.txt\n".repeat(40)));
    for n in 1..30 {
        let next = format!("!#include {}.txt\n", n + 1);
        server.set(&format!("/{n}.txt"), Reply::text(next.repeat(40)));
    }
    server.set("/30.txt", Reply::text(""));
    assert_eq!(fetch(&server, "/0.txt").await, Err(FetchError::TooLarge));
}

#[tokio::test]
async fn includes_stay_in_their_folder() {
    let server = Server::start().await;
    server.set(
        "/lists/main.txt",
        Reply::text(format!(
            "||a.test^\n!#include b.txt\n!#include sub%20folder/c.txt\n!#include b.txt\n\
             !#include ../secret.txt\n!#include /secret.txt\n!#include %2e%2e/secret.txt\n\
             !#include ..%2fsecret.txt\n!#include {}\n!#include http://lists.test/lists/b.txt\n\
             !#include main.txt\n!#included\n||z.test^",
            server.url("other.test", "/lists/b.txt")
        )),
    );
    server.set("/lists/b.txt", Reply::text("||b.test^"));
    server.set(
        "/lists/sub%20folder/c.txt",
        Reply::text("||c.test^\n!#include d.txt\n!#include ../main.txt\n"),
    );
    server.set("/lists/sub%20folder/d.txt", Reply::text("||d.test^\n"));
    server.set("/secret.txt", Reply::text("||secret.test^\n"));
    let list = text(fetch(&server, "/lists/main.txt").await);
    let rules: Vec<_> = list.lines().filter(|line| !line.starts_with('!')).collect();
    let want = [
        "||a.test^",
        "||b.test^",
        "||c.test^",
        "||d.test^",
        "||b.test^",
        "||z.test^",
    ];
    assert_eq!(rules, want);
    assert!(list.contains("!#included\n"));
    assert_eq!(
        server.take(),
        [
            "/lists/main.txt",
            "/lists/b.txt",
            "/lists/sub%20folder/c.txt",
            "/lists/sub%20folder/d.txt"
        ]
    );
    // A missing part makes the list incomplete, so the whole copy is refused.
    server.set("/lists/b.txt", Reply::status(404));
    assert_eq!(
        fetch(&server, "/lists/main.txt").await,
        Err(FetchError::Refused)
    );

    for (count, ok) in [(32, true), (33, false)] {
        let names = (0..count).map(|n| format!("!#include part-{n}.txt\n"));
        server.set("/lists/main.txt", Reply::text(names.collect::<String>()));
        for n in 0..count {
            server.set(&format!("/lists/part-{n}.txt"), Reply::text("||ad.test^\n"));
        }
        let result = fetch(&server, "/lists/main.txt").await;
        assert_eq!(result.is_ok(), ok, "{count}");
    }
}

#[tokio::test]
async fn an_unchanged_list_is_not_sent_again() {
    let server = Server::start().await;
    let url = server.url("lists.test", "/list.txt");
    let list = |rule: &str| Reply::text(format!("{rule}\n!#include part.txt\n"));
    server.set("/list.txt", list("||ad.test^").header("ETag", "\"one\""));
    server.set(
        "/part.txt",
        Reply::text("||part.test^\n").header("ETag", "W/\"two\""),
    );
    let Ok(Fetched::New(first)) = fetch_from(&url, Origin::Catalog, &Parts::new()).await else {
        panic!("no list")
    };
    let again = fetch_from(&url, Origin::Catalog, &first.parts).await;
    assert_eq!(again, Ok(Fetched::Unchanged));
    let last = server.seen();
    assert_eq!(last[2].header("if-none-match"), Some("\"one\""));
    assert_eq!(last[3].header("if-none-match"), Some("w/\"two\""));
    // One changed file is enough, and the other comes from our copy.
    server.set("/list.txt", list("||new.test^").header("ETag", "\"three\""));
    let Ok(Fetched::New(second)) = fetch_from(&url, Origin::Catalog, &first.parts).await else {
        panic!("no list")
    };
    assert_eq!(second.text, "||new.test^\n||part.test^\n");
    assert_eq!(second.parts.len(), 2);
    // A host without ETags sends the same text. That is not a new list.
    server.set("/list.txt", list("||new.test^"));
    let again = fetch_from(&url, Origin::Catalog, &second.parts).await;
    assert_eq!(again, Ok(Fetched::Unchanged));
}

/// An ETag can be a name for one browser. We chose the hosts in the
/// catalogue, and nobody chose the host of the owner's own list for us.
#[tokio::test]
async fn only_catalogue_hosts_get_a_validator() {
    let server = Server::start().await;
    let url = server.url("lists.test", "/list.txt");
    let tagged = |text: &str| {
        Reply::text(text)
            .header("ETag", "\"browser-7\"")
            .header("Last-Modified", "Fri, 01 Jan 2027 00:00:00 GMT")
    };
    server.set("/list.txt", tagged("||ad.test^\n!#include part.txt\n"));
    server.set("/part.txt", tagged("||part.test^\n"));
    for origin in [Origin::Catalog, Origin::Owner] {
        let Ok(Fetched::New(first)) = fetch_from(&url, origin, &Parts::new()).await else {
            panic!("no list")
        };
        let before = server.seen().len();
        let mut known = first.parts;
        if origin == Origin::Owner {
            assert!(known.values().all(|part| part.etag.is_none()), "kept a tag");
            // Saved by an earlier version, or while the list was ours.
            for part in known.values_mut() {
                part.etag = Some("\"browser-7\"".into());
            }
        }
        let again = fetch_from(&url, origin, &known).await;
        assert_eq!(again, Ok(Fetched::Unchanged), "{origin:?}");
        let seen = server.seen().split_off(before);
        assert_eq!(seen.len(), 2);
        for request in seen {
            let sent = request.header("if-none-match").is_some();
            assert_eq!(sent, origin == Origin::Catalog, "{}", request.path);
            assert_eq!(request.header("if-modified-since"), None);
        }
    }
}

#[test]
fn accepts_only_https_addresses() {
    for bad in [
        "",
        "lists.test/list.txt",
        "http://lists.test/list.txt",
        "ftp://lists.test/list.txt",
        "file:///etc/passwd",
        "data:text/plain,||ad.test^",
        "https://user:secret@lists.test/",
        "https://",
        &format!("https://lists.test/{}", "x".repeat(2048)),
    ] {
        assert_eq!(address(bad), Err(FetchError::Address), "{bad}");
    }
    let url = address(" https://lists.test/list.txt?a=b#part ").unwrap();
    assert_eq!(url.as_str(), "https://lists.test/list.txt?a=b");
}

#[test]
fn knows_private_addresses() {
    for ip in [
        "0.0.0.0",
        "10.1.2.3",
        "100.64.0.1",
        "100.127.255.255",
        "127.0.0.1",
        "169.254.169.254",
        "172.16.0.1",
        "192.0.0.1",
        "192.168.1.1",
        "198.18.0.1",
        "224.0.0.1",
        "255.255.255.255",
        "::",
        "::1",
        "::ffff:10.0.0.1",
        "::10.0.0.1",
        "64:ff9b::127.0.0.1",
        "2002:7f00:1::",
        "2001:db8::1",
        "fc00::1",
        "fd12::1",
        "fe80::1",
        "ff02::1",
    ] {
        assert!(private(ip.parse().unwrap()), "{ip}");
    }
    for ip in [
        "1.1.1.1",
        "100.63.0.1",
        "100.128.0.1",
        "172.32.0.1",
        "185.199.108.153",
        "::ffff:1.1.1.1",
        "64:ff9b::101:101",
        "2002:101:101::",
        "2606:4700::1111",
    ] {
        assert!(!private(ip.parse().unwrap()), "{ip}");
    }
}
