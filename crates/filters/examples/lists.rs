//! Maintenance of the filter lists. Uses the network; no test runs it.
//!
//!   cargo run -p mellow-filters --features tools --example lists -- check [ID...]
//!   cargo run -p mellow-filters --features tools --example lists -- seed resources/lists
//!   cargo run --release -p mellow-filters --features tools --example lists -- measure DIR
//!
//! `measure` downloads the default lists into an empty DIR, as a new device
//! does, and compiles them for every engine.
use mellow_blocking::{Flavor, Target};
use mellow_filters::{Manager, Selection, catalog, shipped, tools};
use std::{
    path::Path,
    process::ExitCode,
    time::{Duration, Instant},
};

fn main() -> ExitCode {
    if let Some(code) = mellow_filters::worker() {
        return code;
    }
    let runtime = tokio::runtime::Runtime::new().unwrap();
    runtime.block_on(run()).unwrap_or_else(|error| {
        eprintln!("{error:#}");
        ExitCode::FAILURE
    })
}

fn measure(dir: &Path) -> anyhow::Result<()> {
    let manager = Manager::open(dir, &shipped()?.lists)?;
    let on = catalog().iter().filter(|entry| entry.on);
    let on: Vec<_> = on.map(|entry| entry.id.clone()).collect();
    manager.select(Selection {
        lists: on.clone(),
        sources: Vec::new(),
    });
    let start = Instant::now();
    manager.update(true);
    let done = || {
        let status = manager.status();
        let mut lists = status.iter().filter(|list| on.contains(&list.id));
        lists.all(|list| !list.updating && (list.updated.is_some() || list.error.is_some()))
    };
    while !done() {
        anyhow::ensure!(start.elapsed() < Duration::from_secs(300), "Too slow.");
        std::thread::sleep(Duration::from_millis(20));
    }
    println!("downloads\t{:?}", start.elapsed());
    for list in manager.status().iter().filter(|list| on.contains(&list.id)) {
        println!("{}\t{} rules\t{:?}", list.id, list.rules, list.error);
    }
    let size = |dir: &Path, name: &str| std::fs::metadata(dir.join(name)).map(|file| file.len());
    for flavor in [
        Flavor::Chromium,
        Flavor::Gecko,
        Flavor::WebKit,
        Flavor::Ladybird,
    ] {
        let target = Target {
            flavor,
            mobile: false,
        };
        let start = Instant::now();
        let ready = manager.current(target)?;
        let bytes = std::fs::metadata(&ready.path)?.len();
        println!("{flavor:?}\t{bytes} bytes\t{:?}", start.elapsed());
        let start = Instant::now();
        manager.current(target)?;
        println!("{flavor:?} again\t{:?}", start.elapsed());
        let start = Instant::now();
        match flavor {
            Flavor::WebKit => {
                let (ready, _guard) = manager.webkit(target, "")?;
                let names = ready.lists.iter().map(|name| format!("{name}.json"));
                let sizes: Result<Vec<_>, _> = names.map(|name| size(&ready.dir, &name)).collect();
                println!("WebKit lists\t{:?} bytes\t{:?}", sizes?, start.elapsed());
            }
            Flavor::Ladybird => {
                let (ready, _guard) = manager.ladybird(target)?;
                let bytes = std::fs::metadata(&ready.path)?.len();
                println!("Ladybird text\t{bytes} bytes\t{:?}", start.elapsed());
            }
            _ => {}
        }
    }
    Ok(())
}

async fn run() -> anyhow::Result<ExitCode> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    let args: Vec<_> = args.iter().map(String::as_str).collect();
    match args.as_slice() {
        ["seed", dir] => tools::build_seed(Path::new(dir)).await?,
        ["measure", dir] => measure(Path::new(dir))?,
        ["check", ids @ ..] => {
            let mut failed = false;
            for entry in catalog() {
                if !ids.is_empty() && !ids.contains(&entry.id.as_str()) {
                    continue;
                }
                match tools::check(entry).await {
                    Ok(found) => {
                        let s = &found.summary;
                        println!(
                            "ok\t{}\t{} files\t{} bytes\t{} lines\tnetwork {}\tcosmetic {}\t\
                             scriptlets {}\ttrust {}\tunsupported {}\t{:?} h\t{}",
                            entry.id,
                            found.files,
                            found.bytes,
                            found.lines,
                            s.network,
                            s.cosmetic,
                            s.scriptlets,
                            s.needs_trust,
                            s.unsupported,
                            found.hours,
                            found.licence.unwrap_or_default(),
                        );
                    }
                    Err(error) => {
                        failed = true;
                        println!("FAILED\t{}\t{error:#}", entry.id);
                    }
                }
            }
            if failed {
                return Ok(ExitCode::FAILURE);
            }
        }
        _ => anyhow::bail!("Use: lists check [ID...], lists seed DIR or lists measure DIR"),
    }
    Ok(ExitCode::SUCCESS)
}
