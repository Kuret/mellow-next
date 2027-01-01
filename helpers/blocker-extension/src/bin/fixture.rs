//! Compile test lists from stdin. With a library path and a file of recorded
//! queries, also print one native answer per line to stderr for the parity run.
use mellow_blocking::{Base, Flavor, Library, Overlay, Policy, Source, Target, Trust, compile};
use std::{
    env, fs,
    io::{self, Write},
};
fn main() {
    let text = io::read_to_string(io::stdin()).unwrap();
    let rules = compile(
        Target {
            flavor: Flavor::Gecko,
            mobile: false,
        },
        &[Source {
            id: "test",
            text: &text,
            trust: Trust::Standard,
            stop: true,
        }],
    )
    .unwrap();
    io::stdout().write_all(&rules.bytes).unwrap();
    let mut args = env::args().skip(1);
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
