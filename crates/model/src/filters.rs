//! Filter preferences are part of the encrypted model. Downloaded lists and compiled files stay local.
use crate::{Conflict, Field, HOME, Id, Model, Revision};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Filters {
    /// Default true.
    pub enabled: Field<bool>,
    /// Only differences from the catalogue default. The key is `Entry::id`.
    pub lists: BTreeMap<String, Field<bool>>,
    /// A removed source stays as None, so an old edit cannot revive it.
    pub sources: BTreeMap<Id, Field<Option<ListSource>>>,
    /// One record per line, in display order.
    pub rules: Vec<RuleLine>,
    /// Default false.
    pub rules_trusted: Field<bool>,
    /// The key is a registrable domain, or `=host` for one exact host.
    /// Some(false) is off, Some(true) is on, None is cleared.
    pub sites: BTreeMap<String, Field<Option<bool>>>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ListSource {
    pub url: String,
    pub title: String,
    pub trusted: bool,
    pub on: bool,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct RuleLine {
    pub id: Id,
    pub text: String,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum FilterEdit {
    Enabled {
        prior: Revision,
        on: bool,
    },
    /// None follows the global switch.
    Space {
        id: Id,
        prior: Revision,
        on: Option<bool>,
    },
    List {
        id: String,
        prior: Option<Revision>,
        on: bool,
    },
    Source {
        id: Id,
        prior: Option<Revision>,
        source: Option<ListSource>,
    },
    Site {
        site: String,
        prior: Option<Revision>,
        on: Option<bool>,
    },
    Rules {
        remove: Vec<Id>,
        add: Vec<RuleLine>,
        after: Option<Id>,
    },
    RulesTrusted {
        prior: Revision,
        on: bool,
    },
}

impl Default for Filters {
    fn default() -> Self {
        Self {
            enabled: Field::new(true, HOME),
            lists: BTreeMap::new(),
            sources: BTreeMap::new(),
            rules: vec![],
            rules_trusted: Field::new(false, HOME),
            sites: BTreeMap::new(),
        }
    }
}

pub(super) fn inherit() -> Field<Option<bool>> {
    Field::new(None, HOME)
}

pub(super) fn inherited(field: &Field<Option<bool>>) -> bool {
    *field == inherit()
}

impl Filters {
    pub(super) fn is_default(&self) -> bool {
        self == &Self::default()
    }

    pub(super) fn valid(&self) -> bool {
        let mut ids = BTreeSet::new();
        let mut bytes = self.rules.len().saturating_sub(1);
        self.rules.iter().all(|line| {
            bytes += line.text.len();
            bytes <= 48 * 1024
                && line.text.len() <= 4096
                && !line.text.contains(['\n', '\r', '\0'])
                && !line.id.is_nil()
                && ids.insert(line.id)
        }) && self.sources.values().filter(|s| s.value.is_some()).count() <= 64
            && self.sources.iter().all(|(id, field)| {
                !id.is_nil()
                    && field.value.as_ref().is_none_or(|s| {
                        crate::valid_title(&s.title)
                            && mellow_address::parse_web(&s.url)
                                .is_some_and(|url| url.scheme() == "https")
                    })
            })
            && self.sites.values().filter(|s| s.value.is_some()).count() <= 2000
            && self.sites.keys().all(|key| {
                mellow_address::filtering::valid_host(
                    key.strip_prefix('=').unwrap_or(key),
                    key.starts_with('='),
                )
            })
    }
}

// A concurrent edit choosing the same value has already succeeded. Preserve
// its revision so the next edit from that stream can still refer to it.
fn set<T: PartialEq>(
    field: &mut Field<T>,
    prior: Revision,
    value: T,
    rev: Revision,
) -> Result<(), Conflict> {
    if field.revision != prior && field.value == value {
        return Ok(());
    }
    field.replace(value, prior, rev)
}

fn put<K: Ord, T: PartialEq>(
    map: &mut BTreeMap<K, Field<T>>,
    key: K,
    prior: Option<Revision>,
    value: T,
    rev: Revision,
) -> Result<(), Conflict> {
    let current = map.get(&key);
    if current.map(|f| f.revision) != prior {
        return if current.is_some_and(|f| f.value == value) {
            Ok(())
        } else {
            Err(Conflict::Stale)
        };
    }
    map.insert(key, Field::new(value, rev));
    Ok(())
}

impl Model {
    pub(super) fn edit_filters(
        &mut self,
        rev: Revision,
        edit: &FilterEdit,
    ) -> Result<(), Conflict> {
        let mut next = self.filters.clone();
        match edit {
            FilterEdit::Enabled { prior, on } => set(&mut next.enabled, *prior, *on, rev)?,
            FilterEdit::RulesTrusted { prior, on } => {
                set(&mut next.rules_trusted, *prior, *on, rev)?
            }
            FilterEdit::Space { id, prior, on } => {
                let space = self.spaces.get_mut(id).ok_or(Conflict::Missing)?;
                return set(&mut space.filters, *prior, *on, rev);
            }
            FilterEdit::List { id, prior, on } => {
                put(&mut next.lists, id.clone(), *prior, *on, rev)?
            }
            FilterEdit::Site { site, prior, on } => {
                put(&mut next.sites, site.clone(), *prior, *on, rev)?
            }
            FilterEdit::Source { id, prior, source } => {
                put(&mut next.sources, *id, *prior, source.clone(), rev)?
            }
            FilterEdit::Rules { remove, add, after } => {
                let removed: BTreeSet<_> = remove.iter().copied().collect();
                next.rules.retain(|line| !removed.contains(&line.id));
                // A concurrent replacement already removed the old line.
                // Insert both new lines even if their anchor is gone.
                let at = after
                    .and_then(|id| next.rules.iter().position(|line| line.id == id))
                    .map_or(0, |i| i + 1);
                next.rules.splice(at..at, add.iter().cloned());
            }
        }
        if !next.valid() {
            return Err(Conflict::Invalid);
        }
        self.filters = next;
        Ok(())
    }
}
