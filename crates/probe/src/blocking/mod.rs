//! One loopback site that every engine adapter tests its blocker against.
//!
//! A [`Fixture`] is one page. It checks one feature and consists of parts.
//! For each part the site records two things: whether a request arrived, and
//! what the page itself saw. [`Site::check`] compares both with what should
//! happen with or without filtering, or under a declared engine limit.
mod fixtures;
mod gate;
mod limits;
mod site;
mod stand_in;
#[cfg(test)]
mod tests;

pub use fixtures::{FIXTURES, fixture};
pub use gate::{Gate, broken_rules};
pub use limits::{Limit, Limits};
pub use site::{Seen, Site, Visit};
pub use stand_in::{Decide, StandIn};

/// For tests in crates that don't depend on the core themselves.
pub use mellow_blocking as core;
use mellow_blocking::{Kind, Source, Trust};

/// The roles a host plays. Two names below `localhost` are different sites,
/// because `localhost` is a public suffix of its own.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Role {
    Page,
    /// The third party that the rules block.
    Ads,
    /// A frame from another site, in another process where the engine has one.
    Frame,
    /// On the malware list.
    Stop,
    /// The site that the site switch turns off.
    Switch,
    /// A subdomain of `Switch`.
    Shop,
}

pub(crate) const ROLES: [(Role, &str, &str); 6] = [
    (Role::Page, "{page}", "page.localhost"),
    (Role::Ads, "{ads}", "ads.localhost"),
    (Role::Frame, "{frame}", "frame.localhost"),
    (Role::Stop, "{stop}", "malware.localhost"),
    (Role::Switch, "{switch}", "switched.localhost"),
    (Role::Shop, "{shop}", "shop.switched.localhost"),
];

/// How the page reaches the roles.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Names {
    /// `page.localhost`, `ads.localhost` and so on. Every browser engine on
    /// Linux, Windows and Android resolves these to loopback itself.
    #[default]
    Localhost,
    /// For a resolver without that rule. The page is on `127.0.0.1` and all
    /// other roles are on `localhost`, so the sites still differ. The
    /// subdomain of the site switch has no equivalent.
    Loopback,
}

impl Names {
    pub fn host(self, role: Role) -> &'static str {
        match self {
            Self::Localhost => ROLES.iter().find(|r| r.0 == role).unwrap().2,
            Self::Loopback if matches!(role, Role::Page | Role::Switch | Role::Shop) => "127.0.0.1",
            Self::Loopback => "localhost",
        }
    }

    fn fill(self, text: &str) -> String {
        ROLES.iter().fold(text.to_owned(), |text, (role, mark, _)| {
            text.replace(mark, self.host(*role))
        })
    }
}

/// What the core should say about the request of one part.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Answer {
    Allow,
    Block,
    Stop,
    Rewrite,
    Replace,
}

/// One thing that a page checks.
#[derive(Clone, Copy, Debug)]
pub struct Part {
    pub name: &'static str,
    pub request: Option<Request>,
    /// What the page reports without filtering, and with it. Empty if only
    /// the request log can tell.
    pub off: &'static str,
    pub on: &'static str,
}

#[derive(Clone, Copy, Debug)]
pub struct Request {
    pub role: Role,
    pub file: &'static str,
    pub kind: Kind,
    /// The document that asks, if it is not the page.
    pub source: Option<(Role, &'static str)>,
    pub answer: Answer,
}

#[derive(Clone, Copy, Debug)]
pub struct Fixture {
    pub name: &'static str,
    /// The host of the page.
    pub role: Role,
    pub html: &'static str,
    /// Rules for a list with standard trust, a trusted list and a stop list.
    pub rules: &'static str,
    pub trusted: &'static str,
    pub stop: &'static str,
    pub query: &'static str,
    /// The test must click the page this many times, once per second.
    pub clicks: u32,
    /// The page stops before its first script until [`Site::release`].
    pub holds: bool,
    pub parts: &'static [Part],
}

/// The rules of all fixtures together, so a suite loads them only once.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Lists {
    pub standard: String,
    pub trusted: String,
    pub stop: String,
}

impl Lists {
    pub fn new(names: Names) -> Self {
        let all = |title: &str, pick: fn(&Fixture) -> &'static str| {
            let mut text = format!("! Title: Mellow fixtures, {title}\n");
            for fixture in FIXTURES {
                if !pick(fixture).is_empty() {
                    text += &format!("! {}\n{}\n", fixture.name, pick(fixture).trim());
                }
            }
            names.fill(&text)
        };
        Self {
            standard: all("standard trust", |f| f.rules),
            trusted: all("trusted", |f| f.trusted),
            stop: all("stop", |f| f.stop),
        }
    }

    /// The second generation for the fixtures `update` and `update-next`.
    pub fn updated(names: Names) -> Self {
        let mut lists = Self::new(names);
        lists.standard = lists.standard.replace("/before.js|", "/after.js|");
        lists
    }

    pub fn sources(&self) -> [Source<'_>; 3] {
        let list = |id, text, trust, stop| Source {
            id,
            text,
            trust,
            stop,
        };
        [
            list("fixtures", &self.standard, Trust::Standard, false),
            list("fixtures-trusted", &self.trusted, Trust::Trusted, false),
            list("fixtures-stop", &self.stop, Trust::Standard, true),
        ]
    }
}
