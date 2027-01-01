//! Maintenance of the filter lists. Uses the network; no test runs it.
//!
//!   cargo run -p mellow-filters --features tools --example lists -- check [ID...]
//!   cargo run -p mellow-filters --features tools --example lists -- seed resources/lists
use mellow_filters::{catalog, tools};
use std::{path::Path, process::ExitCode};

#[tokio::main]
async fn main() -> anyhow::Result<ExitCode> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    let args: Vec<_> = args.iter().map(String::as_str).collect();
    match args.as_slice() {
        ["seed", dir] => tools::build_seed(Path::new(dir)).await?,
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
        _ => anyhow::bail!("Use: lists check [ID...] or lists seed DIR"),
    }
    Ok(ExitCode::SUCCESS)
}
