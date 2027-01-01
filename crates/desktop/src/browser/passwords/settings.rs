use super::*;
use mellow_passwords::accounts::is_id;
use mellow_session::{PasswordAccess, PasswordAccount, PasswordCache, PasswordSettings};

#[derive(Clone, Debug)]
pub(in crate::browser) enum Screen {
    Settings,
    Space,
    Account(Id, Id),
    Remove(Id, Id),
    Exclusions,
    Cache,
    /// Accounts from 1Password CLI, and the one under review.
    Found,
    Review(u64, usize),
}

#[derive(Clone, Debug)]
pub(in crate::browser) enum Setting {
    Confirm(Id, Id),
    Remove(Id, Id),
    Access(String, Id, PasswordAccess),
    Suggestions(bool),
    Cache(PasswordCache),
    Forget,
    Include(String, String),
    Find,
    AddFound(u64, usize),
}

fn cache_label(cache: PasswordCache) -> &'static str {
    match cache {
        PasswordCache::Off => "Don’t remember",
        PasswordCache::Websites => "Websites only",
        PasswordCache::Usernames => "Websites and usernames",
    }
}

fn allowed_only(access: &PasswordAccess, id: Id) -> PasswordAccess {
    let mut ids = match access {
        PasswordAccess::Only(ids) => ids.clone(),
        _ => Default::default(),
    };
    if !ids.insert(id) {
        ids.remove(&id);
    }
    if ids.is_empty() {
        PasswordAccess::Off
    } else {
        PasswordAccess::Only(ids)
    }
}

#[cfg(test)]
mod tests {
    use super::{Id, PasswordAccess, allowed_only, label};
    #[test]
    fn choosing_one_account_does_not_grant_the_rest() {
        let a = Id::from_u128(1);
        let b = Id::from_u128(2);
        let first = allowed_only(&PasswordAccess::All, a);
        assert_eq!(first, allowed_only(&PasswordAccess::Off, a));
        assert_eq!(first, PasswordAccess::Only([a].into()));
        let both = allowed_only(&first, b);
        assert_eq!(allowed_only(&both, b), first);
        assert_eq!(allowed_only(&first, a), PasswordAccess::Off);
    }

    #[test]
    fn untrusted_names_cannot_reorder_chrome() {
        assert_eq!(label("Shop\u{202e}\nLogins"), "\u{2068}ShopLogins\u{2069}");
    }
}

fn settings(screen: Screen) -> Op {
    Op::Menu(Panel::PasswordSettings(screen))
}

fn account(settings: &PasswordSettings, id: Id, prior: Id) -> Option<&PasswordAccount> {
    settings
        .accounts
        .iter()
        .find(|a| a.id == id && a.revision == prior)
}

pub(super) fn name(account: &PasswordAccount) -> String {
    label(account.name.as_deref().unwrap_or("Account name missing"))
}

impl Browser {
    pub(in crate::browser) fn password_settings_header(&self, screen: &Screen) -> (String, String) {
        use Screen::*;
        let Ok(current) = self.core.password_settings(&self.sidebar.space_id) else {
            return (
                "1Password".into(),
                "Open and unlock an encrypted profile to set up 1Password.".into(),
            );
        };
        match *screen {
            Settings if !Worker::installed() => ("1Password".into(), "This version doesn’t include the 1Password helper. Use manual sign-in mode to fill a login.".into()),
            Settings => ("1Password".into(), "Fill and save logins with the 1Password app on this device. Choose which accounts this Space can use.".into()),
            Space => ("1Password in this Space".into(), "Choose all accounts or select individual accounts below. Turn this setting off to disconnect this Space.".into()),
            Exclusions => ("Never ask to save".into(), "Choose a site to allow save suggestions for it again in this Space.".into()),
            Cache => ("Remember hints on this device".into(), "Changing this setting clears hints in every Space on this device. Passwords and one-time codes are never cached.".into()),
            Found => self.found_header(),
            Review(ticket, index) => self.review_header(&current, ticket, index),
            Account(id, prior) | Remove(id, prior) => {
                let Some(a) = account(&current,id,prior) else {
                    return ("Account changed".into(), "Open 1Password settings again.".into());
                };
                if matches!(screen, Remove(..)) {
                    ("Remove account".into(), format!("Remove {} from Mellow Next on your synced devices? Your logins stay in 1Password.", name(a)))
                } else if a.name.as_deref().is_some_and(is_id) {
                    (name(a), "This is a 1Password account ID. To see which account it is for, go back and choose Find accounts…. Check the email address and sign-in address before using it on this device.".into())
                } else {
                    (name(a), "Check the account name against the 1Password sidebar before using it on this device.".into())
                }
            }
        }
    }

    pub(in crate::browser) fn password_settings_items(&self, screen: &Screen) -> Vec<Entry> {
        use Screen::*;
        let back = Entry::new("arrow-left", "Back to 1Password", settings(Settings));
        let space = &self.sidebar.space_id;
        let Ok(current) = self.core.password_settings(space) else {
            return vec![Entry::new(
                "arrow-left",
                "Back to Settings",
                Op::Menu(Panel::Settings),
            )];
        };
        let mut rows = vec![];
        match *screen {
            Settings => {
                if !self.core.is_isolated() {
                    for a in &current.accounts {
                        let hint = if a.confirmed {
                            "On this device"
                        } else {
                            "Check name"
                        };
                        rows.push(
                            Entry::new("key-round", name(a), settings(Account(a.id, a.revision)))
                                .hint(hint)
                                .spoken(),
                        );
                    }
                    if Worker::installed() {
                        rows.push(find::row());
                    }
                    if Worker::installed() && current.accounts.len() < find::MOST {
                        rows.push(Entry::new(
                            "plus",
                            "Add account by name…",
                            Op::Sheet(Sheet::PasswordAccount(None)),
                        ));
                    }
                }
                let access = match current.access {
                    PasswordAccess::All => "All accounts",
                    PasswordAccess::Off => "Off",
                    PasswordAccess::Only(_) => "Selected accounts",
                };
                rows.push(
                    Entry::new("layers", "1Password in this Space", settings(Space))
                        .gap()
                        .hint(access)
                        .spoken(),
                );
                if current.suggest_saves || Worker::installed() {
                    rows.push(
                        Entry::new(
                            "key-round",
                            "Ask to save logins after I sign in",
                            Op::ConfigurePasswords(Setting::Suggestions(!current.suggest_saves)),
                        )
                        .switch(current.suggest_saves),
                    );
                }
                if !current.exclusions.is_empty() {
                    rows.push(
                        Entry::new("list-filter", "Never ask to save", settings(Exclusions))
                            .hint(current.exclusions.len().to_string()),
                    );
                }
                rows.push(
                    Entry::new(
                        "key-round",
                        "Remember hints on this device",
                        settings(Cache),
                    )
                    .hint(cache_label(current.cache))
                    .spoken(),
                );
                rows.push(
                    Entry::new("x", "Forget now", Op::ConfigurePasswords(Setting::Forget))
                        .note("Disconnect and clear this Space’s hints")
                        .spoken()
                        .gap(),
                );
                rows.push(Entry::new(
                    "arrow-left",
                    "Back to Settings",
                    Op::Menu(Panel::Settings),
                ));
            }
            Cache => {
                for (choice, note) in [
                    (PasswordCache::Off, "Choose an account with no saved hints."),
                    (
                        PasswordCache::Websites,
                        "See which accounts might match a site without showing usernames.",
                    ),
                    (
                        PasswordCache::Usernames,
                        "Choose an account by username before connecting it. Anyone using this unlocked profile can see those names.",
                    ),
                ] {
                    rows.push(
                        Entry::new(
                            "key-round",
                            cache_label(choice),
                            Op::ConfigurePasswords(Setting::Cache(choice)),
                        )
                        .note(note)
                        .radio(current.cache == choice)
                        .spoken(),
                    );
                }
                rows.push(back.gap());
            }
            Account(id, prior) | Remove(id, prior) if !self.core.is_isolated() => {
                let Some(a) = account(&current, id, prior) else {
                    return vec![back];
                };
                rows.push(Entry::new("x", "Cancel", settings(Settings)));
                if matches!(screen, Remove(..)) {
                    rows.push(
                        Entry::new(
                            "trash-2",
                            "Remove account",
                            Op::ConfigurePasswords(Setting::Remove(id, prior)),
                        )
                        .danger(),
                    );
                } else {
                    if !a.confirmed && a.name.is_some() {
                        rows.push(Entry::new(
                            "check",
                            "Use this account on this device",
                            Op::ConfigurePasswords(Setting::Confirm(id, prior)),
                        ));
                    }
                    rows.push(Entry::new(
                        "pencil",
                        "Rename account…",
                        Op::Sheet(Sheet::PasswordAccount(Some((id, prior)))),
                    ));
                    rows.push(
                        Entry::new("trash-2", "Remove account…", settings(Remove(id, prior)))
                            .danger(),
                    );
                }
            }
            Space => {
                let set = |access| {
                    Op::ConfigurePasswords(Setting::Access(space.clone(), current.revision, access))
                };
                rows.push(
                    Entry::new("", "Off", set(PasswordAccess::Off))
                        .radio(current.access == PasswordAccess::Off),
                );
                rows.push(
                    Entry::new("", "All accounts", set(PasswordAccess::All))
                        .radio(current.access == PasswordAccess::All),
                );
                for a in &current.accounts {
                    let checked =
                        matches!(&current.access, PasswordAccess::Only(ids) if ids.contains(&a.id));
                    rows.push(
                        Entry::new(
                            "key-round",
                            name(a),
                            set(allowed_only(&current.access, a.id)),
                        )
                        .note("Selected accounts only")
                        .spoken()
                        .switch(checked),
                    );
                }
                rows.push(back.gap());
            }
            Exclusions => {
                for key in &current.exclusions {
                    rows.push(
                        Entry::new(
                            "plus",
                            label(key.trim_start_matches('=')),
                            Op::ConfigurePasswords(Setting::Include(space.clone(), key.clone())),
                        )
                        .hint("Allow"),
                    );
                }
                rows.push(back.gap());
            }
            Found if !self.core.is_isolated() => return self.found_items(&current),
            Review(ticket, index) if !self.core.is_isolated() => {
                return self.review_items(&current, ticket, index);
            }
            _ => rows.push(back),
        }
        rows
    }

    pub(in crate::browser) fn configure_passwords(&mut self, setting: Setting, at: Pos) {
        let space_owned = self.sidebar.space_id.clone();
        let space = &space_owned;
        let Ok(current) = self.core.password_settings(space) else {
            return;
        };
        let mut screen = Screen::Settings;
        let result = match setting {
            Setting::Confirm(id, prior) if !self.core.is_isolated() => {
                self.core.confirm_password_account(id, prior)
            }
            Setting::Remove(id, prior) if !self.core.is_isolated() => {
                self.core.remove_password_account(id, prior)
            }
            Setting::Find if !self.core.is_isolated() && Worker::installed() => {
                screen = Screen::Found;
                self.find_accounts();
                Ok(())
            }
            Setting::AddFound(ticket, index) if !self.core.is_isolated() => {
                self.add_found(ticket, index)
            }
            Setting::Access(expected, prior, access) if &expected == space => {
                screen = Screen::Space;
                self.core.set_password_access(space, prior, access)
            }
            Setting::Cache(mode) => {
                screen = Screen::Cache;
                self.stop_offers();
                self.passwords.forget();
                self.core.set_password_cache(mode)
            }
            Setting::Suggestions(on) => self.core.set_password_suggestions(on),
            Setting::Forget => {
                self.stop_offers();
                self.passwords.forget();
                let mut result = Ok(());
                for account in current
                    .accounts
                    .iter()
                    .filter(|a| a.confirmed && current.allowed.contains(&a.id))
                {
                    result = result.and(self.core.clear_password_hints(space, account.id));
                }
                result
            }
            Setting::Include(expected, key)
                if &expected == space && current.exclusions.contains(&key) =>
            {
                screen = Screen::Exclusions;
                self.core.set_password_save_excluded_key(space, &key, false)
            }
            _ => return,
        };
        if result.is_err() {
            self.tell("Couldn’t change your 1Password settings. Check the account and try again.");
        }
        self.popup(Panel::PasswordSettings(screen), at);
    }

    pub(in crate::browser) fn account_edit(&self, prior: Option<(Id, Id)>) -> Option<String> {
        if self.core.is_isolated() {
            return None;
        }
        let current = self.core.password_settings(&self.sidebar.space_id).ok()?;
        Some(match prior {
            Some((id, rev)) => account(&current, id, rev)?.name.clone().unwrap_or_default(),
            None => String::new(),
        })
    }

    pub(in crate::browser) fn submit_account(
        &mut self,
        prior: Option<(Id, Id)>,
        text: String,
        at: Pos,
    ) {
        if self.core.is_isolated() {
            return;
        }
        let name = Some(text);
        let result = match prior {
            Some((id, rev)) => self.core.rename_password_account(id, rev, name),
            None => self.core.add_password_account(name).map(|_| ()),
        };
        if result.is_ok() {
            self.popup(Panel::PasswordSettings(Screen::Settings), at);
        } else {
            self.tell("Couldn’t save the account. Check that the name is unique and no longer than 120 characters.");
        }
    }
}
