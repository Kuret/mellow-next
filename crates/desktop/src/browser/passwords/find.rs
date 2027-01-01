//! The account chooser in settings. The list lives only as long as its panel.
//! Just the ID of the account that a person confirms is saved.
use super::settings::{Screen, Setting};
#[cfg(test)]
use super::tests::find::Search;
use super::*;
#[cfg(not(test))]
use mellow_passwords::accounts::Search;
use mellow_passwords::accounts::{Account, Accounts, Problem};
use mellow_session::{LabError, PasswordAccount};

/// The model refuses more accounts than this.
pub(super) const MOST: usize = 8;

#[derive(Default)]
pub(super) enum Finder {
    #[default]
    Idle,
    Waiting(Search),
    /// The ticket keeps a click on an earlier list from choosing from this one.
    Ready(u64, Accounts),
    Failed(Problem),
}

impl Finder {
    fn account(&self, ticket: u64, index: usize) -> Option<&Account> {
        match self {
            Self::Ready(current, found) if *current == ticket => found.list.get(index),
            _ => None,
        }
    }
}

fn open(screen: Screen) -> Op {
    Op::Menu(Panel::PasswordSettings(screen))
}

fn find(label: &str) -> Entry {
    Entry::new("search", label, Op::ConfigurePasswords(Setting::Find))
}

/// The row in settings that starts a search.
pub(super) fn row() -> Entry {
    find("Find accounts…")
        .note("Lists the 1Password accounts on this device")
        .spoken()
}

impl Browser {
    pub(super) fn found_header(&self) -> (String, String) {
        let text = match &self.passwords.finder {
            Finder::Idle => "The list was cleared. Choose Find again to see your accounts.",
            Finder::Waiting(_) => {
                "Looking for accounts with 1Password CLI. If 1Password asks for approval, check the request before you approve it."
            }
            Finder::Failed(Problem::Missing) => {
                "Mellow Next couldn’t find 1Password CLI in its usual location. Install it there, or choose Add account by name… instead."
            }
            Finder::Failed(Problem::Busy) => BUSY,
            Finder::Failed(Problem::Timeout) => {
                "1Password CLI took too long to respond. Unlock 1Password and try again, or choose Add account by name… instead."
            }
            Finder::Failed(Problem::Failed) => {
                "1Password CLI couldn’t list your accounts. Try again, or choose Add account by name… instead."
            }
            Finder::Ready(_, found) => match (found.list.is_empty(), found.skipped) {
                (true, false) => {
                    "1Password CLI has no accounts on this device. Choose Add account by name… instead."
                }
                (true, true) => {
                    "None of your accounts can be added from this list. Choose Add account by name… instead."
                }
                (false, skipped) => {
                    let mut text = String::from(
                        "Choose an account to see what will be saved. Closing this panel clears the list.",
                    );
                    if skipped {
                        text.push_str(" Some accounts can’t be added from this list. Choose Add account by name… for those.");
                    }
                    return ("Find accounts".into(), text);
                }
            },
        };
        ("Find accounts".into(), text.into())
    }

    pub(super) fn found_items(&self, current: &PasswordSettings) -> Vec<Entry> {
        // This row stays first while the list arrives, so the highlight and
        // a late Enter don't land on an account.
        let mut rows = vec![Entry::new(
            "arrow-left",
            "Back to 1Password",
            open(Screen::Settings),
        )];
        match &self.passwords.finder {
            Finder::Waiting(_) => return rows,
            Finder::Ready(ticket, found) => {
                for (index, account) in found.list.iter().enumerate() {
                    let saved = saved_as(current, &account.id);
                    let op = match saved {
                        Some(a) => Screen::Account(a.id, a.revision),
                        None => Screen::Review(*ticket, index),
                    };
                    rows.push(
                        Entry::new("key-round", label(&account.email), open(op))
                            .note(label(&account.address))
                            .hint(if saved.is_some() { "Added" } else { "" })
                            .spoken(),
                    );
                }
            }
            Finder::Idle | Finder::Failed(_) => {}
        }
        rows.push(find("Find again").gap());
        if current.accounts.len() < MOST {
            rows.push(Entry::new(
                "plus",
                "Add account by name…",
                Op::Sheet(Sheet::PasswordAccount(None)),
            ));
        }
        rows
    }

    pub(super) fn review_header(
        &self,
        current: &PasswordSettings,
        ticket: u64,
        index: usize,
    ) -> (String, String) {
        let Some(account) = self.passwords.finder.account(ticket, index) else {
            return self.found_header();
        };
        if current.accounts.len() >= MOST {
            return (
                "Use this account on this device?".into(),
                format!("You can add up to {MOST} accounts. Remove one first."),
            );
        }
        (
            "Use this account on this device?".into(),
            format!(
                "Email address: {}\nSign-in address: {}\nAccount ID: {}\n\nMellow Next saves only this account ID. If you use sync, the ID syncs to your other devices in encrypted form. The email address and sign-in address aren’t saved.",
                label(&account.email),
                label(&account.address),
                account.id,
            ),
        )
    }

    pub(super) fn review_items(
        &self,
        current: &PasswordSettings,
        ticket: u64,
        index: usize,
    ) -> Vec<Entry> {
        let mut rows = vec![Entry::new(
            "arrow-left",
            "Back to accounts",
            open(Screen::Found),
        )];
        if let Some(account) = self.passwords.finder.account(ticket, index)
            && current.accounts.len() < MOST
            && saved_as(current, &account.id).is_none()
        {
            rows.push(Entry::new(
                "check",
                "Use this account on this device",
                Op::ConfigurePasswords(Setting::AddFound(ticket, index)),
            ));
        }
        rows
    }

    pub(super) fn find_accounts(&mut self) {
        // Settle the scope first. A change of scope clears the list.
        self.sync_password_scope();
        // Stop an earlier search before the next one starts.
        self.passwords.finder = Finder::Idle;
        self.passwords.finder = match Search::start() {
            Ok(search) => Finder::Waiting(search),
            Err(problem) => Finder::Failed(problem),
        };
    }

    /// Choosing and reviewing an account here confirms it for this device.
    /// Other devices still ask.
    pub(super) fn add_found(&mut self, ticket: u64, index: usize) -> Result<(), LabError> {
        let id = self
            .passwords
            .finder
            .account(ticket, index)
            .map(|a| a.id.clone())
            .ok_or(LabError::Changed)?;
        self.passwords.finder = Finder::Idle;
        let added = self.core.add_password_account(Some(id))?;
        let current = self.core.password_settings(&self.sidebar.space_id)?;
        let account = current
            .accounts
            .iter()
            .find(|a| a.id == added)
            .ok_or(LabError::Changed)?;
        self.core.confirm_password_account(added, account.revision)
    }

    pub(super) fn poll_finder(&mut self) -> bool {
        if matches!(self.passwords.finder, Finder::Idle) {
            return false;
        }
        if !matches!(
            self.menu,
            Some((
                Panel::PasswordSettings(Screen::Found | Screen::Review(..)),
                _
            ))
        ) {
            self.passwords.finder = Finder::Idle;
            return false;
        }
        let Finder::Waiting(search) = &self.passwords.finder else {
            return false;
        };
        let Some(result) = search.try_recv() else {
            return false;
        };
        self.passwords.finder = match result {
            Ok(found) => Finder::Ready(self.passwords.next(), found),
            Err(problem) => Finder::Failed(problem),
        };
        true
    }
}

fn saved_as<'a>(current: &'a PasswordSettings, id: &str) -> Option<&'a PasswordAccount> {
    current
        .accounts
        .iter()
        .find(|a| a.name.as_deref() == Some(id))
}
