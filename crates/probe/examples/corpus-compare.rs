//! Compare the results of a replay with the core, for engines whose tests are
//! not in Rust and for the reference run.
//!
//! Arguments: the engine (chromium, gecko, webkit, webview or ladybird), the
//! folder with one result per page, and optionally a file with expectations.
use anyhow::{Context, Result, ensure};
use mellow_probe::corpus::{
    Page,
    replay::{Expectations, compare, core, observed},
};
use std::{fs, path::Path};

fn main() -> Result<()> {
    let arguments: Vec<_> = std::env::args().skip(1).collect();
    let [engine, results, rest @ ..] = &arguments[..] else {
        anyhow::bail!("give an engine and a folder");
    };
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let policy = core(&root, engine)?;
    let mut expectations = match rest {
        [file, ..] => Expectations::parse(&fs::read_to_string(file)?)?,
        [] => Expectations::default(),
    };
    let mut problems = Vec::new();
    let mut pages = 0;
    for page in Page::read_all(&root.join("crates/host/tests/corpus/pages"))? {
        let file = Path::new(results).join(format!("{}.json", page.id));
        let text = fs::read_to_string(&file).with_context(|| file.display().to_string())?;
        problems.extend(compare(
            &*policy,
            &page,
            &observed(&text)?,
            &mut expectations,
        ));
        pages += 1;
    }
    for line in expectations.unused() {
        problems.push(format!(
            "line {line} of the expectations is no longer needed"
        ));
    }
    println!("{pages} pages, {} differences", problems.len());
    ensure!(problems.is_empty(), "\n{}", problems.join("\n"));
    Ok(())
}
