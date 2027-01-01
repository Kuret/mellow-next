//! Keep the other panes on the leading pane's address. This only decides
//! when to load an address again. It never repeats a form or a POST, and
//! never sends anything to a renderer itself.
use super::Mode;
use std::hash::{DefaultHasher, Hash, Hasher};

/// A slower engine usually gets there by itself, if it got the same click.
const GRACE_MS: u64 = 1200;
/// Nobody else got this one. Only see if the address stays.
const ALONE_MS: u64 = 150;
const ALONE_ROUTE_MS: u64 = 600;
/// What every pane got can take this long to load something.
const TOGETHER_MS: u64 = 12_000;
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

/// Names of values that work once, or for one person. Loading them again in
/// another engine would use up or mix up a sign-in.
fn personal(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    // "oobCode" and "invite_code", but not the code of a place or a currency.
    const PLAIN: &[&str] = &[
        "post", "postal", "zip", "country", "area", "region", "lang", "language", "currency",
        "product", "article", "item", "color", "colour", "promo", "discount",
    ];
    if let Some(what) = name.strip_suffix("code") {
        return !PLAIN.contains(&what.trim_end_matches(['-', '_']));
    }
    [
        "token",
        "ticket",
        "nonce",
        "secret",
        "saml",
        "sess",
        "signature",
        "jwt",
        "otp",
        "password",
        "assertion",
        "verifier",
        "challenge",
    ]
    .iter()
    .any(|part| name.contains(part))
        || matches!(
            name.as_str(),
            "state" | "sig" | "sid" | "key" | "auth" | "hash" | "sso" | "invite" | "magic"
        )
}

/// What an address does as soon as it is opened.
const ACTS: &[&str] = &[
    "callback",
    "oauth",
    "oauth2",
    "sso",
    "saml",
    "logout",
    "signout",
    "signoff",
    "signed",
    "logoff",
    "verify",
    "verification",
    "confirm",
    "confirmation",
    "accept",
    "approve",
    "activate",
    "activation",
    "reset",
    "magic",
    "invite",
    "invitation",
    "unsubscribe",
    "optout",
    "delete",
    "remove",
    "cancel",
    "addtocart",
    "uitloggen",
    "afmelden",
    "uitschrijven",
    "bevestigen",
    "verwijderen",
    "abmelden",
    "ausloggen",
    "bestatigen",
    "loschen",
];

/// "?action=logout", "?add-to-cart=7" and "?delete".
fn commands(query: &str) -> bool {
    const ASKS: &[&str] = &[
        "action", "act", "do", "op", "cmd", "command", "task", "mode", "method", "event",
    ];
    let joined = |text: &str| text.to_ascii_lowercase().replace(['-', '_', '+'], "");
    query.split(['&', ';']).any(|item| {
        let (name, value) = item.split_once('=').unwrap_or((item, ""));
        let (name, value) = (joined(name), joined(value));
        ACTS.contains(&&*name)
            || ASKS.contains(&&*name) && ACTS.iter().any(|word| value.starts_with(word))
    })
}

/// A page that acts as soon as it opens, or that a mail sent once. A long
/// headline with such a word in it is only a headline.
fn acting(path: &str) -> bool {
    /// Words that hardly ever are in a headline without being the headline.
    const LEAVES: &[&str] = &["unsubscribe", "logout", "signout", "optout"];
    // What often comes before a name that works once, such as /join/x7Kq2.
    const DOORS: &[&str] = &[
        "l",
        "link",
        "go",
        "join",
        "login",
        "signin",
        "register",
        "signup",
        "auth",
        "token",
        "t",
        "password",
        "passwords",
        "share",
        "welcome",
    ];
    const CARTS: &[&str] = &[
        "cart",
        "basket",
        "bag",
        "winkelwagen",
        "warenkorb",
        "wishlist",
    ];
    let parts = path.split(['/', '.']).filter(|part| !part.is_empty());
    let mut door = false;
    let mut cart = false;
    for part in parts {
        // A parameter that is part of the path, such as ;jsessionid=.
        let mut named = part.split(';');
        let part = named.next().unwrap();
        if named.any(|item| personal(item.split('=').next().unwrap())) {
            return true;
        }
        let lower = part.to_ascii_lowercase();
        let words = lower.split(['-', '_']).collect::<Vec<_>>();
        let joined = words.concat();
        if words.len() <= 2
            && (words.iter().any(|word| ACTS.contains(word)) || ACTS.contains(&&*joined))
            || words.len() <= 4 && words.iter().any(|word| LEAVES.contains(word))
            || ACTS.contains(&&*joined)
            || cart && words[0] == "add"
        {
            return true;
        }
        if random(part) || door && part.chars().any(|c| c.is_ascii_digit()) {
            return true;
        }
        door = DOORS.contains(&&*joined);
        cart = CARTS.contains(&&*joined);
    }
    false
}

/// Long and without a word in it. It names one visit, one person or one
/// secret, and nobody can tell which.
fn random(part: &str) -> bool {
    let plain = part.replace(['-', '_', '~', '%', '='], "");
    let digits = plain.chars().filter(char::is_ascii_digit).count();
    let upper = plain
        .chars()
        .skip(1)
        .filter(char::is_ascii_uppercase)
        .count();
    // A headline has dashes between short words. A number is only a number.
    let longest = part
        .split(['-', '_'])
        .map(str::len)
        .max()
        .unwrap_or_default();
    let id = part.len() == 36 && digits > 0 && part.matches('-').count() == 4;
    id || longest >= 16
        && plain.len() >= 16
        && digits < plain.len()
        && (digits >= 2 || upper >= 3)
        && plain.chars().all(|c| c.is_ascii_alphanumeric())
}

/// What another pane may load instead of this address, if anything.
fn repeatable(url: &str) -> Option<String> {
    let (rest, fragment) = url.split_once('#').unwrap_or((url, ""));
    let (page, query) = rest.split_once('?').unwrap_or((rest, ""));
    let named = |list: &str| {
        list.trim_start_matches(['/', '!', '?'])
            .split(['&', ';', '?'])
            .any(|part| part.contains('=') && personal(part.split('=').next().unwrap()))
    };
    let path = page.split_once("://").map_or(page, |(_, rest)| rest);
    let path = path.split_once('/').map_or("", |(_, path)| path);
    let route = fragment.trim_start_matches('!').split('?').next().unwrap();
    if named(query)
        || named(fragment)
        || commands(query)
        || acting(path)
        || route.starts_with('/') && acting(route)
    {
        return None;
    }
    // Only a route is part of the page. Anything else stays here.
    Some(if fragment.starts_with('/') || fragment.starts_with("!/") {
        url.to_owned()
    } else {
        rest.to_owned()
    })
}

/// More than one pane can open this address. One that signs someone in or
/// out, or that works only once, is for the leading pane alone.
pub fn opens_elsewhere(url: &str) -> bool {
    repeatable(url).is_some()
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
    /// It did not get the starting address, which may work only once.
    held: bool,
    /// Counts the documents this pane has shown.
    document: u64,
}

/// Where a pane is, compared to the one that leads.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Course {
    Same,
    /// Loading, or about to be sent to the leading pane's address.
    Underway,
    Elsewhere,
    /// Not opened at the starting address. It opens the next ordinary page.
    Held,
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
    /// Only the leading pane got the click that led here. The others won't
    /// get there, whatever they are loading.
    alone: bool,
    /// The user did this. A page that changes its own query did not.
    asked: bool,
}

#[derive(Debug)]
pub struct Follow {
    leader: usize,
    pages: Vec<Page>,
    goal: Option<Goal>,
    mode: Mode,
    acted: Option<u64>,
    /// Something the user did that no page has answered yet.
    asks: bool,
    together: Option<u64>,
}

impl Follow {
    pub fn new(count: usize, leader: usize) -> Self {
        Self {
            leader,
            pages: vec![Page::default(); count],
            goal: None,
            mode: Mode::default(),
            acted: None,
            asks: false,
            together: None,
        }
    }

    pub fn set_mode(&mut self, mode: Mode) {
        self.mode = mode;
    }

    /// The user clicked or pressed a key in the leading pane.
    pub fn acted(&mut self, now: u64) {
        self.acted = Some(now);
        self.asks = true;
        self.together = None;
    }

    /// Every pane got the same, such as Back or a cookie choice. Give each of
    /// them the time to get there.
    pub fn together(&mut self, now: u64) {
        self.acted = Some(now);
        self.asks = true;
        self.together = Some(now);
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
        page.held = false;
        if !same_document {
            page.document += 1;
        }
        // The first page is the starting address, which every pane opens by
        // itself. Only one that did not get it may need the next.
        if pane != self.leader || first && !self.pages.iter().any(|page| page.held) {
            return;
        }
        // A page can rewrite its address while it scrolls. That is no
        // reason to load it again elsewhere.
        let recent = self
            .acted
            .is_some_and(|at| now.saturating_sub(at) < ACTION_MS);
        // The results of a search often only differ in their query. A pane
        // that got the click as well has a query of its own.
        let follows = self.mode == Mode::Follow;
        if same_document && !(moved && (route || follows) && recent) {
            return;
        }
        let alone = follows
            && self
                .together
                .is_none_or(|at| now.saturating_sub(at) > TOGETHER_MS);
        let before = self.goal.take().is_some_and(|goal| goal.asked);
        self.goal = Some(Goal {
            since: now,
            grace: match (same_document, alone) {
                (true, true) => ALONE_ROUTE_MS,
                (true, false) => ROUTE_MS,
                (false, true) => ALONE_MS,
                (false, false) => GRACE_MS,
            },
            alone,
            asked: before || recent || std::mem::take(&mut self.asks),
        });
        if !same_document {
            self.asks = false;
        }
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
            let old = self.goal.take();
            self.goal = Some(Goal {
                since: now,
                grace: GRACE_MS,
                alone: old.as_ref().is_some_and(|goal| goal.alone),
                asked: old.is_some_and(|goal| goal.asked),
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
                document: page.document + 1,
                ..Page::default()
            };
        }
    }

    /// The starting address is not for this pane. It stays where it is.
    pub fn hold(&mut self, pane: usize) {
        if let Some(page) = self.pages.get_mut(pane) {
            page.held = true;
            page.loading = false;
        }
    }

    fn same(&self, pane: usize) -> bool {
        self.pages[pane].address == self.pages[self.leader].address
    }

    pub fn document(&self, pane: usize) -> u64 {
        self.pages[pane].document
    }

    pub fn course(&self, pane: usize) -> Course {
        let page = &self.pages[pane];
        if pane == self.leader {
            Course::Same
        } else if page.held {
            Course::Held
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
        number(&self.pages[pane].address)
    }

    /// The address a pane can join at. Never a form result, nor one that only
    /// works once.
    pub fn joining(&self) -> Option<String> {
        let page = &self.pages[self.leader];
        (page.get && !page.url.is_empty())
            .then(|| repeatable(&page.url))
            .flatten()
    }

    pub fn tick(&mut self, now: u64) -> Vec<Visit> {
        let Some(goal) = &self.goal else {
            return Vec::new();
        };
        let waited = now.saturating_sub(goal.since);
        if waited < goal.grace {
            return Vec::new();
        }
        let (alone, asked) = (goal.alone, goal.asked && self.mode == Mode::Follow);
        let mut visits = Vec::new();
        let mut waiting = false;
        let lead = self.pages[self.leader].clone();
        for pane in 0..self.pages.len() {
            if pane == self.leader || self.same(pane) || self.pages[pane].tried {
                continue;
            }
            let page = &mut self.pages[pane];
            if page.loading && !alone && waited < LOADING_MS {
                waiting = true;
                continue;
            }
            page.tried = true;
            // Two addresses that only differ in their query can belong to two
            // visitors. Leave those to the pages themselves, unless the user
            // went there in the leading pane alone.
            if lead.get
                && (asked || page.address.document() != lead.address.document())
                && let Some(url) = repeatable(&lead.url)
            {
                page.held = false;
                visits.push(Visit { pane, url });
            }
        }
        if !waiting {
            self.goal = None;
        }
        visits
    }
}
