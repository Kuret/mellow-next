//! Scrub one recording from standard input and store it as a page.
//!
//! Argument: the folder with the pages. The recorder starts this itself, so an
//! unscrubbed recording is never written to disk.
use anyhow::{Context, Result, ensure};
use mellow_probe::corpus::scrub;
use std::{collections::BTreeSet, fs, path::PathBuf};

fn main() -> Result<()> {
    let pages = PathBuf::from(std::env::args().nth(1).context("the folder with pages")?);
    let raw: scrub::Raw = serde_json::from_reader(std::io::stdin().lock())?;
    let (page, html) = scrub::page(&raw)?;
    ensure!(scrub::html_is_clean(&html), "the page is not clean");
    let folder = pages.join(&page.id);
    fs::create_dir_all(&folder)?;
    fs::write(folder.join("requests.json"), page.to_json()?)?;
    fs::write(folder.join("page.html"), &html)?;
    let site = |url: &str| url.split('/').nth(2).unwrap_or_default().to_owned();
    let hosts: BTreeSet<_> = page.requests.iter().map(|r| site(&r.url)).collect();
    println!(
        "{}: {} of {} requests, {} hosts, {} elements",
        page.id,
        page.requests.len(),
        raw.requests.len(),
        hosts.len(),
        html.lines().count() / 2
    );
    Ok(())
}
