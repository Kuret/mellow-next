//! For the maintainers of the catalogue and the shipped lists. Not part of
//! the browser: see `examples/lists.rs`.
use crate::{
    Entry, catalog,
    fetch::{self, Document, Fetched, Fetcher, Origin, Parts},
    store::{self, Seed, Shipped, digest},
    text, worker,
};
use anyhow::{Context, Result, anyhow, bail, ensure};
use mellow_blocking::Summary;
use std::{
    path::Path,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

/// What one address answered.
#[derive(Debug)]
pub struct Check {
    pub files: usize,
    pub bytes: usize,
    pub lines: usize,
    pub summary: Summary,
    pub title: Option<String>,
    /// The list's own `Expires`, within our limits.
    pub hours: Option<u32>,
    pub licence: Option<String>,
}

async fn fetch(entry: &Entry) -> Result<Document> {
    let url = fetch::address(&entry.url).map_err(|e| anyhow!("{e:?}"))?;
    let fetcher = Fetcher::default();
    let nothing = Parts::new();
    let list = fetcher.list(&url, Origin::Catalog, &nothing);
    let found = tokio::time::timeout(Duration::from_secs(300), list).await?;
    match found.map_err(|e| anyhow!("{e:?}"))? {
        Fetched::New(document) => Ok(document),
        Fetched::Unchanged => bail!("No answer."),
    }
}

/// The same checks as a download in the browser.
fn inspect(entry: &Entry, document: &Document) -> Result<Check> {
    let all = &document.text;
    let summary = mellow_blocking::inspect(all, worker::trust(entry.trusted));
    let usable = summary.network + summary.cosmetic + summary.scriptlets;
    let lines = text::rules(all).count();
    ensure!(
        usable > 0 && usable as usize * 2 >= lines,
        "Not a list: {usable} of {lines}"
    );
    let field = |name| text::field(all, name).map(|value| text::line(value, 200));
    Ok(Check {
        files: document.parts.len(),
        bytes: all.len(),
        lines,
        summary,
        title: field("Title"),
        hours: text::expires(all),
        licence: field("License").or_else(|| field("Licence")),
    })
}

pub async fn check(entry: &Entry) -> Result<Check> {
    inspect(entry, &fetch(entry).await?)
}

/// Download the lists that ship with the app into `dir`.
pub async fn build_seed(dir: &Path) -> Result<()> {
    let mut seed = Seed::default();
    for entry in catalog().iter().filter(|entry| entry.seed) {
        let document = fetch(entry).await.context(entry.id.clone())?;
        let check = inspect(entry, &document).context(entry.id.clone())?;
        let bytes = document.text.as_bytes();
        let file = store::pack(dir, bytes)?;
        let path = dir.join(format!("{}.txt.gz", entry.id));
        store::publish(file, &path)?;
        // Everybody may read what a package contains.
        #[cfg(unix)]
        std::fs::set_permissions(&path, std::os::unix::fs::PermissionsExt::from_mode(0o644))?;
        let now = SystemTime::now().duration_since(UNIX_EPOCH)?;
        let parts = document.parts.iter();
        let shipped = Shipped {
            url: entry.url.clone(),
            fetched: now.as_secs() as i64,
            sha256: digest(bytes),
            bytes: bytes.len() as u64,
            rules: check.summary.network + check.summary.cosmetic + check.summary.scriptlets,
            files: parts
                .map(|(url, part)| (url.clone(), digest(part.text.as_bytes())))
                .collect(),
        };
        seed.lists.insert(entry.id.clone(), shipped);
        println!("{} {}", entry.id, check.bytes);
    }
    let text = serde_json::to_string_pretty(&seed)? + "\n";
    std::fs::write(dir.join("seed.json"), text)?;
    Ok(())
}
