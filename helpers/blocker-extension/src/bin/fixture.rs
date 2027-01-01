//! Compile test lists from stdin. With a library path and a file of recorded
//! queries, also print one native answer per line to stderr for the parity run.
use mellow_blocking::{Base, Flavor, Library, Overlay, Policy, Source, Target, Trust, compile};
use std::{
    env, fs,
    io::{self, Write},
};
fn main() {
    let mut args = env::args().skip(1).peekable();
    let mut sources = Vec::new();
    let lists;
    let input;
    if args.peek().is_some_and(|s| s == "--defaults") {
        args.next();
        let dir = std::path::PathBuf::from(args.next().unwrap());
        lists = [
            "ubo-ads",
            "ubo-badware",
            "ubo-privacy",
            "ubo-unbreak",
            "ubo-quick",
            "easylist",
            "easyprivacy",
            "adguard-dutch",
            "urlhaus",
            "peter-lowe",
        ]
        .into_iter()
        .filter(|id| {
            !matches!(*id, "urlhaus" | "peter-lowe") || dir.join(format!("{id}.txt")).exists()
        })
        .map(|id| {
            (
                id,
                fs::read_to_string(dir.join(format!("{id}.txt"))).unwrap(),
            )
        })
        .collect::<Vec<_>>();
        for (id, text) in &lists {
            sources.push(Source {
                id,
                text,
                trust: if id.starts_with("ubo-") {
                    Trust::Trusted
                } else {
                    Trust::Standard
                },
                stop: matches!(*id, "ubo-badware" | "urlhaus"),
            });
        }
    } else {
        input = io::read_to_string(io::stdin()).unwrap();
        sources.push(Source {
            id: "test",
            text: &input,
            trust: Trust::Standard,
            stop: true,
        });
    }
    let rules = compile(
        Target {
            flavor: Flavor::Gecko,
            mobile: false,
        },
        &sources,
    )
    .unwrap();
    io::stdout().write_all(&rules.bytes).unwrap();
    if let Some(library) = args.next() {
        let base = Base::open(rules.bytes, rules.sha256).unwrap();
        let library = Library::open(&fs::read(library).unwrap()).unwrap();
        let policy = Policy::new(base, library, &Overlay::default()).unwrap();
        assert!(policy.self_check());
        for line in fs::read_to_string(args.next().unwrap()).unwrap().lines() {
            eprintln!(
                "{}",
                mellow_gecko_blocker::decision(&policy, line.as_bytes()).unwrap()
            );
        }
    }
}
