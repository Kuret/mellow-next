//! The recorded pages in a real engine, against the core's own answers. Run it
//! inside `tools/replay.sh`, where every recorded host is this machine.
use crate::engines::{Engine, Rules};
use anyhow::{Context, Result, ensure};
use mellow_probe::corpus::{
    Page,
    replay::{Expectations, compare, core, default_lists, observed, sources},
};
use mellow_surface::Overlay;
use std::{
    env, fs,
    io::{Read, Write},
    net::TcpStream,
    path::Path,
    thread,
    time::{Duration, Instant},
};

const LIMIT: Duration = Duration::from_secs(40);

fn get(server: &str, path: &str) -> Result<String> {
    let address = server.trim_start_matches("http://");
    let mut stream = TcpStream::connect(address)?;
    write!(
        stream,
        "GET {path} HTTP/1.0\r\nHost: {address}\r\nConnection: close\r\n\r\n"
    )?;
    let mut answer = String::new();
    stream.read_to_string(&mut answer)?;
    let (_, body) = answer.split_once("\r\n\r\n").context("no answer")?;
    Ok(body.to_owned())
}

/// `PAGES=nos,nu` runs only those, without looking for unused expectations.
pub fn recorded_pages(engine: &dyn Engine) -> Result<()> {
    let server = env::var("CORPUS_CONTROL").context("Run this inside tools/replay.sh.")?;
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let corpus = root.join("crates/host/tests/corpus");
    let only = env::var("PAGES").ok();
    let policy = core(&root, engine.name())?;
    let lists = default_lists(&root.join("resources/lists"))?;
    let sources = sources(&lists);
    let rules = Rules {
        sources: &sources,
        overlay: Overlay {
            enabled: env::var_os("CORPUS_OFF").is_none(),
            ..Overlay::default()
        },
    };
    let known = corpus
        .join("expectations")
        .join(format!("{}.txt", engine.name()));
    let mut expectations = Expectations::parse(&fs::read_to_string(&known)?)?;
    let mut problems = Vec::new();
    let mut running = None;
    for page in Page::read_all(&corpus.join("pages"))? {
        let wanted = |names: &str| names.split(',').any(|name| name == page.id);
        if !only.as_deref().is_none_or(wanted) {
            continue;
        }
        let start = Instant::now();
        // One helper for all pages. Only its first start compiles the lists.
        let page_host = match &mut running {
            None => running.insert(engine.open(&rules, &page.top)?),
            Some(running) => {
                running.next(&page.top)?;
                running
            }
        };
        let result = loop {
            let host = page_host.host();
            drop((host.take_frame(), host.events()));
            let text = get(&server, &format!("/result/{}", page.id))?;
            let result = observed(&text);
            if result.is_ok() {
                break result?;
            }
            ensure!(host.error().is_none(), "{}: {:?}", page.id, host.error());
            ensure!(
                start.elapsed() < LIMIT,
                "{} never finished: {}",
                page.id,
                &text[text.find("\"waiting\"").unwrap_or_default()..]
            );
            thread::sleep(Duration::from_millis(50));
        };
        let found = compare(&*policy, &page, &result, &mut expectations);
        eprintln!(
            "{}: {} differences, {:?}",
            page.id,
            found.len(),
            start.elapsed()
        );
        problems.extend(found);
    }
    if only.is_none() {
        for line in expectations.unused() {
            problems.push(format!("line {line} of {} is unused", known.display()));
        }
    }
    ensure!(problems.is_empty(), "\n{}", problems.join("\n"));
    Ok(())
}
