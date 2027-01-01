//! The shipped library must load in adblock as a whole. adblock drops an
//! entry it cannot use without a word.
use adblock::resources::{InMemoryResourceStorage, MimeType, Resource, ResourceType};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{collections::BTreeSet, fs, path::Path};

fn file(name: &str) -> Vec<u8> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../resources/ublock");
    fs::read(dir.join(name)).unwrap()
}

fn library() -> Vec<Resource> {
    serde_json::from_slice(&file("library.json")).unwrap()
}

fn names(entry: &Resource) -> impl Iterator<Item = &str> {
    std::iter::once(&entry.name)
        .chain(&entry.aliases)
        .map(String::as_str)
}

#[test]
fn the_library_is_the_pinned_one() {
    let pin: Value = serde_json::from_slice(&file("pin.json")).unwrap();
    let digest = hex::encode(Sha256::digest(file("library.json")));
    assert_eq!(pin["library_sha256"], digest);
    let commit = pin["commit"].as_str().unwrap();
    assert_eq!(commit.len(), 40);
    assert!(pin["archive"].as_str().unwrap().ends_with(commit));
    assert!(file("LICENSE.txt").starts_with(b"GNU GENERAL PUBLIC LICENSE"));
    assert!(!file("SOURCE.md").is_empty());
}

#[test]
fn adblock_accepts_every_resource() {
    let library = library();
    let all: BTreeSet<_> = library.iter().map(|entry| entry.name.clone()).collect();
    let mut storage = InMemoryResourceStorage::default();
    for entry in library {
        let name = entry.name.clone();
        assert_ne!(entry.kind, ResourceType::Mime(MimeType::Unknown), "{name}");
        assert!(
            entry.dependencies.iter().all(|one| all.contains(one)),
            "{name}"
        );
        storage
            .add_resource(entry)
            .unwrap_or_else(|e| panic!("{name}: {e}"));
    }
}

#[test]
fn every_trusted_scriptlet_needs_permission() {
    let mut open = Vec::new();
    for entry in library() {
        let bits = entry.permission.to_bits();
        assert!(bits <= 1);
        if bits == 0 && names(&entry).any(|name| name.starts_with("trusted-")) {
            open.push(entry.name);
        }
    }
    assert!(open.is_empty(), "any list may use {open:?}");
}

/// What upstream marks itself, apart from the `trusted-` names.
#[test]
fn upstreams_other_marks_are_kept() {
    let marked: BTreeSet<_> = library()
        .into_iter()
        .filter(|entry| entry.permission.to_bits() == 1)
        .map(|entry| entry.name)
        .filter(|name| !name.starts_with("trusted-"))
        .collect();
    let want = ["google-ima-dai.js", "prevent-clipboard-write.js"];
    assert_eq!(marked, want.map(String::from).into());
}
