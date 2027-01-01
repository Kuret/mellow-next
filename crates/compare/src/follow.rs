//! Keep the other panes on the leading pane's address. This only decides
//! when to load an address again. It never repeats a form or a POST, and
//! never sends anything to a renderer itself.
use std::hash::{DefaultHasher, Hash, Hasher};

/// A slower engine usually gets there by itself.
const GRACE_MS: u64 = 1200;
/// A page that changes its own address may still be catching up.
const ROUTE_MS: u64 = 2500;
/// Don't interrupt a load that is under way for longer than this.
const LOADING_MS: u64 = 9000;
/// Only follow a change within a document if the user just did something.
const ACTION_MS: u64 = 4000;

/// A link decorated for advertising leads to the same page.
fn decoration(name: &str) -> bool {
    name.starts_with("utm_")
        || matches!(
            name,
            "gclid"
                | "fbclid"
                | "msclkid"
                | "dclid"
                | "gbraid"
                | "wbraid"
                | "_ga"
                | "_gl"
                | "mc_eid"
        )
}

/// The parts of an address that say which page it is.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
struct Address {
    origin: String,
    path: String,
    query: Vec<String>,
    fragment: String,
}

impl Address {
    fn new(url: &str) -> Self {
        let (rest, fragment) = url.split_once('#').unwrap_or((url, ""));
        let (rest, query) = rest.split_once('?').unwrap_or((rest, ""));
        let start = rest.find("://").map_or(0, |i| i + 3);
        let end = rest[start..].find('/').map_or(rest.len(), |i| start + i);
        let mut query = query
            .split('&')
            .filter(|part| !part.is_empty() && !decoration(part.split('=').next().unwrap()))
            .map(str::to_owned)
            .collect::<Vec<_>>();
        query.sort();
        Self {
            origin: rest[..end].to_ascii_lowercase(),
            path: rest[end..].to_owned(),
            query,
            // "#top" scrolls. "#/inbox" and "#!/inbox" are pages.
            fragment: if fragment.contains('/') {
                fragment.to_owned()
            } else {
                String::new()
            },
        }
    }

    fn document(&self) -> (&str, &str, &str) {
        (&self.origin, &self.path, &self.fragment)
    }
}

fn number(value: impl Hash) -> u64 {
    let mut hasher = DefaultHasher::new();
    value.hash(&mut hasher);
    hasher.finish()
}

#[derive(Clone, Debug, Default)]
struct Page {
    url: String,
    address: Address,
    get: bool,
    loading: bool,
    tried: bool,
}

/// Where a pane is, compared to the one that leads.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Course {
    Same,
    /// Loading, or about to be sent to the leading pane's address.
    Underway,
    Elsewhere,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Visit {
    pub pane: usize,
    pub url: String,
}

#[derive(Debug)]
struct Goal {
    since: u64,
    grace: u64,
}

#[derive(Debug)]
pub struct Follow {
    leader: usize,
    pages: Vec<Page>,
    goal: Option<Goal>,
    acted: Option<u64>,
}

impl Follow {
    pub fn new(count: usize, leader: usize) -> Self {
        Self {
            leader,
            pages: vec![Page::default(); count],
            goal: None,
            acted: None,
        }
    }

    /// The user clicked or pressed a key in the leading pane.
    pub fn acted(&mut self, now: u64) {
        self.acted = Some(now);
    }

    /// Choosing another leader leaves every page where it is. They follow
    /// from the next address on.
    pub fn lead(&mut self, pane: usize) {
        self.leader = pane;
        self.goal = None;
    }

    pub fn loading(&mut self, pane: usize, loading: bool) {
        if let Some(page) = self.pages.get_mut(pane) {
            page.loading = loading;
        }
    }

    pub fn address(&mut self, now: u64, pane: usize, url: &str, get: bool, same_document: bool) {
        let Some(page) = self.pages.get_mut(pane) else {
            return;
        };
        let first = page.url.is_empty();
        let address = Address::new(url);
        let moved = page.address != address;
        let route = page.address.document() != address.document();
        page.url = url.to_owned();
        page.address = address;
        page.get = get;
        if pane != self.leader || first {
            return;
        }
        // A page can rewrite its address while it scrolls. That is no
        // reason to load it again elsewhere.
        let recent = self
            .acted
            .is_some_and(|at| now.saturating_sub(at) < ACTION_MS);
        if same_document && !(moved && route && recent) {
            return;
        }
        self.goal = Some(Goal {
            since: now,
            grace: if same_document { ROUTE_MS } else { GRACE_MS },
        });
        for page in &mut self.pages {
            page.tried = false;
        }
    }

    /// A browser can report how a page was requested after its address.
    /// The page is the same one, and it can now be loaded elsewhere.
    pub fn proven(&mut self, now: u64, pane: usize) {
        let Some(page) = self.pages.get_mut(pane).filter(|page| !page.get) else {
            return;
        };
        page.get = true;
        if pane == self.leader {
            self.goal = Some(Goal {
                since: now,
                grace: GRACE_MS,
            });
            for page in &mut self.pages {
                page.tried = false;
            }
        }
    }

    /// Nothing left to compare until another address arrives.
    pub fn settled(&self) -> bool {
        self.goal.is_none()
    }

    /// Forget a pane's page before it starts again.
    pub fn reset(&mut self, pane: usize) {
        if let Some(page) = self.pages.get_mut(pane) {
            *page = Page {
                loading: true,
                ..Page::default()
            };
        }
    }

    fn same(&self, pane: usize) -> bool {
        let (lead, page) = (&self.pages[self.leader], &self.pages[pane]);
        page.address == lead.address
            // One more load didn't change the difference. A token in the
            // query is more likely than another page.
            || page.tried && page.address.document() == lead.address.document()
    }

    pub fn course(&self, pane: usize) -> Course {
        let page = &self.pages[pane];
        if pane == self.leader {
            Course::Same
        } else if page.url.is_empty() {
            Course::Underway
        } else if self.same(pane) {
            Course::Same
        } else if page.loading || self.goal.is_some() && !page.tried && self.pages[self.leader].get
        {
            Course::Underway
        } else {
            Course::Elsewhere
        }
    }

    /// Equal numbers mean equal origins or pages. Nothing else is implied.
    pub fn origin(&self, pane: usize) -> u64 {
        number(&self.pages[pane].address.origin)
    }

    pub fn place(&self, pane: usize) -> u64 {
        let pane = if self.same(pane) { self.leader } else { pane };
        number(&self.pages[pane].address)
    }

    /// The address a pane can join at. Never a form result.
    pub fn joining(&self) -> Option<&str> {
        let page = &self.pages[self.leader];
        (page.get && !page.url.is_empty()).then_some(&page.url)
    }

    pub fn tick(&mut self, now: u64) -> Vec<Visit> {
        let Some(goal) = &self.goal else {
            return Vec::new();
        };
        let waited = now.saturating_sub(goal.since);
        if waited < goal.grace {
            return Vec::new();
        }
        let mut visits = Vec::new();
        let mut waiting = false;
        let lead = self.pages[self.leader].clone();
        for pane in 0..self.pages.len() {
            if pane == self.leader || self.same(pane) || self.pages[pane].tried {
                continue;
            }
            let page = &mut self.pages[pane];
            if page.loading && waited < LOADING_MS {
                waiting = true;
                continue;
            }
            page.tried = true;
            if lead.get {
                visits.push(Visit {
                    pane,
                    url: lead.url.clone(),
                });
            }
        }
        if !waiting {
            self.goal = None;
        }
        visits
    }
}
