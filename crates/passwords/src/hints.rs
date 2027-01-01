//! An advisory, device-local membership test for the key menu. Session seals
//! the bytes and scopes the key to one account and one Space. Even a valid
//! hit carries no authority to read a credential or select an item.
use crate::{
    connector::{Behavior, Destination, Site},
    policy::destination,
};
use hmac::{Hmac, KeyInit, Mac};
use sha2::Sha256;
use std::collections::BTreeSet;

const FORMAT: &[u8] = b"MWH1";
const WIDTH: usize = 32;
const MAX: usize = 100_000;

fn tag(key: &[u8; 32], kind: u8, value: &str) -> [u8; WIDTH] {
    let mut mac = Hmac::<Sha256>::new_from_slice(key).expect("fixed-length key");
    mac.update(b"mellow/website-hints/v1");
    mac.update(&[kind]);
    mac.update(value.as_bytes());
    mac.finalize().into_bytes().into()
}

#[derive(Default)]
pub(crate) struct Index(BTreeSet<[u8; WIDTH]>);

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
        let mut bytes = Vec::with_capacity(FORMAT.len() + self.0.len() * WIDTH);
        bytes.extend_from_slice(FORMAT);
        for hash in self.0 {
            bytes.extend_from_slice(&hash);
        }
        bytes
    }
}

pub(crate) fn add_exact(
    prior: Option<Vec<u8>>,
    key: &[u8; 32],
    site: &Destination,
) -> Option<Vec<u8>> {
    let mut bytes = prior.unwrap_or_else(|| FORMAT.to_vec());
    let (tags, rest) = bytes.strip_prefix(FORMAT)?.as_chunks::<WIDTH>();
    if !rest.is_empty() || tags.len() >= MAX || !tags.is_sorted() {
        return None;
    }
    let label = tag(key, b'o', &site.origin);
    let at = tags.binary_search(&label).err()?;
    let offset = FORMAT.len() + at * WIDTH;
    bytes.splice(offset..offset, label);
    Some(bytes)
}

pub(crate) fn contains(bytes: &[u8], key: &[u8; 32], dest: &Destination) -> bool {
    let Some(raw) = bytes.strip_prefix(FORMAT) else {
        return false;
    };
    let (tags, rest) = raw.as_chunks::<WIDTH>();
    if !rest.is_empty() || tags.len() > MAX {
        return false;
    }
    tags.binary_search(&tag(key, b'o', &dest.origin)).is_ok()
        || dest
            .domain
            .as_deref()
            .is_some_and(|d| tags.binary_search(&tag(key, b'd', d)).is_ok())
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
}
