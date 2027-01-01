//! The recorded pages in `crates/host/tests/corpus/pages`. This file defines
//! the format. `README.md` beside the pages describes it for other languages.
pub mod replay;
pub mod scrub;

use anyhow::{Context, Result, ensure};
use mellow_blocking::{Kind, Query};
use serde::{Deserialize, Serialize};
use std::path::Path;

pub const FORMAT: u32 = 1;

/// `requests.json` of one page.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Page {
    pub format: u32,
    /// Also the name of the folder.
    pub id: String,
    pub group: Group,
    /// Address of the top-level document.
    pub top: String,
    /// Day of the recording as `YYYY-MM-DD`. None for a page made by hand.
    pub recorded: Option<String>,
    /// In the order the browser sent them. The first one is the document.
    pub requests: Vec<Recorded>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Group {
    Dutch,
    International,
    /// Known to break when a blocker goes too far.
    Fragile,
    /// Made by hand. It does not count towards the 40 pages.
    Sample,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Recorded {
    #[serde(with = "kind_name")]
    pub kind: Kind,
    pub url: String,
    #[serde(default = "get", skip_serializing_if = "is_get")]
    pub method: String,
    /// The document that asked, if it is not the top-level page.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    /// Index of the request that redirected here.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub via: Option<usize>,
}

fn get() -> String {
    "GET".into()
}

fn is_get(method: &String) -> bool {
    method == "GET"
}

const KINDS: [(Kind, &str); 13] = [
    (Kind::Document, "document"),
    (Kind::Frame, "frame"),
    (Kind::Script, "script"),
    (Kind::Style, "style"),
    (Kind::Image, "image"),
    (Kind::Font, "font"),
    (Kind::Media, "media"),
    (Kind::Fetch, "fetch"),
    (Kind::Object, "object"),
    (Kind::Ping, "ping"),
    (Kind::Popup, "popup"),
    (Kind::WebSocket, "websocket"),
    (Kind::Other, "other"),
];

/// The name of a kind in lower case, as in `MobileFilters::check`.
pub fn kind_name(kind: Kind) -> &'static str {
    KINDS.iter().find(|(k, _)| *k == kind).unwrap().1
}

pub fn kind_from(name: &str) -> Option<Kind> {
    Some(KINDS.iter().find(|(_, n)| *n == name)?.0)
}

mod kind_name {
    use super::*;
    use serde::{Deserializer, Serializer, de::Error};

    pub fn serialize<S: Serializer>(kind: &Kind, out: S) -> Result<S::Ok, S::Error> {
        out.serialize_str(super::kind_name(*kind))
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(input: D) -> Result<Kind, D::Error> {
        let name = String::deserialize(input)?;
        kind_from(&name).ok_or_else(|| D::Error::custom(format!("unknown kind {name}")))
    }
}

impl Page {
    pub fn read(folder: &Path) -> Result<Self> {
        let file = folder.join("requests.json");
        let text = std::fs::read_to_string(&file).with_context(|| file.display().to_string())?;
        let page: Self = serde_json::from_str(&text).with_context(|| file.display().to_string())?;
        page.valid().with_context(|| file.display().to_string())?;
        ensure!(
            folder.file_name().and_then(|n| n.to_str()) == Some(&page.id),
            "the folder is not named {}",
            page.id
        );
        Ok(page)
    }

    /// Every page in the folder, in order of its id.
    pub fn read_all(pages: &Path) -> Result<Vec<Self>> {
        let mut folders = std::fs::read_dir(pages)
            .with_context(|| pages.display().to_string())?
            .map(|entry| Ok(entry?.path()))
            .collect::<Result<Vec<_>>>()?;
        folders.retain(|path| path.is_dir());
        folders.sort();
        folders.iter().map(|folder| Self::read(folder)).collect()
    }

    /// One request per line, so a diff shows what changed.
    pub fn to_json(&self) -> Result<String> {
        let mut head = self.clone();
        head.requests.clear();
        let head = serde_json::to_string_pretty(&head)?;
        let head = head
            .strip_suffix("[]\n}")
            .context("requests must be the last field")?
            .replace("\n  ", "\n ");
        let lines: Vec<_> = self
            .requests
            .iter()
            .map(|r| Ok(format!("  {}", serde_json::to_string(r)?)))
            .collect::<Result<_>>()?;
        Ok(format!("{head}[\n{}\n ]\n}}\n", lines.join(",\n")))
    }

    pub fn valid(&self) -> Result<()> {
        ensure!(self.format == FORMAT, "format {}", self.format);
        let id = |c: u8| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-';
        ensure!(!self.id.is_empty() && self.id.bytes().all(id), "bad id");
        let first = self.requests.first().context("no requests")?;
        ensure!(
            first.kind == Kind::Document && first.url == self.top,
            "the first request is not the page"
        );
        let mut hops = std::collections::BTreeSet::new();
        for (i, r) in self.requests.iter().enumerate() {
            let single = r.via.is_none_or(|via| hops.insert(via));
            ensure!(single, "two redirects from the same request at {i}");
            ensure!(i == 0 || r.kind != Kind::Document, "second document at {i}");
            ensure!(r.via.is_none_or(|v| v < i), "redirect from a later request");
            ensure!(
                !r.method.is_empty() && r.method.bytes().all(|c| c.is_ascii_uppercase()),
                "bad method at {i}"
            );
        }
        Ok(())
    }

    /// What the blocker is asked for each request. The document has no source.
    pub fn queries(&self) -> impl Iterator<Item = Query<'_>> {
        self.requests.iter().map(|r| Query {
            url: &r.url,
            source: match (&r.source, r.kind) {
                (Some(source), _) => source,
                (None, Kind::Document) => "",
                (None, _) => &self.top,
            },
            top: &self.top,
            kind: r.kind,
            method: &r.method,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pages() -> Vec<(std::path::PathBuf, Page)> {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../host/tests/corpus/pages");
        let all = Page::read_all(&root).unwrap();
        all.into_iter()
            .map(|p| (root.join(&p.id).join("requests.json"), p))
            .collect()
    }

    #[test]
    fn every_page_is_valid_and_written_in_the_canonical_form() {
        let pages = pages();
        assert!(!pages.is_empty());
        for (file, page) in pages {
            assert_eq!(
                std::fs::read_to_string(&file).unwrap(),
                page.to_json().unwrap()
            );
            scrub::clean(&page).unwrap();
            let html = std::fs::read_to_string(file.with_file_name("page.html")).unwrap();
            assert!(scrub::html_is_clean(&html), "{}", page.id);
        }
    }

    #[test]
    fn the_sample_covers_every_kind_and_query_rule() {
        let (_, page) = pages()
            .into_iter()
            .find(|(_, p)| p.id == "sample-news")
            .unwrap();
        for (kind, _) in KINDS {
            assert!(page.requests.iter().any(|r| r.kind == kind), "{kind:?}");
        }
        let queries: Vec<_> = page.queries().collect();
        assert_eq!((queries[0].source, queries[0].top), ("", page.top.as_str()));
        assert_eq!(queries[1].source, page.top);
        assert!(
            queries
                .iter()
                .any(|q| q.source != q.top && !q.source.is_empty())
        );
        assert!(queries.iter().any(|q| q.method == "POST"));
    }

    #[test]
    fn refuses_an_unknown_kind_or_field_and_a_redirect_loop() {
        let text = |request: &str| {
            format!(
                r#"{{"format":1,"id":"a","group":"sample","top":"https://a.example/","recorded":null,
                "requests":[{{"kind":"document","url":"https://a.example/"}},{request}]}}"#
            )
        };
        let read = |request: &str| serde_json::from_str::<Page>(&text(request));
        assert!(read(r#"{"kind":"beacon","url":"https://a.example/b"}"#).is_err());
        assert!(read(r#"{"kind":"image","url":"https://a.example/b","cookie":"x"}"#).is_err());
        let page = read(r#"{"kind":"image","url":"https://a.example/b","via":1}"#).unwrap();
        assert!(page.valid().is_err());
    }
}
