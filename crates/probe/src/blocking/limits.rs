use super::{FIXTURES, Fixture, Part};
use anyhow::{Context, Result, bail, ensure};

/// What an engine does instead, where it can't do what the rule says.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Outcome {
    /// As if there were no rule.
    Unfiltered,
    /// An error, where the rule asks for a replacement or a shorter address.
    Blocked,
    /// The page's own request may arrive, but nothing of it is shown and it
    /// asks for nothing more. Only for a page that should be stopped.
    Requested,
}

/// One declared limit. A test fails when the engine turns out to do better,
/// so the list never claims a limit that is gone.
#[derive(Clone, Debug)]
pub struct Limit {
    fixture: String,
    /// `*` for every part that filtering changes.
    part: String,
    outcome: Outcome,
    pub reason: String,
}

#[derive(Clone, Debug, Default)]
pub struct Limits(Vec<Limit>);

const ENGINES: [(&str, &str); 5] = [
    ("chromium", include_str!("limits/chromium.txt")),
    ("gecko", include_str!("limits/gecko.txt")),
    ("webkit", include_str!("limits/webkit.txt")),
    ("webview", include_str!("limits/webview.txt")),
    ("ladybird", include_str!("limits/ladybird.txt")),
];

fn changes(part: &Part) -> bool {
    part.on != part.off
        || part
            .request
            .is_some_and(|r| r.answer != super::Answer::Allow)
}

impl Limits {
    pub fn none() -> Self {
        Self::default()
    }

    /// The limits in `limits/<engine>.txt`.
    pub fn of(engine: &str) -> Option<Self> {
        let (_, text) = ENGINES.iter().find(|(name, _)| *name == engine)?;
        Some(Self::parse(text).expect("checked by a test"))
    }

    /// One limit per line: `fixture/part: unfiltered | reason`.
    pub fn parse(text: &str) -> Result<Self> {
        let mut limits = Vec::new();
        for line in text.lines().map(str::trim) {
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let (rule, reason) = line.split_once('|').with_context(|| line.to_owned())?;
            let (place, outcome) = rule.split_once(':').with_context(|| line.to_owned())?;
            let (fixture, part) = place.split_once('/').with_context(|| line.to_owned())?;
            ensure!(!reason.trim().is_empty(), "{line}: give a reason");
            let found = FIXTURES
                .iter()
                .find(|f| f.name == fixture)
                .with_context(|| format!("{line}: no such fixture"))?;
            // An engine can also block too much, but only a request.
            let blocks = outcome.trim() == "blocked";
            let possible = |p: &Part| changes(p) || blocks && p.request.is_some();
            ensure!(
                found
                    .parts
                    .iter()
                    .any(|p| (part == "*" || p.name == part) && possible(p)),
                "{line}: no such part, or filtering doesn't change it"
            );
            limits.push(Limit {
                fixture: fixture.to_owned(),
                part: part.to_owned(),
                outcome: match outcome.trim() {
                    "unfiltered" => Outcome::Unfiltered,
                    "blocked" => Outcome::Blocked,
                    "requested" if fixture == "stop" => Outcome::Requested,
                    _ => bail!("{line}: use unfiltered, blocked or, for stop, requested"),
                },
                reason: reason.trim().to_owned(),
            });
        }
        Ok(Self(limits))
    }

    pub(super) fn find(&self, fixture: &Fixture, part: &Part) -> Option<&Limit> {
        self.0.iter().find(|l| {
            l.fixture == fixture.name && (l.part == "*" && changes(part) || l.part == part.name)
        })
    }
}

impl Limit {
    /// What the page sees, and whether the request arrives.
    pub(super) fn expected(&self, part: &Part) -> (&'static str, Option<bool>) {
        match self.outcome {
            Outcome::Unfiltered => (part.off, part.request.map(|_| true)),
            Outcome::Blocked => ("blocked", part.request.map(|_| false)),
            Outcome::Requested => ("", None),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_engine_files_are_valid_and_a_limit_needs_a_known_part_and_a_reason() {
        for (engine, text) in ENGINES {
            Limits::parse(text).unwrap_or_else(|e| panic!("{engine}: {e}"));
        }
        for bad in [
            "websocket/socket: unfiltered |",
            "websocket/socket unfiltered | no colon",
            "websocket/socket: skip | no such outcome",
            "websocket/none: unfiltered | no such part",
            "websocket/control: unfiltered | never blocked anyway",
            "none/*: unfiltered | no such fixture",
            "csp/policy: requested | only a stopped page can be requested",
        ] {
            assert!(Limits::parse(bad).is_err(), "{bad}");
        }
    }
}
