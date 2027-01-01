//! Account selectors belong to the ordinary stream. Space policy references
//! random Mellow IDs only, including when that Space has its own stream.
use crate::{Conflict, Field, HOME, Id, Model, Revision};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

pub const PASSWORD_ACCOUNT_LIMIT: usize = 8;
pub const PASSWORD_EXCLUSION_LIMIT: usize = 500;

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PasswordSelector {
    pub name: Option<String>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum PasswordAccess {
    Off,
    All,
    Only(BTreeSet<Id>),
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SpacePasswords {
    /// None means All for ordinary Spaces and Off for separate streams.
    pub access: Field<Option<PasswordAccess>>,
    /// False keeps the revision of a cleared exclusion.
    pub exclusions: BTreeMap<String, Field<bool>>,
}

impl Default for SpacePasswords {
    fn default() -> Self {
        Self {
            access: Field::new(None, HOME),
            exclusions: BTreeMap::new(),
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub enum PasswordEdit {
    Account {
        id: Id,
        prior: Option<Revision>,
        /// None permanently retires the ID, even from offline allowlists.
        selector: Option<PasswordSelector>,
    },
    Access {
        space: Id,
        prior: Revision,
        access: PasswordAccess,
    },
    Exclusion {
        space: Id,
        site: String,
        prior: Option<Revision>,
        excluded: bool,
    },
}

fn valid_site(key: &str) -> bool {
    let exact = key.strip_prefix('=');
    mellow_address::filtering::valid_host(exact.unwrap_or(key), exact.is_some())
}

fn account_id(id: &Id) -> bool {
    id.get_version() == Some(uuid::Version::Random) && id.get_variant() == uuid::Variant::RFC4122
}

impl PasswordAccess {
    fn valid(&self) -> bool {
        match self {
            Self::Only(ids) => {
                !ids.is_empty() && ids.len() <= PASSWORD_ACCOUNT_LIMIT && ids.iter().all(account_id)
            }
            _ => true,
        }
    }
}

impl SpacePasswords {
    pub fn is_default(&self) -> bool {
        self.access.value.is_none() && self.access.revision.is_nil() && self.exclusions.is_empty()
    }

    fn valid(&self) -> bool {
        self.access.value.is_none() == self.access.revision.is_nil()
            && self.access.value.as_ref().is_none_or(PasswordAccess::valid)
            && self.exclusions.values().filter(|f| f.value).count() <= PASSWORD_EXCLUSION_LIMIT
            && self
                .exclusions
                .iter()
                .all(|(site, f)| !f.revision.is_nil() && valid_site(site))
    }
}

fn valid_accounts(accounts: &BTreeMap<Id, Field<Option<PasswordSelector>>>) -> bool {
    let mut names = BTreeSet::new();
    accounts.iter().all(|(id, field)| {
        account_id(id)
            && !field.revision.is_nil()
            && field.value.as_ref().is_none_or(|selector| {
                names.len() < PASSWORD_ACCOUNT_LIMIT
                    && selector.name.as_ref().is_none_or(|name| {
                        !name.is_empty()
                            && name.trim() == name
                            && name.chars().count() <= 120
                            && !name.chars().any(mellow_address::unsafe_text)
                    })
                    && names.insert(selector.name.as_deref().map(str::to_lowercase))
            })
    })
}

impl Model {
    pub(super) fn valid_passwords(&self) -> bool {
        valid_accounts(&self.password_accounts) && self.spaces.values().all(|s| s.passwords.valid())
    }

    pub(super) fn edit_passwords(
        &mut self,
        rev: Revision,
        edit: &PasswordEdit,
    ) -> Result<(), Conflict> {
        match edit {
            PasswordEdit::Account {
                id,
                prior,
                selector,
            } => {
                let current = self.password_accounts.get(id);
                if current.map(|f| f.revision) != *prior
                    || current.is_some_and(|f| f.value.is_none())
                {
                    return Err(Conflict::Stale);
                }
                if current.is_none() && selector.is_none() {
                    return Err(Conflict::Missing);
                }
                let mut next = self.password_accounts.clone();
                next.insert(*id, Field::new(selector.clone(), rev));
                if !valid_accounts(&next) {
                    return Err(Conflict::Invalid);
                }
                self.password_accounts = next;
            }
            PasswordEdit::Access {
                space,
                prior,
                access,
            } => {
                let settings = &mut self
                    .spaces
                    .get_mut(space)
                    .ok_or(Conflict::Missing)?
                    .passwords;
                let access = match access {
                    PasswordAccess::Only(ids) if ids.is_empty() => PasswordAccess::Off,
                    value if value.valid() => value.clone(),
                    _ => return Err(Conflict::Invalid),
                };
                settings.access.replace(Some(access), *prior, rev)?;
            }
            PasswordEdit::Exclusion {
                space,
                site,
                prior,
                excluded,
            } => {
                let sites = &mut self
                    .spaces
                    .get_mut(space)
                    .ok_or(Conflict::Missing)?
                    .passwords
                    .exclusions;
                let current = sites.get(site);
                if current.map(|f| f.revision) != *prior {
                    return Err(Conflict::Stale);
                }
                if !valid_site(site)
                    || (!excluded && current.is_none())
                    || (*excluded
                        && !current.is_some_and(|f| f.value)
                        && sites.values().filter(|f| f.value).count() >= PASSWORD_EXCLUSION_LIMIT)
                {
                    return Err(Conflict::Invalid);
                }
                sites.insert(site.clone(), Field::new(*excluded, rev));
            }
        }
        Ok(())
    }
}
