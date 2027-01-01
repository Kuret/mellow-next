//! A policy for the fixtures only. It reads the answers from the table
//! instead of matching rules, and understands the few cosmetic rules and the
//! one scriptlet they use. Adapters can test their hooks with it.
use super::{Answer, FIXTURES, Lists, Names, Role};
use mellow_blocking::{Document, Kind, Policy, Query, Verdict};

/// The part of [`Policy`] that the fixtures and the corpus need.
pub trait Decide {
    fn check(&self, query: &Query<'_>) -> Verdict;
    fn document(&self, url: &str, top: &str) -> Document;
    fn selectors(&self, document: &Document, classes: &[&str], ids: &[&str]) -> Vec<String>;
}

impl Decide for Policy {
    fn check(&self, query: &Query<'_>) -> Verdict {
        self.check(query)
    }
    fn document(&self, url: &str, top: &str) -> Document {
        self.document(url, top)
    }
    fn selectors(&self, document: &Document, classes: &[&str], ids: &[&str]) -> Vec<String> {
        self.selectors(document, classes, ids)
    }
}

#[derive(Clone, Debug)]
pub struct StandIn {
    names: Names,
    lists: Lists,
    /// The second generation of the update fixtures.
    updated: bool,
    /// `Role::Switch` and its subdomains are off.
    switched_off: bool,
}

fn host(url: &str) -> &str {
    let rest = url.split_once("://").map_or(url, |(_, rest)| rest);
    rest.split(['/', ':', '?']).next().unwrap_or_default()
}

/// The fixture and the file in `http://host/fixture/visit/file`.
fn place(url: &str) -> Option<(&str, &str)> {
    let (_, rest) = url.split_once("://")?;
    let mut path = rest.splitn(4, '/').skip(1);
    let fixture = path.next()?;
    Some((fixture, path.nth(1)?))
}

impl StandIn {
    pub fn new(names: Names, updated: bool, switched_off: bool) -> Self {
        let lists = match updated {
            true => Lists::updated(names),
            false => Lists::new(names),
        };
        Self {
            names,
            lists,
            updated,
            switched_off,
        }
    }

    fn off(&self, top: &str) -> bool {
        let switch = self.names.host(Role::Switch);
        let top = host(top);
        self.switched_off && (top == switch || top.ends_with(&format!(".{switch}")))
    }

    fn answer(&self, query: &Query<'_>) -> Option<Answer> {
        let (name, file) = place(query.url)?;
        let fixture = FIXTURES.iter().find(|f| f.name == name)?;
        // The table describes each update fixture under its own generation.
        let other = match name {
            "update" => self.updated,
            "update-next" => !self.updated,
            _ => false,
        };
        let request = |r: super::Request| {
            let here = r.file == file && self.names.host(r.role) == host(query.url);
            (here && r.kind == query.kind).then_some(r.answer)
        };
        let found = fixture
            .parts
            .iter()
            .find_map(|p| p.request.and_then(request))?;
        Some(match (other, found) {
            (true, Answer::Allow) => Answer::Block,
            (true, Answer::Block) => Answer::Allow,
            (_, found) => found,
        })
    }

    /// The selectors or scriptlet names after `mark`, for rules that start
    /// with one of this page's hosts, or with no host for a generic rule.
    fn rules(&self, text: &str, mark: &str, page: &str) -> Vec<String> {
        text.lines()
            .filter(|line| !line.starts_with('!'))
            .filter_map(|line| line.split_once(mark))
            .filter(|(hosts, _)| match page {
                "" => hosts.is_empty(),
                page => hosts
                    .split(',')
                    .any(|h| page == h || !h.is_empty() && page.ends_with(&format!(".{h}"))),
            })
            .map(|(_, body)| body.to_owned())
            .collect()
    }
}

impl Decide for StandIn {
    fn check(&self, query: &Query<'_>) -> Verdict {
        if self.off(query.top) {
            return Verdict::Allow;
        }
        match self.answer(query) {
            None | Some(Answer::Allow) => Verdict::Allow,
            Some(Answer::Block) => Verdict::Block,
            Some(Answer::Stop) => Verdict::Stop,
            Some(Answer::Rewrite) => Verdict::Rewrite(query.url.replace("&mellow_click=2", "")),
            Some(Answer::Replace) if query.kind == Kind::Script => Verdict::Replace {
                mime: "text/javascript".into(),
                body: b"(() => {})()".to_vec(),
            },
            Some(Answer::Replace) => Verdict::Replace {
                mime: "image/png".into(),
                body: crate::SAMPLE_ICON.to_vec(),
            },
        }
    }

    fn document(&self, url: &str, top: &str) -> Document {
        if self.off(top) {
            return Document::default();
        }
        let page = host(url);
        let standard = &self.lists.standard;
        let exceptions = self.rules(standard, "#@#", page);
        let mut css = String::new();
        let mut scriptlets = String::new();
        for (text, trusted) in [(standard, false), (&self.lists.trusted, true)] {
            for rule in self.rules(text, "##", page) {
                if let Some(call) = rule.strip_prefix("+js(") {
                    let name = call.split(", ").nth(1).unwrap_or_default();
                    if trusted || !call.starts_with("trusted-") {
                        scriptlets += &format!("window.{name} = true;\n");
                    }
                } else if !rule.contains(":has-text(") && !exceptions.contains(&rule) {
                    css += &format!("{rule} {{ display: none !important }}\n");
                }
            }
        }
        let csp = place(url).is_some_and(|(name, _)| name == "csp");
        Document {
            css,
            scriptlets,
            generic: true,
            csp: csp.then(|| "img-src 'none'".into()),
            exceptions,
            ..Document::default()
        }
    }

    fn selectors(&self, document: &Document, classes: &[&str], ids: &[&str]) -> Vec<String> {
        let found = |rule: &String| {
            let name = rule.get(1..).unwrap_or_default();
            match rule.as_bytes().first() {
                Some(b'.') => classes.contains(&name),
                Some(b'#') => ids.contains(&name),
                _ => false,
            }
        };
        let mut rules = self.rules(&self.lists.standard, "##", "");
        rules.retain(|rule| found(rule) && !document.exceptions.contains(rule));
        rules
    }
}
