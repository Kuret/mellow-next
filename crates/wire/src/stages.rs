//! Local latency measurements on one Linux clock. No field in a request,
//! receipt or database is added or modified by this test feature.
use crate::{Entry, Id, Seq};
use rustix::time::{ClockId, clock_gettime};
use sha2::{Digest, Sha256};
use std::{io::Write, sync::OnceLock};

fn run() -> Option<Id> {
    static RUN: OnceLock<Option<Id>> = OnceLock::new();
    *RUN.get_or_init(|| {
        let nonce = std::env::var("MELLOW_LOCAL_STAGES").ok()?;
        Id::parse_str(&nonce).ok().filter(|id| !id.is_nil())
    })
}

fn tag(run: Id, op: Id) -> u128 {
    let digest = Sha256::new()
        .chain_update(run.as_bytes())
        .chain_update(op.as_bytes())
        .finalize();
    u128::from_be_bytes(digest[..16].try_into().unwrap())
}

fn now() -> i128 {
    let t = clock_gettime(ClockId::Monotonic);
    i128::from(t.tv_sec) * 1_000_000_000 + i128::from(t.tv_nsec)
}

fn record(run: Id, event: &'static str, op: Id, at: i128) {
    // The test runner keeps each process's output in a temporary directory.
    // Log only a run-specific tag and a monotonic time. The runner must
    // reject incomplete traces, but a closed output must never stop sync.
    let _ = writeln!(
        std::io::stderr().lock(),
        "mellow-stage-v1 {event} {:032x} {at}",
        tag(run, op)
    );
}

pub fn saved(op: Id) {
    if let Some(run) = run() {
        record(run, "saved", op, now());
    }
}

pub fn relayed(op: Id) {
    if let Some(run) = run() {
        record(run, "relayed", op, now());
    }
}

pub fn applied(entries: &[Entry], previous: Seq) {
    if let Some(run) = run() {
        // One database commit can cover multiple entries. A duplicate
        // replay does not count as a second application.
        let at = now();
        for entry in entries.iter().filter(|e| e.seq > previous) {
            record(run, "applied", entry.envelope.header.op, at);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_observations_of_the_same_edit_in_one_trial_correlate() {
        let run = Id::new_v4();
        let op = Id::new_v4();
        assert_eq!(tag(run, op), tag(run, op));
        assert_ne!(tag(run, op), tag(Id::new_v4(), op));
        assert_ne!(tag(run, op), tag(run, Id::new_v4()));
        assert_ne!(tag(run, op), op.as_u128());
    }
}
