//! The shipped lists, the real compiler and its separate process together.
//! This file has its own `main`, because the program starts itself again.
use mellow_blocking::{Base, Flavor, Target};
use mellow_filters::{Manager, catalog, shipped};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{fs, io::Read, process::ExitCode, time::Instant};

fn main() -> ExitCode {
    if let Some(code) = mellow_filters::worker() {
        return code;
    }
    the_manifest_is_complete();
    the_shipped_lists_compile_in_their_own_process();
    println!("test result: ok");
    ExitCode::SUCCESS
}

fn the_manifest_is_complete() {
    let dir = shipped().unwrap().lists;
    let seed: Value = serde_json::from_slice(&fs::read(dir.join("seed.json")).unwrap()).unwrap();
    let lists = seed["lists"].as_object().unwrap();
    let mut wanted: Vec<_> = catalog().iter().filter(|entry| entry.seed).collect();
    wanted.sort_by(|a, b| a.id.cmp(&b.id));
    assert!(wanted.iter().map(|entry| &entry.id).eq(lists.keys()));
    let notice = fs::read_to_string(dir.join("NOTICE.md")).unwrap();
    for entry in wanted {
        let list = &lists[&entry.id];
        assert_eq!(list["url"], entry.url);
        let name = format!("{}.txt.gz", entry.id);
        assert!(notice.contains(&format!("`{name}`")));
        let mut text = Vec::new();
        let file = fs::File::open(dir.join(name)).unwrap();
        flate2::read::GzDecoder::new(file)
            .read_to_end(&mut text)
            .unwrap();
        assert_eq!(list["bytes"], text.len());
        assert_eq!(list["sha256"], hex::encode(Sha256::digest(&text)));
        assert!(list["rules"].as_u64().unwrap() > 300);
    }
    for licence in ["GPL-3.0.txt", "CC-BY-SA-3.0.txt"] {
        assert!(fs::metadata(dir.join(licence)).unwrap().len() > 10_000);
    }
}

fn the_shipped_lists_compile_in_their_own_process() {
    let data = tempfile::tempdir().unwrap();
    let manager = Manager::open(data.path(), &shipped().unwrap().lists).unwrap();
    for flavor in [Flavor::Chromium, Flavor::Gecko] {
        let target = Target {
            flavor,
            mobile: false,
        };
        let start = Instant::now();
        let ready = manager.current(target).unwrap();
        let bytes = fs::read(&ready.path).unwrap();
        println!("{flavor:?}: {} bytes in {:?}", bytes.len(), start.elapsed());
        assert!(
            bytes.len() > 4_000_000,
            "the shipped lists are missing from it"
        );
        let sha256 = hex::decode(&ready.sha256).unwrap().try_into().unwrap();
        assert!(Base::open(bytes, sha256).is_ok());
    }
    // No compile on a thread of this process, and nothing left behind.
    let state = fs::read_to_string(data.path().join("blocking/state.json")).unwrap();
    assert!(!state.contains("took too long"));
}
