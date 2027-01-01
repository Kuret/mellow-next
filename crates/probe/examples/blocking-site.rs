//! The fixture site as a process, for adapters whose tests are not in Rust.
//!
//! Arguments: `[--loopback] [page port] [frame port]`. The first line of output
//! has the address. Everything else is at `/suite.json`, `/rules/`, `/open/`
//! and `/visit/`. Each line of input asks the stand-in policy one question.
use anyhow::{Context, Result};
use mellow_blocking::{Query, Verdict};
use mellow_probe::{
    blocking::{Decide, Names, Role, Site, StandIn},
    corpus::kind_from,
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::io::BufRead;

#[derive(Deserialize)]
struct Line {
    /// Use the second rules, and switch the site off.
    updated: bool,
    off: bool,
    ask: Ask,
}

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
enum Ask {
    Check {
        url: String,
        source: String,
        top: String,
        kind: String,
        method: String,
    },
    Document {
        url: String,
        top: String,
        classes: Vec<String>,
        ids: Vec<String>,
    },
}

fn main() -> Result<()> {
    let mut names = Names::Localhost;
    let mut ports = Vec::new();
    for argument in std::env::args().skip(1) {
        match argument.as_str() {
            "--loopback" => names = Names::Loopback,
            port => ports.push(port.parse().context("a port")?),
        }
    }
    ports.resize(2, 0);
    let site = Site::start_at(names, [ports[0], ports[1]])?;
    println!(
        "{}",
        json!({ "origin": site.origin(Role::Page), "ports": site.ports() })
    );
    for line in std::io::stdin().lock().lines() {
        let line: Line = serde_json::from_str(&line?)?;
        let policy = StandIn::new(names, line.updated, line.off);
        let answer = match line.ask {
            Ask::Check {
                url,
                source,
                top,
                kind,
                method,
            } => verdict(policy.check(&Query {
                url: &url,
                source: &source,
                top: &top,
                kind: kind_from(&kind).context("kind")?,
                method: &method,
            })),
            Ask::Document {
                url,
                top,
                classes,
                ids,
            } => {
                let document = policy.document(&url, &top);
                let classes: Vec<_> = classes.iter().map(String::as_str).collect();
                let ids: Vec<_> = ids.iter().map(String::as_str).collect();
                json!({
                    "css": document.css,
                    "scriptlets": document.scriptlets,
                    "csp": document.csp,
                    "selectors": policy.selectors(&document, &classes, &ids),
                })
            }
        };
        println!("{answer}");
    }
    Ok(())
}

fn verdict(verdict: Verdict) -> Value {
    match verdict {
        Verdict::Allow => json!({ "allow": true }),
        Verdict::Block => json!({ "block": true }),
        Verdict::Stop => json!({ "stop": true }),
        Verdict::Rewrite(url) => json!({ "rewrite": url }),
        Verdict::Replace { mime, body } => json!({ "replace": { "mime": mime, "body": body } }),
    }
}
