//! An advisory, device-local membership test for the key menu. Session seals
//! the bytes and scopes the key to one account and one Space. Even a valid
//! hit carries no authority to read a credential or select an item.
//!
//! When the device also keeps usernames, each website's names are sealed
//! again under a key made from that website. Reading them takes the address,
//! and nothing else about a login is ever stored.
use crate::{
    connector::{Behavior, Destination, Site},
    policy::destination,
};
use chacha20poly1305::{ChaCha20Poly1305, KeyInit as _, Nonce, aead::Aead};
use hmac::{Hmac, KeyInit, Mac};
use rand::{RngCore, rngs::OsRng};
use sha2::Sha256;
use std::collections::BTreeSet;
use zeroize::Zeroizing;

const FORMAT: &[u8] = b"MWH1";
const NAMED: &[u8] = b"MWH2";
const WIDTH: usize = 32;
const MAX: usize = 100_000;
const TAGS: &[u8] = b"mellow/website-hints/v1";
const NAMES: &[u8] = b"mellow/website-names/v1";
// The oldest rows make room for new ones.
const ROWS: usize = 4096;
const ROW_BYTES: usize = 1 << 20;
const ROW_NAMES: usize = 16;
const NAME: usize = 255;

type Tag = [u8; WIDTH];

fn derive(key: &[u8; 32], context: &[u8], kind: u8, value: &str) -> Tag {
    let mut mac = Hmac::<Sha256>::new_from_slice(key).expect("fixed-length key");
    mac.update(context);
    mac.update(&[kind]);
    mac.update(value.as_bytes());
    mac.finalize().into_bytes().into()
}

fn tag(key: &[u8; 32], kind: u8, value: &str) -> Tag {
    derive(key, TAGS, kind, value)
}

/// An exact address first, then the registrable domain it belongs to.
fn scopes(dest: &Destination) -> impl Iterator<Item = (u8, &str)> {
    [
        (b'o', Some(dest.origin.as_str())),
        (b'd', dest.domain.as_deref()),
    ]
    .into_iter()
    .filter_map(|(kind, value)| Some((kind, value?)))
}

fn cipher(key: &[u8; 32], kind: u8, value: &str) -> ChaCha20Poly1305 {
    let secret = Zeroizing::new(derive(key, NAMES, kind, value));
    ChaCha20Poly1305::new((&*secret).into())
}

fn seal(key: &[u8; 32], kind: u8, value: &str, names: &[String]) -> Option<Vec<u8>> {
    let mut plain = Vec::new();
    for name in names {
        plain.push(u8::try_from(name.len()).ok()?);
        plain.extend_from_slice(name.as_bytes());
    }
    let mut sealed = vec![0; 12];
    OsRng.try_fill_bytes(&mut sealed).ok()?;
    let body = cipher(key, kind, value)
        .encrypt(Nonce::from_slice(&sealed), plain.as_slice())
        .ok()?;
    sealed.extend_from_slice(&body);
    Some(sealed)
}

fn open(key: &[u8; 32], kind: u8, value: &str, sealed: &[u8]) -> Option<Vec<String>> {
    let (nonce, body) = sealed.split_first_chunk::<12>()?;
    let plain = cipher(key, kind, value)
        .decrypt(Nonce::from_slice(nonce), body)
        .ok()?;
    let mut names = Vec::new();
    let mut rest = plain.as_slice();
    while let Some((&len, tail)) = rest.split_first() {
        let (name, tail) = tail.split_at_checked(len.into())?;
        names.push(String::from_utf8(name.to_vec()).ok()?);
        rest = tail;
    }
    Some(names)
}

struct View<'a> {
    named: bool,
    tags: &'a [Tag],
    rows: Vec<(&'a Tag, &'a [u8])>,
}

fn parse(bytes: &[u8]) -> Option<View<'_>> {
    if let Some(raw) = bytes.strip_prefix(FORMAT) {
        let (tags, rest) = raw.as_chunks::<WIDTH>();
        return (rest.is_empty() && tags.len() <= MAX).then_some(View {
            named: false,
            tags,
            rows: Vec::new(),
        });
    }
    let (count, raw) = bytes.strip_prefix(NAMED)?.split_first_chunk::<4>()?;
    let count = usize::try_from(u32::from_le_bytes(*count)).ok()?;
    if count > MAX {
        return None;
    }
    let (tags, mut raw) = raw.split_at_checked(count * WIDTH)?;
    let mut rows = Vec::new();
    while !raw.is_empty() {
        let (label, rest) = raw.split_first_chunk::<WIDTH>()?;
        let (len, rest) = rest.split_first_chunk::<2>()?;
        let (sealed, rest) = rest.split_at_checked(u16::from_le_bytes(*len).into())?;
        if rows.len() >= ROWS {
            return None;
        }
        rows.push((label, sealed));
        raw = rest;
    }
    Some(View {
        named: true,
        tags: tags.as_chunks::<WIDTH>().0,
        rows,
    })
}

fn write(named: bool, tags: &[Tag], rows: &[(&Tag, &[u8])]) -> Vec<u8> {
    if !named {
        return [FORMAT, tags.as_flattened()].concat();
    }
    let mut bytes = [
        NAMED,
        &(tags.len() as u32).to_le_bytes(),
        tags.as_flattened(),
    ]
    .concat();
    for (label, sealed) in rows {
        bytes.extend_from_slice(*label);
        bytes.extend_from_slice(&(sealed.len() as u16).to_le_bytes());
        bytes.extend_from_slice(sealed);
    }
    bytes
}

#[derive(Default)]
pub(crate) struct Index(BTreeSet<Tag>);

impl Index {
    pub fn extend(&mut self, key: &[u8; 32], sites: &[Site]) {
        for site in sites {
            if site.behavior == Behavior::Never {
                continue;
            }
            let Some(dest) = destination(&site.origin) else {
                continue;
            };
            let label = match (site.behavior, dest.domain.as_deref()) {
                (Behavior::Anywhere, Some(domain)) => tag(key, b'd', domain),
                _ => tag(key, b'o', &dest.origin),
            };
            self.0.insert(label);
        }
    }

    pub fn encode(self) -> Vec<u8> {
        write(false, &Vec::from_iter(self.0), &[])
    }

    /// Names outlive a refresh only for websites the account still lists.
    pub fn encode_named(self, prior: Option<&[u8]>) -> Vec<u8> {
        let mut rows = prior.and_then(parse).map(|v| v.rows).unwrap_or_default();
        rows.retain(|(label, _)| self.0.contains(*label));
        write(true, &Vec::from_iter(self.0), &rows)
    }
}

pub(crate) fn add_exact(
    prior: Option<Vec<u8>>,
    key: &[u8; 32],
    site: &Destination,
) -> Option<Vec<u8>> {
    let prior = prior.unwrap_or_else(|| FORMAT.to_vec());
    let view = parse(&prior)?;
    if view.tags.len() >= MAX || !view.tags.is_sorted() {
        return None;
    }
    let label = tag(key, b'o', &site.origin);
    let at = view.tags.binary_search(&label).err()?;
    let mut tags = view.tags.to_vec();
    tags.insert(at, label);
    Some(write(view.named, &tags, &view.rows))
}

pub(crate) fn contains(bytes: &[u8], key: &[u8; 32], dest: &Destination) -> bool {
    parse(bytes).is_some_and(|view| {
        scopes(dest).any(|(kind, value)| view.tags.binary_search(&tag(key, kind, value)).is_ok())
    })
}

/// Names saved for this exact address and for its whole domain. A login
/// limited to one address is never offered on a sibling.
pub(crate) fn names(bytes: &[u8], key: &[u8; 32], dest: &Destination) -> Vec<String> {
    let mut found = Vec::new();
    let Some(view) = parse(bytes) else {
        return found;
    };
    for (kind, value) in scopes(dest) {
        let label = tag(key, kind, value);
        if view.tags.binary_search(&label).is_err() {
            continue;
        }
        for (_, sealed) in view.rows.iter().filter(|(l, _)| **l == label) {
            for name in open(key, kind, value, sealed).unwrap_or_default() {
                if !found.contains(&name) {
                    found.push(name);
                }
            }
        }
    }
    found
}

/// Usernames the chooser showed for one page address since it was opened.
#[derive(Default)]
pub(crate) struct Learned {
    origin: Vec<String>,
    domain: Vec<String>,
}

impl Learned {
    /// `wide` is a login that may be used anywhere on the domain.
    pub fn add(&mut self, wide: bool, name: &str) {
        let list = if wide {
            &mut self.domain
        } else {
            &mut self.origin
        };
        if !name.trim().is_empty()
            && name.len() <= NAME
            && !name.chars().any(char::is_control)
            && list.len() < ROW_NAMES
            && !list.iter().any(|known| known == name)
        {
            list.push(name.into());
        }
    }
}

/// Replace what is kept for this address with what was just shown. Returns
/// nothing when the stored bytes already say the same.
pub(crate) fn learn(
    prior: &[u8],
    key: &[u8; 32],
    dest: &Destination,
    learned: &Learned,
) -> Option<Vec<u8>> {
    let view = parse(prior)?;
    let mut rows: Vec<(Tag, Vec<u8>)> = view
        .rows
        .iter()
        .map(|(label, sealed)| (**label, sealed.to_vec()))
        .collect();
    let mut changed = !view.named;
    for ((kind, value), shown) in scopes(dest).map(|scope| match scope.0 {
        b'o' => (scope, &learned.origin),
        _ => (scope, &learned.domain),
    }) {
        let label = tag(key, kind, value);
        // A website the last full refresh did not list keeps no names.
        let shown: &[String] = match view.tags.binary_search(&label) {
            Ok(_) => shown,
            Err(_) => &[],
        };
        let mut kept = rows.iter().filter(|row| row.0 == label);
        if let (Some(row), None) = (kept.next(), kept.next())
            && !shown.is_empty()
            && open(key, kind, value, &row.1).as_deref() == Some(shown)
        {
            continue;
        }
        let before = rows.len();
        rows.retain(|row| row.0 != label);
        changed |= rows.len() != before;
        if !shown.is_empty() {
            rows.push((label, seal(key, kind, value, shown)?));
            changed = true;
        }
    }
    if !changed {
        return None;
    }
    let size = |row: &(Tag, Vec<u8>)| WIDTH + 2 + row.1.len();
    let mut total: usize = rows.iter().map(size).sum();
    let mut old = 0;
    while rows.len() - old > ROWS || total > ROW_BYTES {
        total -= size(&rows[old]);
        old += 1;
    }
    let rows = Vec::from_iter(rows[old..].iter().map(|row| (&row.0, row.1.as_slice())));
    Some(write(true, view.tags, &rows))
}

#[cfg(test)]
mod tests {
    use super::*;
    const KEY: [u8; 32] = [77; 32];
    fn site(origin: &str, behavior: Behavior) -> Site {
        Site {
            origin: origin.into(),
            behavior,
        }
    }
    fn lookup(bytes: &[u8], url: &str) -> bool {
        contains(bytes, &KEY, &destination(url).unwrap())
    }

    #[test]
    fn a_confirmed_save_adds_only_its_exact_origin_to_existing_hints() {
        let old = destination("https://old.test").unwrap();
        let created = destination("https://new.test").unwrap();
        let first = add_exact(None, &KEY, &old).unwrap();
        let both = add_exact(Some(first), &KEY, &created).unwrap();
        assert!(lookup(&both, "https://old.test"));
        assert!(lookup(&both, "https://new.test"));
        assert!(!lookup(&both, "https://other.new.test"));
        assert!(!lookup(&both, "https://new.test:444"));
        assert!(add_exact(Some(both), &KEY, &created).is_none());
        assert!(add_exact(Some(vec![0]), &KEY, &created).is_none());
    }

    #[test]
    fn only_deduplicated_keyed_website_tags_survive() {
        let mut index = Index::default();
        index.extend(
            &KEY,
            &[
                site("https://a.example.org", Behavior::Anywhere),
                site("https://b.example.org", Behavior::Anywhere),
                site("https://sub.example.net:9443", Behavior::Exact),
                site("https://skip.example", Behavior::Never),
                site("http://insecure.example", Behavior::Anywhere),
            ],
        );
        let data = index.encode();
        assert_eq!(data.len(), FORMAT.len() + WIDTH * 2);
        assert!(!data.windows(7).any(|s| s == b"example"));
        assert!(lookup(&data, "https://other.example.org/path?query"));
        assert!(lookup(&data, "https://sub.example.net:9443"));
        assert!(!lookup(&data, "https://sub.example.net"));
        assert!(!lookup(&data, "https://skip.example"));
        assert!(!lookup(&data, "https://insecure.example"));
        assert!(!contains(
            &data,
            &[42; 32],
            &destination("https://a.example.org").unwrap()
        ));
        assert!(!lookup(&data[1..], "https://a.example.org"));
        assert!(!lookup(&data[..data.len() - 1], "https://a.example.org"));
    }

    #[test]
    fn a_complete_snapshot_replaces_old_sites_without_accumulating_history() {
        let build = |origin: &str| {
            let mut list = Index::default();
            list.extend(&KEY, &[site(origin, Behavior::Exact)]);
            list.encode()
        };
        let old = "https://first.example";
        let new = "https://new.example";
        assert!(lookup(&build(old), old));
        let current = build(new);
        assert!(!lookup(&current, old));
        assert!(lookup(&current, new));
        assert!(!lookup(&Index::default().encode(), new));
    }

    fn index(sites: &[Site]) -> Index {
        let mut list = Index::default();
        list.extend(&KEY, sites);
        list
    }
    fn shown(origin: &[&str], domain: &[&str]) -> Learned {
        let mut learned = Learned::default();
        origin.iter().for_each(|name| learned.add(false, name));
        domain.iter().for_each(|name| learned.add(true, name));
        learned
    }
    fn cached(bytes: &[u8], url: &str) -> Vec<String> {
        names(bytes, &KEY, &destination(url).unwrap())
    }

    #[test]
    fn names_stay_with_their_website_and_need_its_address_to_read() {
        let sites = [
            site("https://a.shared.example", Behavior::Anywhere),
            site("https://one.exact.example", Behavior::Exact),
            site("https://two.exact.example", Behavior::Exact),
        ];
        let plain = index(&sites).encode();
        let one = destination("https://one.exact.example").unwrap();
        let first = learn(
            &plain,
            &KEY,
            &one,
            &shown(&["exact-name", "second"], &["lost"]),
        )
        .unwrap();
        // Nothing on this domain may be used anywhere, so that name is dropped.
        assert_eq!(
            cached(&first, "https://one.exact.example/x"),
            ["exact-name", "second"]
        );
        assert!(cached(&first, "https://two.exact.example").is_empty());
        assert!(cached(&first, "https://exact.example").is_empty());
        assert!(lookup(&first, "https://two.exact.example"));

        let wide = destination("https://b.shared.example").unwrap();
        let both = learn(&first, &KEY, &wide, &shown(&["stray"], &["wide-name"])).unwrap();
        assert_eq!(cached(&both, "https://c.shared.example"), ["wide-name"]);
        assert_eq!(
            cached(&both, "https://one.exact.example"),
            ["exact-name", "second"]
        );
        for text in ["example", "exact-name", "second", "wide-name"] {
            assert!(!both.windows(text.len()).any(|part| part == text.as_bytes()));
        }
        assert!(names(&both, &[42; 32], &one).is_empty());
        assert!(cached(&both[..both.len() - 1], "https://one.exact.example").is_empty());
        assert!(!lookup(
            &both[..both.len() - 1],
            "https://one.exact.example"
        ));
        assert!(cached(&plain, "https://one.exact.example").is_empty());
    }

    #[test]
    fn a_later_look_replaces_names_and_a_refresh_drops_removed_websites() {
        let kept = site("https://kept.example", Behavior::Exact);
        let gone = site("https://gone.example", Behavior::Exact);
        let mut bytes = index(&[kept.clone(), gone.clone()]).encode_named(None);
        for (url, name) in [
            ("https://kept.example", "kept-name"),
            ("https://gone.example", "gone-name"),
        ] {
            let dest = destination(url).unwrap();
            bytes = learn(&bytes, &KEY, &dest, &shown(&[name, name], &[])).unwrap();
            assert!(learn(&bytes, &KEY, &dest, &shown(&[name], &[])).is_none());
        }
        let dest = destination("https://kept.example").unwrap();
        let renamed = learn(&bytes, &KEY, &dest, &shown(&["new-name"], &[])).unwrap();
        assert_eq!(cached(&renamed, "https://kept.example"), ["new-name"]);
        assert_eq!(cached(&renamed, "https://gone.example"), ["gone-name"]);

        let created = destination("https://created.example").unwrap();
        let added = add_exact(Some(renamed), &KEY, &created).unwrap();
        assert!(lookup(&added, "https://created.example"));
        assert_eq!(cached(&added, "https://kept.example"), ["new-name"]);

        let fresh = index(std::slice::from_ref(&kept)).encode_named(Some(&added));
        assert_eq!(cached(&fresh, "https://kept.example"), ["new-name"]);
        assert!(!lookup(&fresh, "https://gone.example"));
        assert!(!lookup(&fresh, "https://created.example"));
        // The website returns later without the names it once had.
        let back = index(&[kept, gone]).encode_named(Some(&fresh));
        assert!(cached(&back, "https://gone.example").is_empty());
        let empty = learn(&back, &KEY, &dest, &Learned::default()).unwrap();
        assert!(cached(&empty, "https://kept.example").is_empty());
        assert!(lookup(&empty, "https://kept.example"));
        assert!(learn(&empty, &KEY, &dest, &Learned::default()).is_none());
    }

    #[test]
    fn stored_names_are_bounded() {
        let mut learned = Learned::default();
        for name in ["", " ", "line\nbreak", &"x".repeat(NAME + 1)] {
            learned.add(false, name);
        }
        assert!(learned.origin.is_empty());
        (0..ROW_NAMES + 4).for_each(|n| learned.add(false, &format!("{n:0>255}")));
        assert_eq!(learned.origin.len(), ROW_NAMES);

        let url = |n: usize| format!("https://site{n}.example");
        let count = ROW_BYTES / (WIDTH + 2 + 28 + ROW_NAMES * (NAME + 1)) + 3;
        let sites = Vec::from_iter((0..count).map(|n| site(&url(n), Behavior::Exact)));
        let mut bytes = index(&sites).encode_named(None);
        let tags = bytes.len();
        for n in 0..count {
            let dest = destination(&url(n)).unwrap();
            bytes = learn(&bytes, &KEY, &dest, &learned).unwrap();
            assert!(bytes.len() <= tags + ROW_BYTES);
        }
        assert!(cached(&bytes, &url(0)).is_empty());
        assert_eq!(cached(&bytes, &url(count - 1)).len(), ROW_NAMES);
        assert!(lookup(&bytes, &url(0)));

        let mut many = [NAMED, &0u32.to_le_bytes()].concat();
        (0..=ROWS).for_each(|_| many.extend_from_slice(&[0; WIDTH + 2]));
        assert!(parse(&many).is_none());
        assert!(parse(&many[..many.len() - WIDTH - 2]).is_some());
    }
}
