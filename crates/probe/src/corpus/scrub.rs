//! Removes personal data from a recording before it is stored.
//!
//! The rule is to keep only what is clearly harmless, never to look for what
//! is harmful. Cookies, headers and bodies are not recorded at all. Text and
//! attributes of the page are dropped, apart from tag names, ids and classes.
use super::{FORMAT, Group, Page, Recorded, kind_from};
use anyhow::{Context, Result, ensure};
use mellow_blocking::Kind;
use serde::Deserialize;
use std::collections::{BTreeMap, BTreeSet};
use url::Url;

/// What takes the place of a removed value.
const GONE: &str = "x";
const MAX_URL: usize = 600;
const MAX_ELEMENTS: usize = 4000;

/// A preflight asks whether the real request may be sent. It comes from the
/// browser, and blocking the real one is what counts.
fn preflight(method: &str) -> bool {
    method.eq_ignore_ascii_case("OPTIONS")
}

/// The recorder's output. It only ever exists in a temporary file.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Raw {
    pub id: String,
    pub group: Group,
    pub top: String,
    pub recorded: Option<String>,
    pub requests: Vec<RawRequest>,
    pub tree: Element,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RawRequest {
    pub kind: String,
    pub url: String,
    pub method: String,
    pub source: Option<String>,
    pub via: Option<usize>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Element {
    pub tag: String,
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub classes: Vec<String>,
    #[serde(default)]
    pub children: Vec<Element>,
}

/// Names of fields whose value is personal whatever it looks like.
const PERSONAL: &[&str] = &[
    "account",
    "address",
    "auth",
    "birth",
    "city",
    "cpu",
    "memory",
    "client",
    "code",
    "consent",
    "contact",
    "cookie",
    "customer",
    "device",
    "email",
    "fingerprint",
    "geo",
    "guid",
    "hash",
    "ip",
    "key",
    "lat",
    "location",
    "login",
    "lon",
    "mail",
    "member",
    "name",
    "pass",
    "person",
    "phone",
    "postcode",
    "profile",
    "pwd",
    "search",
    "secret",
    "session",
    "sig",
    "subscriber",
    "tel",
    "token",
    "user",
    "uuid",
    "visitor",
    "zip",
];
/// The same, but only as a whole word, because they are part of other words.
const PERSONAL_WORDS: &[&str] = &["cid", "id", "pid", "q", "query", "sid", "uid", "vid"];

fn personal(field: &str) -> bool {
    let field = field.to_ascii_lowercase();
    PERSONAL.iter().any(|word| field.contains(word))
        || field
            .split(|c: char| !c.is_ascii_alphabetic())
            .any(|word| PERSONAL_WORDS.contains(&word))
        || field.ends_with("id")
}

/// Short numbers, and letters that read as a word such as `PageView`.
fn harmless(value: &str) -> bool {
    if value.bytes().all(|c| c.is_ascii_digit()) {
        return value.len() <= 3;
    }
    let word = |piece: &str| {
        !piece.is_empty()
            && piece.len() <= 14
            && piece.bytes().all(|c| c.is_ascii_alphabetic())
            && !token(piece)
            && humps(piece)
                .iter()
                .all(|hump| hump.len() < 5 || !hump.bytes().all(|c| c.is_ascii_uppercase()))
    };
    // `DE-BY` is a province. `de-DE` is a language.
    let upper = value.bytes().all(|c| c.is_ascii_uppercase() || c == b'-');
    if upper && value.contains('-') {
        return false;
    }
    value.len() <= 24 && value.split(['-', '_', '.']).all(word)
}

/// Cut `myADKStub` into `my`, `ADK` and `Stub`, and digits from letters.
fn humps(piece: &str) -> Vec<&str> {
    let bytes = piece.as_bytes();
    let mut cuts = vec![0];
    for i in 1..bytes.len() {
        let (last, this) = (bytes[i - 1], bytes[i]);
        let next_is_lower = bytes.get(i + 1).is_some_and(u8::is_ascii_lowercase);
        let cut = last.is_ascii_digit() != this.is_ascii_digit()
            || last.is_ascii_lowercase() && this.is_ascii_uppercase()
            || last.is_ascii_uppercase() && this.is_ascii_uppercase() && next_is_lower;
        if cut {
            cuts.push(i);
        }
    }
    cuts.push(bytes.len());
    cuts.windows(2).map(|w| &piece[w[0]..w[1]]).collect()
}

/// Random letters have long runs without a vowel.
fn consonants(text: &str) -> usize {
    text.split(|c: char| "aeiouyAEIOUY".contains(c))
        .map(str::len)
        .max()
        .unwrap_or(0)
}

/// A part of a path, a host or a value that could identify someone, or that
/// is only random. Words, sizes and version numbers are not.
fn token(piece: &str) -> bool {
    if piece.is_empty() {
        return false;
    }
    if !piece.bytes().all(|c| c.is_ascii_alphanumeric()) || piece.len() > 24 {
        return true;
    }
    let humps = humps(piece);
    let number = |hump: &&str| hump.as_bytes()[0].is_ascii_digit();
    if humps.iter().filter(|h| number(h)).any(|h| h.len() >= 6) {
        return true;
    }
    let digits = humps.iter().filter(|h| number(h)).count();
    let letters: Vec<_> = humps.iter().filter(|h| !number(h)).collect();
    if let [_, "x", _] = humps[..] {
        return false;
    }
    if digits > 0 {
        // `v3`, `mp4`, `64px` and `Increase2` stay.
        let long = piece.len() >= 5 && humps.len() >= 3;
        return long
            || piece.len() >= 8 && humps.iter().filter(|h| number(h)).any(|h| h.len() >= 2);
    }
    let total: usize = letters.iter().map(|h| h.len()).sum();
    (letters.len() >= 2 && total < 3 * letters.len())
        || letters.iter().any(|hump| consonants(hump) >= 6)
        || (piece.len() >= 6 && letters.len() == 1 && piece.bytes().all(|c| c.is_ascii_uppercase()))
}

/// Words in file names that rules look for. Other words in the name of a
/// picture or article can be somebody's name.
const KNOWN: &[&str] = &[
    "ad",
    "ads",
    "advert",
    "adverts",
    "advertisement",
    "analytics",
    "api",
    "article",
    "async",
    "auction",
    "background",
    "banner",
    "banners",
    "beacon",
    "bid",
    "bids",
    "collect",
    "config",
    "consent",
    "container",
    "cookie",
    "count",
    "counter",
    "data",
    "event",
    "events",
    "frame",
    "get",
    "gtag",
    "header",
    "hit",
    "html",
    "icon",
    "iframe",
    "image",
    "images",
    "img",
    "impression",
    "js",
    "leaderboard",
    "list",
    "log",
    "logo",
    "mobile",
    "page",
    "pageview",
    "pixel",
    "pixels",
    "player",
    "popup",
    "prebid",
    "promo",
    "settings",
    "safeframe",
    "send",
    "set",
    "sponsor",
    "sponsored",
    "sprite",
    "stat",
    "stats",
    "submit",
    "sync",
    "tag",
    "tags",
    "teaser",
    "thumb",
    "tile",
    "track",
    "tracker",
    "tracking",
    "user",
    "video",
    "view",
    "web",
];
const MAX_WORDS: usize = 4;

fn is_known(piece: &str) -> bool {
    KNOWN.iter().any(|word| piece.eq_ignore_ascii_case(word))
}

/// Replace every suspicious piece between the separators and keep the rest.
/// Beside a token, short pieces with a digit or only hex digits go as well,
/// because a UUID is cut up by its own separators.
fn pieces(text: &str, separators: &[char]) -> String {
    let near = text.split(separators).any(token);
    let gone = |piece: &str| {
        let hex = piece.len() >= 4 && piece.bytes().all(|c| c.is_ascii_hexdigit());
        let digit = piece.bytes().any(|c| c.is_ascii_digit());
        !piece.is_empty() && (token(piece) || near && (hex || digit))
    };
    let mut out = String::new();
    for part in text.split_inclusive(separators) {
        let (piece, end) = match part.strip_suffix(separators) {
            Some(piece) => (piece, &part[piece.len()..]),
            None => (part, ""),
        };
        out += if gone(piece) { GONE } else { piece };
        out += end;
    }
    out
}

/// Fields in a query, or after a `;` in a path as some advert servers use.
fn fields(text: &str, separator: char) -> String {
    let field = |pair: &str| {
        let (name, value) = match pair.split_once('=') {
            Some((name, value)) => (name, Some(value)),
            None => (pair, None),
        };
        let plain = |c: u8| c.is_ascii_alphanumeric() || b"-_.[]".contains(&c);
        let safe = !name.is_empty()
            && name.len() <= 32
            && name.bytes().all(plain)
            && name
                .split(['-', '_', '.', '[', ']'])
                .all(|piece| !token(piece));
        let name = if safe { name } else { GONE };
        match value {
            None => name.to_owned(),
            Some(value) if safe && !personal(name) && harmless(value) => format!("{name}={value}"),
            Some("") => format!("{name}="),
            Some(_) => format!("{name}={GONE}"),
        }
    };
    let mut seen = Vec::new();
    for pair in text.split(separator).filter(|pair| !pair.is_empty()) {
        let pair = field(pair);
        if !seen.contains(&pair) {
            seen.push(pair);
        }
    }
    seen.join(&separator.to_string())
}

/// Only developers name these files. The others can carry a headline.
fn code(kind: Kind) -> bool {
    matches!(kind, Kind::Script | Kind::Style | Kind::Font)
}

/// None for an address that doesn't go over the network.
pub fn address(kind: Kind, text: &str) -> Option<String> {
    let url = Url::parse(text).ok()?;
    if !matches!(url.scheme(), "http" | "https" | "ws" | "wss") {
        return None;
    }
    // No user name, password or fragment from here on. A very long host has
    // another host in front, such as the speed test server that is closest.
    let labels: Vec<_> = url.host_str()?.split('.').collect();
    let labels = match labels.len() {
        0..=5 => labels,
        n => [&[GONE], &labels[n - 4..]].concat(),
    };
    // The registered domain is public, and it is what most rules name.
    let registered = labels.len().saturating_sub(2);
    let host: Vec<_> = labels
        .into_iter()
        .enumerate()
        .map(|(i, label)| {
            if i >= registered {
                return label.to_owned();
            }
            let piece = pieces(label, &['-', '_']);
            // A label of an IP address is a short number and stays.
            if piece.contains("--") || label.starts_with("xn--") {
                label.to_owned()
            } else {
                piece
            }
        })
        .collect();
    let port = url.port().map(|p| format!(":{p}")).unwrap_or_default();
    let segment = |segment: &str| match segment.split_once(';') {
        Some((name, rest)) => format!("{};{}", part(kind, name), fields(rest, ';')),
        None => part(kind, segment),
    };
    let path: Vec<_> = url.path().split('/').map(segment).collect();
    let mut out = format!(
        "{}://{}{port}{}",
        url.scheme(),
        host.join("."),
        path.join("/")
    );
    if let Some(query) = url.query() {
        let query = fields(query, '&');
        if out.len() + query.len() < MAX_URL && !query.is_empty() {
            out = format!("{out}?{query}");
        }
    }
    if out.len() > MAX_URL {
        let cut = out[..MAX_URL].rfind('/')?;
        out.truncate(cut + 1);
    }
    // The parser's own form, so that scrubbing twice changes nothing.
    Some(Url::parse(&out).ok()?.to_string())
}

/// `12.345` or `12.34,67.89`: a site can look up where the recorder is.
fn position(segment: &str) -> bool {
    let number = |c: u8| c.is_ascii_digit() || b".,-".contains(&c);
    let decimals = segment.rsplit_once('.').map_or(0, |(_, end)| end.len());
    !segment.is_empty() && segment.bytes().all(number) && (segment.contains(',') || decimals >= 3)
}

fn part(kind: Kind, segment: &str) -> String {
    // An encoded segment can hold anything, such as an address in an address.
    if segment.contains('%') {
        return GONE.into();
    }
    if position(segment) {
        return GONE.into();
    }
    const JOINS: [char; 4] = ['-', '_', ',', '+'];
    let text = pieces(segment, &['-', '_', '.', '~', ',', '!', '@', ':', '+', '=']);
    let (name, rest) = match text.find('.') {
        Some(dot) => text.split_at(dot),
        None => (text.as_str(), ""),
    };
    let word = |piece: &str| piece.bytes().filter(u8::is_ascii_alphabetic).count() > 1;
    let words = name.split(JOINS).filter(|piece| word(piece)).count();
    if words > MAX_WORDS {
        return format!("{GONE}{rest}");
    }
    // The name of a picture can be one first name.
    let picture = matches!(kind, Kind::Image | Kind::Media) && segment.contains('.');
    if code(kind) || words == 0 || words == 1 && !picture {
        return text;
    }
    let name: String = name
        .split_inclusive(JOINS)
        .map(|part| match part.strip_suffix(JOINS) {
            Some(piece) if word(piece) && !is_known(piece) => {
                format!("{GONE}{}", &part[piece.len()..])
            }
            None if word(part) && !is_known(part) => GONE.into(),
            _ => part.to_owned(),
        })
        .collect();
    format!("{name}{rest}")
}

/// Names of classes and ids are written by the site. Some are generated.
fn label(text: &str) -> Option<&str> {
    let plain = |c: u8| c.is_ascii_alphanumeric() || b"-_".contains(&c);
    let fine = !text.is_empty()
        && text.len() <= 60
        && text.bytes().all(plain)
        && !text.as_bytes()[0].is_ascii_digit()
        && text.split(['-', '_']).all(|piece| !token(piece));
    fine.then_some(text)
}

const TAGS: &[&str] = &[
    "a",
    "article",
    "aside",
    "b",
    "button",
    "div",
    "dl",
    "dt",
    "dd",
    "em",
    "figcaption",
    "figure",
    "footer",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "header",
    "i",
    "ins",
    "li",
    "main",
    "nav",
    "ol",
    "p",
    "section",
    "span",
    "strong",
    "table",
    "tbody",
    "td",
    "th",
    "thead",
    "tr",
    "ul",
];

/// One element per line. Any other tag becomes a `div`, so nothing in this
/// file can load or run.
pub fn html(tree: &Element) -> String {
    let mut out = String::new();
    let mut left = MAX_ELEMENTS;
    for child in &tree.children {
        write(child, 0, &mut left, &mut out);
    }
    out
}

fn write(element: &Element, depth: usize, left: &mut usize, out: &mut String) {
    if *left == 0 || depth > 60 {
        return;
    }
    *left -= 1;
    let tag = TAGS
        .iter()
        .find(|tag| **tag == element.tag)
        .unwrap_or(&"div");
    let indent = " ".repeat(depth);
    *out += &format!("{indent}<{tag}");
    if let Some(id) = label(&element.id) {
        *out += &format!(" id=\"{id}\"");
    }
    let classes: Vec<_> = element.classes.iter().filter_map(|c| label(c)).collect();
    if !classes.is_empty() {
        *out += &format!(" class=\"{}\"", classes.join(" "));
    }
    *out += ">\n";
    for child in &element.children {
        write(child, depth + 1, left, out);
    }
    *out += &format!("{indent}</{tag}>\n");
}

/// Check a stored file against the only form that [`html`] writes.
pub fn html_is_clean(text: &str) -> bool {
    text.lines().all(|line| {
        let line = line.trim_start_matches(' ');
        if let Some(tag) = line.strip_prefix("</").and_then(|l| l.strip_suffix('>')) {
            return TAGS.contains(&tag);
        }
        let Some(inner) = line.strip_prefix('<').and_then(|l| l.strip_suffix('>')) else {
            return false;
        };
        let (tag, mut rest) = inner.split_once(' ').unwrap_or((inner, ""));
        for name in ["id=\"", "class=\""] {
            if let Some(after) = rest.strip_prefix(name) {
                let Some((value, after)) = after.split_once('"') else {
                    return false;
                };
                if !value.split(' ').all(|v| label(v).is_some()) {
                    return false;
                }
                rest = after.trim_start();
            }
        }
        TAGS.contains(&tag) && rest.is_empty()
    })
}

/// The stored page and its reduced HTML.
pub fn page(raw: &Raw) -> Result<(Page, String)> {
    let top = address(Kind::Document, &raw.top).context("the page has no web address")?;
    let mut requests: Vec<Recorded> = Vec::new();
    // Where each raw request ended up. Dropped and repeated ones move others.
    let mut place = BTreeMap::new();
    for (i, request) in raw.requests.iter().enumerate() {
        if preflight(&request.method) {
            continue;
        }
        let kind = kind_from(&request.kind).with_context(|| request.kind.clone())?;
        let Some(url) = address(kind, &request.url) else {
            continue;
        };
        let source = request.source.as_deref();
        let source = source.and_then(|source| address(Kind::Frame, source));
        let next = Recorded {
            kind,
            url,
            method: request.method.to_ascii_uppercase(),
            source: source.filter(|source| *source != top),
            via: request.via.and_then(|via| place.get(&via).copied()),
        };
        let same = requests.iter().position(|r| *r == next);
        place.insert(i, same.unwrap_or(requests.len()));
        if same.is_none() {
            requests.push(next);
        }
    }
    let page = Page {
        format: FORMAT,
        id: raw.id.clone(),
        group: raw.group,
        recorded: raw.recorded.clone(),
        requests: link(&top, requests),
        top,
    };
    page.valid()?;
    clean(&page)?;
    Ok((page, html(&raw.tree)))
}

/// Make the links between requests consistent again.
fn link(top: &str, mut requests: Vec<Recorded>) -> Vec<Recorded> {
    let frames: BTreeSet<_> = requests
        .iter()
        .filter(|r| r.kind == Kind::Frame)
        .map(|r| r.url.clone())
        .collect();
    let site = |url: &str| Url::parse(url).map(|url| url.origin()).ok();
    let mut taken = BTreeSet::new();
    for request in &mut requests {
        // Without their values, two addresses can become one that seems to
        // redirect to several places. Keep the first, and let the page ask for
        // the others itself.
        request.via = request.via.filter(|via| taken.insert(*via));
        // A page can change its own address while it stays the same document.
        request.source = request
            .source
            .take()
            .filter(|source| frames.contains(source) || site(source) != site(top));
    }
    requests
}

/// Apply stricter rules to a stored page, without recording it again.
pub fn again(page: &mut Page) -> Result<()> {
    let gone = || "an address that isn't one".to_owned();
    page.top = address(Kind::Document, &page.top).with_context(gone)?;
    for r in &mut page.requests {
        r.url = address(r.kind, &r.url).with_context(gone)?;
        if let Some(source) = &mut r.source {
            *source = address(Kind::Frame, source).with_context(gone)?;
        }
    }
    let mut place = Vec::new();
    let mut kept = 0;
    for r in &page.requests {
        place.push(kept);
        kept += usize::from(!preflight(&r.method));
    }
    page.requests.retain(|r| !preflight(&r.method));
    for r in &mut page.requests {
        r.via = r.via.map(|via| place[via]);
    }
    page.requests = link(&page.top, std::mem::take(&mut page.requests));
    page.valid()?;
    clean(page)
}

/// True for every page in the repository: scrubbing again changes nothing.
pub fn clean(page: &Page) -> Result<()> {
    let same = |kind, url: &str| address(kind, url).as_deref() == Some(url);
    ensure!(
        same(Kind::Document, &page.top),
        "{} is not scrubbed",
        page.top
    );
    for r in &page.requests {
        ensure!(same(r.kind, &r.url), "{} is not scrubbed", r.url);
        let source = r.source.as_deref().is_none_or(|url| same(Kind::Frame, url));
        ensure!(source, "{:?} is not scrubbed", r.source);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identifiers_disappear_and_the_rest_of_an_address_stays() {
        for (raw, stored) in [
            // Query values.
            (
                "https://t.example/c?uid=8f14e45fceea167a5a36dedd4bea2543&ev=PageView&v=2",
                "https://t.example/c?uid=x&ev=PageView&v=2",
            ),
            (
                "https://t.example/c?email=jan%40voorbeeld.nl&q=hoofdpijn&name=jan&tid=UA-12345-1",
                "https://t.example/c?email=x&q=x&name=x&tid=x",
            ),
            (
                "https://t.example/c?ts=1767286800123&r=0.7361526&lang=nl&type=banner",
                "https://t.example/c?ts=x&r=x&lang=nl&type=banner",
            ),
            (
                "https://t.example/c?url=https%3A%2F%2Fshop.example%2Forder%2F1&a=&flag",
                "https://t.example/c?url=x&a=&flag",
            ),
            // Random letters without digits, and a name that is the token.
            (
                "https://t.example/c?a=kjhsdfkjhw&b=aGhTzKqLmN&8f14e45fceea167a=1",
                "https://t.example/c?a=x&b=x&x=x",
            ),
            // User, password and fragment.
            (
                "https://jan:geheim@t.example/p#access_token=abc",
                "https://t.example/p",
            ),
            // Paths, with their file types and words.
            (
                "https://t.example/u/8f14e45f-ceea-467a-9a36-dedd4bea2543/pixel.gif",
                "https://t.example/u/x-x-x-x-x/pixel.gif",
            ),
            (
                "https://t.example/_next/static/chunks/main-4f3a2b1c9d8e.js",
                "https://t.example/_next/static/chunks/main-x.js",
            ),
            (
                "https://t.example/ajax/libs/jquery/3.7.1/jquery.min.js",
                "https://t.example/ajax/libs/jquery/3.7.1/jquery.min.js",
            ),
            (
                "https://t.example/profile/jan%40voorbeeld.nl/photo.jpg",
                "https://t.example/profile/x/x.jpg",
            ),
            (
                "https://t.example/activity;src=8;ord=6151412;u1=0031612345678;cat=home?",
                "https://t.example/activity;src=8;ord=x;u1=x;cat=home",
            ),
            // Words that can be a name, and the headline of an article.
            (
                "https://t.example/foto/jan-jansen.jpg",
                "https://t.example/foto/x-x.jpg",
            ),
            (
                "https://t.example/Jan_Jansen_Banner_300x250.png",
                "https://t.example/x_x_Banner_300x250.png",
            ),
            (
                "https://t.example/minister-jansen-opent-nieuwe-brug-in-verweggistan/a",
                "https://t.example/x/a",
            ),
            // Random letters in both cases.
            (
                "https://t.example/qWzTRkBvXp/Rk7mPvQ/4HnXKWLT/m6wzrf/a.gif?itok=hTkoUmz&so=iboXQQeR",
                "https://t.example/x/x/x/x/a.gif?itok=x&so=x",
            ),
            (
                "https://t.example/foto/Zarabel.jpg",
                "https://t.example/foto/x.jpg",
            ),
            // Where the recorder is, according to its IP address.
            (
                "https://t.example/v1/geocode/12.345/67.891/wwir.json",
                "https://t.example/v1/geocode/x/x/x.json",
            ),
            (
                "https://t.example/l/12.34,67.89?geocode=12.34,67.89&lat=12&region=DE&ur=DE-BY&hl=de-DE",
                "https://t.example/l/x?geocode=x&lat=x&region=DE&ur=x&hl=de-DE",
            ),
            (
                "wss://fra.test.provider.example.prod.hosts.server.example/ws",
                "wss://x.prod.hosts.server.example/ws",
            ),
            // Host names.
            (
                "https://4a3b5c6d7e8f90.safeframe.example/container.html",
                "https://x.safeframe.example/container.html",
            ),
            (
                "https://k.p4xq7zt.example/a.gif",
                "https://k.p4xq7zt.example/a.gif",
            ),
            ("https://127.0.0.1:8080/a", "https://127.0.0.1:8080/a"),
            (
                "wss://live.example/socket?token=abc",
                "wss://live.example/socket?token=x",
            ),
        ] {
            let kind = match raw.ends_with(".js") {
                true => Kind::Script,
                false => Kind::Image,
            };
            let scrubbed = |url| address(kind, url);
            assert_eq!(scrubbed(raw).as_deref(), Some(stored));
            assert_eq!(scrubbed(stored).as_deref(), Some(stored), "twice");
        }
        for local in [
            "data:text/plain,jan",
            "blob:https://a.example/1",
            "about:blank",
            "x",
        ] {
            assert_eq!(address(Kind::Image, local), None, "{local}");
        }
    }

    #[test]
    fn the_names_of_scripts_stay_readable() {
        for name in [
            "googleTagManager.js",
            "myADKStub.js",
            "site-header-menu.js",
            "jquery-3.7.1.min.js",
            "prebid9.js",
            "ad-banner-300x250.js",
            "gpt.js",
        ] {
            let url = format!("https://t.example/js/{name}");
            assert_eq!(address(Kind::Script, &url), Some(url));
        }
    }

    #[test]
    fn a_marker_in_every_personal_place_never_reaches_the_files() {
        // Looks like an identifier, so it must go wherever it appears.
        let marker = "Zq7Xk2Lp9Vw4";
        let url = |place: &str| format!("https://a.example/{place}");
        let urls = [
            url(marker),
            url(&format!("user-{marker}/a.js")),
            url(&format!("a?b={marker}")),
            url(&format!("a?{marker}=b")),
            url(&format!("a;b={marker}")),
            url(&format!("a#{marker}")),
            format!("https://{marker}.a.example/"),
            format!("https://{marker}:{marker}@a.example/"),
        ];
        let child = Element {
            tag: marker.into(),
            id: marker.into(),
            classes: vec![marker.into(), format!("u-{marker}"), "advert".into()],
            children: Vec::new(),
        };
        let request = |kind: &str, url: &str| RawRequest {
            kind: kind.into(),
            url: url.into(),
            method: "get".into(),
            source: Some(url.into()),
            via: None,
        };
        let mut requests = vec![request("document", "https://a.example/")];
        requests[0].source = None;
        requests.extend(urls.iter().map(|u| request("image", u)));
        let raw = Raw {
            id: "marker".into(),
            group: Group::Sample,
            top: "https://a.example/".into(),
            recorded: None,
            requests,
            tree: Element {
                children: vec![child],
                ..Element::default()
            },
        };
        let (page, html) = page(&raw).unwrap();
        let all = format!("{}{html}", page.to_json().unwrap()).to_ascii_lowercase();
        assert!(!all.contains(&marker.to_ascii_lowercase()), "{all}");
        assert_eq!(html, "<div class=\"advert\">\n</div>\n");
        assert!(html_is_clean(&html));
    }

    #[test]
    fn only_the_reduced_form_of_a_page_is_clean() {
        for bad in [
            "Jan",
            "<div>Jan</div>",
            "<script>",
            "<img src=\"https://a.example/\">",
            "<div data-user=\"jan\">",
            "<div id=\"u-8f14e45fceea\">",
            "<div class=\"a\" onclick=\"b\">",
            "<!-- Jan -->",
        ] {
            assert!(!html_is_clean(bad), "{bad}");
        }
        assert!(html_is_clean(
            "<div id=\"top\" class=\"ad-slot wide\">\n <p>\n </p>\n</div>\n"
        ));
    }

    #[test]
    fn a_redirect_still_points_at_its_hop_after_others_are_dropped() {
        let text = r#"{"id":"a","group":"sample","top":"https://a.example/","recorded":null,"tree":{"tag":"body"},
          "requests":[
            {"kind":"document","url":"https://a.example/","method":"GET","source":null,"via":null},
            {"kind":"image","url":"data:image/png,x","method":"GET","source":null,"via":null},
            {"kind":"other","url":"https://a.example/1","method":"OPTIONS","source":null,"via":null},
            {"kind":"image","url":"https://a.example/1","method":"GET","source":null,"via":null},
            {"kind":"image","url":"https://a.example/1","method":"GET","source":null,"via":null},
            {"kind":"image","url":"https://b.example/2","method":"GET","source":null,"via":4}]}"#;
        let (page, _) = page(&serde_json::from_str(text).unwrap()).unwrap();
        assert_eq!(page.requests.len(), 3);
        assert_eq!(page.requests[2].via, Some(1));
    }
}
