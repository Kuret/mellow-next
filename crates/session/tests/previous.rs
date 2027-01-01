//! An earlier build that opens a profile with blocker settings must leave
//! it alone. Run `crates/session/tests/previous/test.sh`.
use mellow_session::Session;
use std::{collections::BTreeMap, fs, path::Path, path::PathBuf, process::Command};

const PASSWORD: &str = "synthetic earlier build phrase";

fn files(dir: &Path, found: &mut BTreeMap<PathBuf, Vec<u8>>) {
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            files(&path, found);
        } else {
            let bytes = fs::read(&path).unwrap();
            found.insert(path, bytes);
        }
    }
}

fn snapshot(dir: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    let mut found = BTreeMap::new();
    files(dir, &mut found);
    found
}

fn earlier(args: &[&str]) -> String {
    let client = std::env::var_os("MELLOW_PREVIOUS_CLIENT").expect("Use test.sh");
    let output = Command::new(client)
        .arg("open")
        .args(args)
        .output()
        .unwrap();
    String::from_utf8(output.stdout).unwrap().trim().into()
}

#[test]
#[ignore = "Requires an earlier build. Run crates/session/tests/previous/test.sh."]
fn an_earlier_build_refuses_saved_settings_and_changes_no_file() {
    // With and without a checkpoint that already covers the edits.
    for checkpoint in [true, false] {
        let home = tempfile::tempdir().unwrap();
        let dir = home.path();
        let path = dir.to_str().unwrap();
        let session = Session::from_path(dir, None).unwrap();
        session
            .open_url(String::new(), "https://tab.test/".into())
            .unwrap();
        session.checkpoint().unwrap();
        drop(session);
        // Nothing to protect yet, so going back is still possible.
        assert_eq!(earlier(&[path]), "opened");

        let session = Session::from_path(dir, None).unwrap();
        session.set_filtering(false).unwrap();
        let site = "https://shop.example.nl/".to_owned();
        session
            .set_site_filtering(String::new(), site, false, Some(false))
            .unwrap();
        if checkpoint {
            session.checkpoint().unwrap();
        }
        let expected = session.filter_overlay("").unwrap();
        drop(session);
        let before = snapshot(dir);
        for _ in 0..2 {
            let answer = earlier(&[path]);
            assert!(answer.starts_with("refused"), "{answer}");
            assert!(snapshot(dir) == before, "A file changed.");
        }
        let session = Session::from_path(dir, None).unwrap();
        assert_eq!(session.filter_overlay("").unwrap(), expected);
        assert_eq!(session.sidebar().rows.len(), 1);
    }
}

#[test]
#[ignore = "Requires an earlier build. Run crates/session/tests/previous/test.sh."]
fn an_earlier_build_refuses_a_protected_space_with_its_own_settings() {
    let home = tempfile::tempdir().unwrap();
    let dir = home.path();
    let session = Session::from_path(dir, None).unwrap();
    let space = session
        .create_protected(session.begin_protected().unwrap(), PASSWORD.into())
        .unwrap();
    space.set_rules_trusted(String::new(), true).unwrap();
    space.checkpoint().unwrap();
    let id = space.partition_id().unwrap();
    drop((space, session));
    let own = |all: BTreeMap<PathBuf, Vec<u8>>| -> BTreeMap<_, _> {
        all.into_iter()
            .filter(|(path, _)| path.components().any(|part| part.as_os_str() == "spaces"))
            .collect()
    };
    let before = own(snapshot(dir));
    assert!(!before.is_empty());
    let answer = earlier(&[dir.to_str().unwrap(), &id, PASSWORD]);
    assert!(answer.starts_with("refused Space"), "{answer}");
    assert!(own(snapshot(dir)) == before, "A file changed.");
    let session = Session::from_path(dir, None).unwrap();
    let ticket = session.begin_protected().unwrap();
    let space = session.open_protected(ticket, id, PASSWORD.into()).unwrap();
    assert!(space.filter_settings(String::new()).unwrap().rules_trusted);
}
