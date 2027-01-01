//! What the core answers for every recorded page, without any engine.
//!
//! The answers are stored beside each page. After an intended change, or when
//! the shipped lists are replaced, write them again and read the difference:
//! `CORPUS_UPDATE=1 cargo test -p mellow-probe --test core_replay`
use anyhow::{Context, Result};
use mellow_probe::{
    blocking::core::{
        Base, Flavor, Kind, Library, Overlay, Policy, Query, Target, Verdict, compile,
    },
    budget,
    corpus::{Group, Page, replay},
};
use std::{fs, path::PathBuf, sync::Arc};

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn corpus() -> PathBuf {
    root().join("crates/host/tests/corpus")
}

fn policy(flavor: Flavor, lists: &[replay::List], on: bool) -> Result<Arc<Policy>> {
    let target = Target {
        flavor,
        mobile: false,
    };
    let compiled = compile(target, &replay::sources(lists))?;
    let base = Base::open(compiled.bytes, compiled.sha256)?;
    let library = Library::open(&fs::read(root().join("resources/ublock/library.json"))?)?;
    let overlay = Overlay {
        enabled: on,
        ..Overlay::default()
    };
    Ok(Policy::new(base, library, &overlay)?)
}

#[test]
fn the_core_gives_the_stored_answers() -> Result<()> {
    let lists = replay::default_lists(&root().join("resources/lists"))?;
    // Gecko can do the most, so its rules show every kind of answer.
    let policy = policy(Flavor::Gecko, &lists, true)?;
    let update = std::env::var_os("CORPUS_UPDATE").is_some();
    let mut wrong = Vec::new();
    let mut check = |file: PathBuf, text: String| -> Result<()> {
        if update {
            return fs::write(&file, text).with_context(|| file.display().to_string());
        }
        let stored = fs::read_to_string(&file).unwrap_or_default();
        for (sign, from, other) in [('-', &stored, &text), ('+', &text, &stored)] {
            for line in from.lines().filter(|l| !other.lines().any(|o| o == *l)) {
                wrong.push(format!("{sign} {} {line}", file.display()));
            }
        }
        Ok(())
    };
    check(corpus().join("lists.txt"), replay::fingerprint(&lists))?;
    for page in Page::read_all(&corpus().join("pages"))? {
        // The replay's own script and reports, from every document.
        for frame in page
            .queries()
            .filter(|q| q.kind == Kind::Frame || q.source.is_empty())
        {
            for (kind, path) in [(Kind::Script, "script"), (Kind::Fetch, "seen")] {
                let url = format!("https://corpus.test/__corpus/{path}?page={}&i=1", page.id);
                let own = Query {
                    url: &url,
                    source: frame.url,
                    kind,
                    ..frame
                };
                anyhow::ensure!(policy.check(&own) == Verdict::Allow, "{own:?} is blocked");
            }
        }
        let file = corpus().join("pages").join(&page.id).join("verdicts.txt");
        check(file, replay::verdicts(&*policy, &page))?;
    }
    wrong.truncate(40);
    anyhow::ensure!(
        wrong.is_empty(),
        "the answers changed\n{}",
        wrong.join("\n")
    );
    Ok(())
}

#[test]
fn a_switched_off_blocker_allows_every_recorded_request() -> Result<()> {
    // One small list is enough, since none may be used.
    let mut lists = replay::default_lists(&root().join("resources/lists"))?;
    lists.retain(|list| list.id == "ubo-quick");
    let policy = policy(Flavor::Chromium, &lists, false)?;
    for page in Page::read_all(&corpus().join("pages"))? {
        assert_eq!(replay::verdicts(&*policy, &page), "", "{}", page.id);
    }
    Ok(())
}

#[test]
#[ignore = "only means something with --release"]
fn a_request_check_stays_within_its_budget() -> Result<()> {
    let lists = replay::default_lists(&root().join("resources/lists"))?;
    let policy = policy(Flavor::Chromium, &lists, true)?;
    let pages = Page::read_all(&corpus().join("pages"))?;
    let mut samples = budget::Samples::default();
    // The first round warms the caches, as the first page in an app does.
    for round in 0..5 {
        for query in pages.iter().flat_map(Page::queries) {
            let start = std::time::Instant::now();
            std::hint::black_box(policy.check(&query));
            if round > 0 {
                samples.add(start.elapsed());
            }
        }
    }
    budget::CHECK_MEDIAN.check(&samples)?;
    budget::CHECK_SLOW.check(&samples)
}

#[test]
fn every_page_is_one_of_the_forty_sites() -> Result<()> {
    #[derive(serde::Deserialize)]
    struct Site {
        id: String,
        group: Group,
        url: String,
        why: String,
    }
    let sites: Vec<Site> = serde_json::from_slice(&fs::read(corpus().join("sites.json"))?)?;
    for (group, count) in [
        (Group::Dutch, 15),
        (Group::International, 15),
        (Group::Fragile, 10),
    ] {
        assert_eq!(sites.iter().filter(|s| s.group == group).count(), count);
    }
    assert!(
        sites
            .iter()
            .all(|s| !s.why.is_empty() && s.url.starts_with("https://"))
    );
    for page in Page::read_all(&corpus().join("pages"))? {
        if page.group != Group::Sample {
            let site = sites.iter().find(|s| s.id == page.id);
            let site = site.with_context(|| format!("{} is not in sites.json", page.id))?;
            assert_eq!(site.group, page.group, "{}", page.id);
        }
    }
    Ok(())
}
