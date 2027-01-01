//! What the core says about a recorded page, and how an engine differs.
use super::{Page, kind_name};
use crate::blocking::Decide;
use anyhow::{Context, Result, ensure};
use mellow_blocking::{
    Base, Flavor, Kind, Library, Overlay, Policy, Query, Source, Target, Trust, Verdict, compile,
};
use sha2::{Digest, Sha256};
use std::{collections::BTreeSet, fmt::Write, fs, io::Read, path::Path, sync::Arc};

/// One of the default lists.
pub struct List {
    pub id: &'static str,
    pub text: String,
}

/// The default lists of the design, section 3. The last two may not be
/// shipped, so `resources/lists` doesn't have them.
const DEFAULTS: [&str; 10] = [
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
];
const SHIPPED: usize = 8;

/// The default lists in a folder, as `<id>.txt.gz` or `<id>.txt`.
pub fn default_lists(folder: &Path) -> Result<Vec<List>> {
    let mut lists = Vec::new();
    for (i, id) in DEFAULTS.into_iter().enumerate() {
        let packed = folder.join(format!("{id}.txt.gz"));
        let plain = folder.join(format!("{id}.txt"));
        let mut text = String::new();
        if packed.is_file() {
            flate2::read::GzDecoder::new(fs::File::open(&packed)?).read_to_string(&mut text)?;
        } else if plain.is_file() || i < SHIPPED {
            text = fs::read_to_string(&plain).with_context(|| plain.display().to_string())?;
        } else {
            continue;
        }
        lists.push(List { id, text });
    }
    Ok(lists)
}

pub fn sources(lists: &[List]) -> Vec<Source<'_>> {
    lists
        .iter()
        .map(|list| Source {
            id: list.id,
            text: &list.text,
            trust: match list.id.starts_with("ubo-") {
                true => Trust::Trusted,
                false => Trust::Standard,
            },
            stop: matches!(list.id, "ubo-badware" | "urlhaus"),
        })
        .collect()
}

/// The core with the shipped lists, as one engine gets them. `root` is the
/// repository.
pub fn core(root: &Path, engine: &str) -> Result<Arc<Policy>> {
    let flavor = match engine {
        "chromium" | "webview" => Flavor::Chromium,
        // WebKit's own file has no request rules. Those are in the lists that
        // WebKit compiles, so the answers of Gecko's file are the standard.
        "gecko" | "webkit" => Flavor::Gecko,
        "ladybird" => Flavor::Ladybird,
        _ => anyhow::bail!("no engine {engine}"),
    };
    let target = Target {
        flavor,
        mobile: engine == "webview",
    };
    let lists = default_lists(&root.join("resources/lists"))?;
    let compiled = compile(target, &sources(&lists))?;
    let base = Base::open(compiled.bytes, compiled.sha256)?;
    let library = Library::open(&fs::read(root.join("resources/ublock/library.json"))?)?;
    Ok(Policy::new(base, library, &Overlay::default())?)
}

/// The answer of the replay server for one page.
pub fn observed(text: &str) -> Result<Vec<Option<Outcome>>> {
    #[derive(serde::Deserialize)]
    struct Reply {
        done: bool,
        outcomes: Vec<Option<String>>,
    }
    let reply: Reply = serde_json::from_str(text)?;
    ensure!(reply.done, "the page never finished");
    let parse = |name: String| Outcome::parse(&name).with_context(|| name);
    let outcomes = reply.outcomes.into_iter();
    outcomes.map(|name| name.map(parse).transpose()).collect()
}

/// One line per list: its id and checksum. Stored answers belong to these.
pub fn fingerprint(lists: &[List]) -> String {
    let mut out = String::new();
    for list in lists {
        let digest = Sha256::digest(&list.text);
        let hex = digest.iter().fold(String::new(), |mut hex, byte| {
            let _ = write!(hex, "{byte:02x}");
            hex
        });
        out += &format!("{} {hex}\n", list.id);
    }
    out
}

/// One line for each request that isn't simply allowed:
/// `index verdict kind url`. The last two only help a reader.
pub fn verdicts(policy: &dyn Decide, page: &Page) -> String {
    let mut out = String::new();
    for (i, query) in page.queries().enumerate() {
        let verdict = match policy.check(&query) {
            Verdict::Allow => continue,
            Verdict::Block => "block".to_owned(),
            Verdict::Stop => "stop".to_owned(),
            Verdict::Rewrite(url) => format!("rewrite:{url}"),
            Verdict::Replace { mime, body } => {
                format!("replace:{}:{}", mime.replace(' ', ""), body.len())
            }
        };
        out += &format!("{i} {verdict} {} {}\n", kind_name(query.kind), query.url);
    }
    out
}

/// What happened to a request, as the replay server and the page saw it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Outcome {
    /// It reached the server unchanged.
    Allowed,
    /// It reached the server with another address.
    Rewritten,
    /// It never arrived, and the page got an error.
    Blocked,
    /// It never arrived, but the page got an answer.
    Replaced,
}

const OUTCOMES: [(Outcome, &str); 4] = [
    (Outcome::Allowed, "allowed"),
    (Outcome::Rewritten, "rewritten"),
    (Outcome::Blocked, "blocked"),
    (Outcome::Replaced, "replaced"),
];

impl Outcome {
    pub fn name(self) -> &'static str {
        OUTCOMES.iter().find(|(o, _)| *o == self).unwrap().1
    }

    pub fn parse(name: &str) -> Option<Self> {
        Some(OUTCOMES.iter().find(|(_, n)| *n == name)?.0)
    }

    pub fn expected(verdict: &Verdict) -> Self {
        match verdict {
            Verdict::Allow => Self::Allowed,
            Verdict::Rewrite(_) => Self::Rewritten,
            Verdict::Block | Verdict::Stop => Self::Blocked,
            Verdict::Replace { .. } => Self::Replaced,
        }
    }
}

/// A page can't see whether a frame or a ping got an answer. An iframe loads an
/// error page too. So for these, both outcomes count as the same.
fn hidden(kind: Kind) -> bool {
    matches!(kind, Kind::Frame | Kind::Ping)
}

/// The replay page can't repeat these. It has no click for a popup, no way to
/// make an unnamed kind of request, and asks for itself only once.
pub fn repeatable(kind: Kind) -> bool {
    !matches!(kind, Kind::Popup | Kind::Other)
}

/// Requests the engine should have made: their frame was allowed, and so was
/// every address that redirects to them.
pub fn reachable(policy: &dyn Decide, page: &Page) -> Vec<bool> {
    let queries: Vec<Query> = page.queries().collect();
    let mut reached: Vec<bool> = Vec::new();
    for (i, request) in page.requests.iter().enumerate() {
        let passes = |j: usize| matches!(policy.check(&queries[j]), Verdict::Allow);
        let via = request.via.is_none_or(|v| reached[v] && passes(v));
        let frame = match &request.source {
            None => true,
            // Something else asked, such as a frame that was never recorded.
            Some(source) => page.requests[..i]
                .iter()
                .enumerate()
                .any(|(j, r)| r.kind == Kind::Frame && r.url == *source && reached[j] && passes(j)),
        };
        reached.push(via && frame && repeatable(request.kind));
    }
    reached
}

/// A difference between an engine and the core that is known and explained.
/// One per line: `page kind address: core -> engine | reason`. The page, the
/// kind and parts of the address can be `*`.
#[derive(Clone, Debug)]
struct Known {
    line: usize,
    page: String,
    kind: String,
    url: String,
    core: Outcome,
    engine: Outcome,
}

#[derive(Debug, Default)]
pub struct Expectations {
    known: Vec<Known>,
    used: BTreeSet<usize>,
}

fn matches(pattern: &str, text: &str) -> bool {
    let mut parts = pattern.split('*');
    let first = parts.next().unwrap_or_default();
    let Some(mut rest) = text.strip_prefix(first) else {
        return false;
    };
    let Some(last) = parts.next_back() else {
        return rest.is_empty();
    };
    for part in parts {
        let Some(at) = rest.find(part) else {
            return false;
        };
        rest = &rest[at + part.len()..];
    }
    rest.ends_with(last)
}

impl Expectations {
    pub fn parse(text: &str) -> Result<Self> {
        let mut known = Vec::new();
        for (i, line) in text.lines().enumerate() {
            if line.trim().is_empty() || line.starts_with('#') {
                continue;
            }
            let wrong = || format!("line {}: {line}", i + 1);
            let (rule, reason) = line.rsplit_once(" | ").with_context(wrong)?;
            ensure!(!reason.trim().is_empty(), "{}: give a reason", wrong());
            let (place, change) = rule.rsplit_once(": ").with_context(wrong)?;
            let (core, engine) = change.split_once(" -> ").with_context(wrong)?;
            let [page, kind, url] = place.split(' ').collect::<Vec<_>>()[..] else {
                anyhow::bail!("{}", wrong());
            };
            let core = Outcome::parse(core.trim()).with_context(wrong)?;
            let engine = Outcome::parse(engine.trim()).with_context(wrong)?;
            ensure!(core != engine, "{}: that is no difference", wrong());
            known.push(Known {
                line: i + 1,
                page: page.to_owned(),
                kind: kind.to_owned(),
                url: url.to_owned(),
                core,
                engine,
            });
        }
        Ok(Self {
            known,
            used: BTreeSet::new(),
        })
    }

    fn allows(&mut self, page: &str, kind: &str, url: &str, core: Outcome, got: Outcome) -> bool {
        let found = self.known.iter().find(|k| {
            (k.core, k.engine) == (core, got)
                && matches(&k.page, page)
                && matches(&k.kind, kind)
                && matches(&k.url, url)
        });
        if let Some(known) = found {
            self.used.insert(known.line);
        }
        found.is_some()
    }

    /// Lines that no page needed. Only meaningful after all pages.
    pub fn unused(&self) -> Vec<usize> {
        let lines = self.known.iter().map(|k| k.line);
        lines.filter(|line| !self.used.contains(line)).collect()
    }
}

/// Every difference that isn't in the list. `observed` has one entry per
/// request, None for one that the page never made.
pub fn compare(
    policy: &dyn Decide,
    page: &Page,
    observed: &[Option<Outcome>],
    expectations: &mut Expectations,
) -> Vec<String> {
    let mut problems = Vec::new();
    if observed.len() != page.requests.len() {
        return vec![format!(
            "{}: {} results for {} requests",
            page.id,
            observed.len(),
            page.requests.len()
        )];
    }
    let reachable = reachable(policy, page);
    for (i, query) in page.queries().enumerate() {
        if !reachable[i] {
            continue;
        }
        let core = Outcome::expected(&policy.check(&query));
        let kind = kind_name(query.kind);
        let quiet = |outcome| match outcome {
            Outcome::Replaced if hidden(query.kind) => Outcome::Blocked,
            outcome => outcome,
        };
        let core = quiet(core);
        let Some(got) = observed[i].map(quiet) else {
            problems.push(format!("{} {kind} {}: never made", page.id, query.url));
            continue;
        };
        if got != core && !expectations.allows(&page.id, kind, query.url, core, got) {
            problems.push(format!(
                "{} {kind} {}: {} -> {}",
                page.id,
                query.url,
                core.name(),
                got.name()
            ));
        }
    }
    problems
}

#[cfg(test)]
mod tests {
    use super::*;
    use mellow_blocking::Document;

    /// Blocks every address with `ad` in its host, and nothing else.
    struct Ads;

    impl Decide for Ads {
        fn check(&self, query: &Query<'_>) -> Verdict {
            let host = query.url.split('/').nth(2).unwrap_or_default();
            match host.starts_with("ad.") {
                true => Verdict::Block,
                false => Verdict::Allow,
            }
        }
        fn document(&self, _: &str, _: &str) -> Document {
            Document::default()
        }
        fn selectors(&self, _: &Document, _: &[&str], _: &[&str]) -> Vec<String> {
            Vec::new()
        }
    }

    fn page() -> Page {
        serde_json::from_str(
            r#"{"format":1,"id":"a","group":"sample","top":"https://a.example/","recorded":null,"requests":[
            {"kind":"document","url":"https://a.example/"},
            {"kind":"script","url":"https://ad.example/1.js"},
            {"kind":"frame","url":"https://ad.example/frame"},
            {"kind":"image","url":"https://b.example/in-frame","source":"https://ad.example/frame"},
            {"kind":"image","url":"https://a.example/hop"},
            {"kind":"image","url":"https://ad.example/2","via":4},
            {"kind":"image","url":"https://b.example/3","via":5},
            {"kind":"popup","url":"https://ad.example/pop"}]}"#,
        )
        .unwrap()
    }

    #[test]
    fn only_requests_behind_allowed_ones_are_compared() {
        assert_eq!(
            reachable(&Ads, &page()),
            [true, true, true, false, true, true, false, false]
        );
        let stored = verdicts(&Ads, &page());
        let lines: Vec<_> = stored
            .lines()
            .map(|l| l.split(' ').next().unwrap())
            .collect();
        assert_eq!(lines, ["1", "2", "5", "7"]);
    }

    #[test]
    fn a_difference_needs_a_line_that_describes_exactly_it() {
        use Outcome::*;
        let same = [
            Some(Allowed),
            Some(Blocked),
            Some(Blocked),
            None,
            Some(Allowed),
            Some(Blocked),
            None,
            None,
        ];
        let none = || Expectations::default();
        assert!(compare(&Ads, &page(), &same, &mut none()).is_empty());
        let mut leak = same;
        leak[5] = Some(Allowed);
        assert_eq!(
            compare(&Ads, &page(), &leak, &mut none()),
            ["a image https://ad.example/2: blocked -> allowed"]
        );
        let text =
            "# A comment\n* image https://ad.*/2: blocked -> allowed | The engine hides redirects.";
        let mut known = Expectations::parse(text).unwrap();
        assert_eq!(known.unused(), [2]);
        assert!(compare(&Ads, &page(), &leak, &mut known).is_empty());
        assert!(known.unused().is_empty());
        // The page can't tell for a frame.
        let mut frame = same;
        frame[2] = Some(Replaced);
        assert!(compare(&Ads, &page(), &frame, &mut none()).is_empty());
        frame[2] = Some(Allowed);
        assert_eq!(compare(&Ads, &page(), &frame, &mut none()).len(), 1);
        // The same line doesn't excuse another outcome or a missing request.
        leak[5] = Some(Replaced);
        assert_eq!(compare(&Ads, &page(), &leak, &mut known).len(), 1);
        leak[5] = None;
        assert_eq!(compare(&Ads, &page(), &leak, &mut known).len(), 1);
        assert_eq!(compare(&Ads, &page(), &leak[..3], &mut known).len(), 1);
    }

    #[test]
    fn a_line_without_a_reason_or_a_difference_is_refused() {
        for bad in [
            "a image https://b.example/: blocked -> allowed",
            "a image https://b.example/: blocked -> allowed |  ",
            "a image https://b.example/: blocked -> blocked | None",
            "a image https://b.example/: blocked -> gone | What",
            "a https://b.example/: blocked -> allowed | No kind",
        ] {
            assert!(Expectations::parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_star_matches_any_part_of_an_address() {
        for (pattern, text, same) in [
            ("*", "", true),
            ("*", "abc", true),
            ("a*c", "abc", true),
            ("a*c", "ac", true),
            ("a*c", "abcd", false),
            ("a*b*c", "a-b-b-c", true),
            ("abc", "abc", true),
            ("ab", "abc", false),
            ("a*a", "a", false),
        ] {
            assert_eq!(matches(pattern, text), same, "{pattern} {text}");
        }
    }
}
