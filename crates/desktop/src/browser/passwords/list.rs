//! Rows belong to an invocation, never to the worker or the tab. A selection
//! follows an opaque row number while names and later accounts arrive.
use super::*;
use connector::{Candidate, Destination, ItemRef, Page as Results, Vault};
use std::collections::VecDeque;

pub(super) struct Login {
    pub id: u64,
    pub account: Id,
    pub candidate: Candidate,
    pub username: Option<String>,
    pub once: Option<String>,
    exact: bool,
}

impl Login {
    pub fn identity(&self) -> Identity {
        let item = &self.candidate.reference;
        Identity {
            account: self.account,
            vault: item.vault.clone(),
            item: item.item.clone(),
        }
    }
}

#[derive(PartialEq, Eq)]
pub(super) struct Identity {
    pub account: Id,
    pub vault: String,
    item: String,
}

pub(super) struct Account {
    pub id: Id,
    pub name: String,
    pub opened: bool,
    pub partial: bool,
    pub problem: Option<&'static str>,
    pub next: Option<u64>,
    pub vaults: Vec<Vault>,
}

pub(super) enum Read {
    Open,
    More(u64),
    Names(Vec<ItemRef>),
    /// Asked for a list that a search has since replaced. Only a failure
    /// still counts.
    Dropped,
}

#[derive(Default)]
pub(super) struct List {
    pub accounts: Vec<Account>,
    pub rows: Vec<Login>,
    pub query: Option<String>,
    pub matching_vault: Option<String>,
    pub preferred: Option<(Id, String)>,
    pub queue: VecDeque<(Id, Read)>,
    pub reading: Option<(u64, Id, Read)>,
    sequence: u64,
}

impl List {
    pub fn new(settings: &PasswordSettings, preferred: Option<Id>) -> Self {
        let mut list = Self::default();
        for a in &settings.accounts {
            if settings.allowed.contains(&a.id) {
                list.accounts.push(Account {
                    id: a.id,
                    name: settings::name(a),
                    opened: false,
                    partial: false,
                    problem: None,
                    next: None,
                    vaults: vec![],
                });
                // Opening a chooser is not a request for every account. A
                // continuation may refresh only the previously selected one.
                if a.confirmed && (settings.allowed.len() == 1 || preferred == Some(a.id)) {
                    list.queue.push_back((a.id, Read::Open));
                }
            }
        }
        list
    }

    pub fn busy(&self) -> bool {
        self.reading.is_some() || !self.queue.is_empty()
    }

    pub fn complete(&self) -> bool {
        !self.busy()
            && !self.accounts.is_empty()
            && self
                .accounts
                .iter()
                .all(|a| a.opened && !a.partial && a.problem.is_none() && a.next.is_none())
    }

    pub fn unique_match(&self, id: Id, username: Option<&str>) -> Option<u64> {
        let account = self.accounts.iter().find(|a| a.id == id)?;
        if !account.opened || account.partial || account.problem.is_some() || account.next.is_some()
        {
            return None;
        }
        let mut found = None;
        for row in self.rows.iter().filter(|row| row.account == id) {
            if let Some(name) = username
                && row.username.as_deref()? != name
            {
                continue;
            }
            if row.once.is_some() || found.is_some() {
                return None;
            }
            found = Some(row.id);
        }
        found
    }

    pub fn account(&self, id: Id) -> &Account {
        self.accounts
            .iter()
            .find(|a| a.id == id)
            .expect("account from this panel")
    }

    /// Can run while accounts are still loading. Connected accounts answer
    /// first and the ones waiting to connect keep their turn.
    pub fn search(&mut self, query: Option<String>) {
        self.rows.clear();
        self.matching_vault = None;
        self.query = query;
        self.preferred = None;
        let waiting: Vec<_> = self
            .queue
            .drain(..)
            .filter(|(_, read)| matches!(read, Read::Open))
            .collect();
        for account in &mut self.accounts {
            account.next = None;
            if account.opened {
                self.queue.push_back((account.id, Read::More(0)));
            }
        }
        self.queue.extend(waiting);
        // A page or names in flight belong to the list this replaces. An
        // account that is connecting reads the new one when it opens.
        if let Some((_, _, read)) = &mut self.reading
            && !matches!(read, Read::Open)
        {
            *read = Read::Dropped;
        }
    }

    pub fn next_read(&mut self, url: &str) -> Option<(Id, Read, Request)> {
        let (id, read) = self.queue.pop_front()?;
        let request = match &read {
            Read::Open => Request::Open { url: url.into() },
            Read::More(cursor) => match &self.query {
                Some(q) => Request::Search {
                    query: q.clone(),
                    cursor: *cursor,
                },
                None => Request::Matches {
                    url: url.into(),
                    cursor: *cursor,
                },
            },
            Read::Names(items) => Request::Names(items.clone()),
            Read::Dropped => return None,
        };
        Some((id, read, request))
    }

    pub fn receive(
        &mut self,
        id: Id,
        read: Read,
        reply: Result<Reply, connector::Error>,
        dest: &Destination,
    ) {
        let Some(account) = self.accounts.iter_mut().find(|a| a.id == id) else {
            return;
        };
        self.matching_vault = None;
        match (read, reply) {
            (Read::Open, Ok(Reply::Opened { load, page })) => {
                account.opened = true;
                account.problem = None;
                account.partial = load.partial;
                account.vaults = load.vaults;
                if self.query.is_some() {
                    self.queue.push_front((id, Read::More(0)));
                } else {
                    self.add(id, page, dest);
                }
            }
            (Read::More(_), Ok(Reply::Page(page))) => self.add(id, page, dest),
            (Read::Names(items), Ok(Reply::Names(names))) if items.len() == names.len() => {
                for (item, name) in items.into_iter().zip(names) {
                    if let Some(row) = self
                        .rows
                        .iter_mut()
                        .find(|r| r.account == id && r.candidate.reference == item)
                    {
                        row.username = name;
                    }
                }
                if let Some((account, name)) = &self.preferred
                    && *account == id
                {
                    self.rows
                        .sort_by_key(|r| !(r.account == id && r.username.as_ref() == Some(name)));
                }
            }
            (Read::Names(_), _) => {
                self.queue
                    .retain(|(who, read)| *who != id || !matches!(read, Read::Names(_)));
            }
            (Read::Dropped, Ok(_)) => {}
            (_, error) => {
                account.problem = Some(problem(error.err().unwrap_or(connector::Error::Protocol)));
                account.next = None;
                // Nothing more is read for this account until the owner asks.
                // A second failure would only replace this reason.
                self.queue
                    .retain(|(who, read)| *who != id || matches!(read, Read::Open));
            }
        }
    }

    fn add(&mut self, id: Id, page: Results, dest: &Destination) {
        let Some(account) = self.accounts.iter_mut().find(|a| a.id == id) else {
            return;
        };
        account.next = page.next;
        let mut names = vec![];
        for candidate in page.items {
            if self.rows.len() >= 500 {
                account.partial = true;
                account.next = None;
                account.problem = Some("Narrow your search to see more logins.");
                break;
            }
            let item = &candidate.reference;
            if self.rows.iter().any(|r| {
                r.account == id
                    && r.candidate.reference.vault == item.vault
                    && r.candidate.reference.item == item.item
            }) {
                continue;
            }
            let exact = candidate
                .sites
                .iter()
                .any(|s| s.origin == dest.origin && policy::matches(s, dest));
            let once = if candidate.sites.iter().any(|s| policy::matches(s, dest)) {
                None
            } else if self.query.is_some()
                && let Some(origin) = policy::manual_origin(&candidate.sites, dest)
            {
                Some(origin)
            } else {
                continue;
            };
            self.sequence += 1;
            names.push(item.clone());
            self.rows.push(Login {
                id: self.sequence,
                account: id,
                candidate,
                username: None,
                once,
                exact,
            });
        }
        self.rows.sort_by(|a, b| {
            b.exact
                .cmp(&a.exact)
                .then_with(|| a.candidate.title.cmp(&b.candidate.title))
        });
        for batch in names.chunks(20).rev() {
            self.queue.push_front((id, Read::Names(batch.to_vec())));
        }
    }
}

pub(super) fn problem(error: connector::Error) -> &'static str {
    use connector::Error::*;
    match error {
        Protocol | Io => "The sign-in helper is unavailable. Check your Mellow Next installation.",
        // Another window, or a request stopped here, still holds the one
        // place for a 1Password prompt. Nothing was sent.
        Busy => BUSY,
        Unavailable => "Open 1Password and check that SDK integration is on.",
        Denied | Locked => {
            "Check the account name and unlock 1Password. Your organization may restrict access."
        }
        Timeout => "1Password didn’t respond in time.",
        Invalid => "Check the login and its fields in 1Password.",
        Stale => "The login changed. Refresh the list and choose it again.",
        UnknownOutcome => UNKNOWN,
    }
}
