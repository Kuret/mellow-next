//! Filter edits of this device that lost to another one. They appear in the
//! same review as names and positions, and stay inside this Space's session.
use super::{DONE, Done, RULES_LIMIT, rule_bytes};
use crate::{EditReview, LabError, Session};
use mellow_filters::catalog;
use mellow_model::{Command, Conflict, FilterEdit, Id, ListSource, Model};
use mellow_sync::LostEdit;
use std::collections::BTreeSet;

const LIMIT: usize = 100;

#[derive(Eq, Ord, PartialEq, PartialOrd)]
enum Key<'a> {
    Enabled,
    Trusted,
    Space(Id),
    List(&'a str),
    Source(Id),
    Site(&'a str),
    Rules(Id),
}

/// The newest losing edit of each setting. Every set of rules counts.
fn candidates(lost: &[LostEdit]) -> impl Iterator<Item = (&LostEdit, &FilterEdit)> {
    let mut seen = BTreeSet::new();
    lost.iter()
        .rev()
        .filter_map(|entry| match &entry.command {
            Command::Filter(edit) => Some((entry, edit)),
            _ => None,
        })
        .filter(move |(entry, edit)| {
            seen.insert(match edit {
                FilterEdit::Enabled { .. } => Key::Enabled,
                FilterEdit::RulesTrusted { .. } => Key::Trusted,
                FilterEdit::Space { id, .. } => Key::Space(*id),
                FilterEdit::List { id, .. } => Key::List(id),
                FilterEdit::Source { id, .. } => Key::Source(*id),
                FilterEdit::Site { site, .. } => Key::Site(site),
                FilterEdit::Rules { .. } => Key::Rules(entry.op),
            })
        })
        .take(LIMIT)
}

fn on(value: bool) -> &'static str {
    if value { "On" } else { "Off" }
}

fn source(value: Option<&ListSource>) -> String {
    match value {
        None => "Removed".into(),
        Some(s) => format!(
            "{} · {} · {} · {}",
            s.title,
            s.url,
            if s.trusted { "Trusted" } else { "Standard" },
            on(s.on)
        ),
    }
}

fn review(
    model: &Model,
    space: Id,
    entry: &LostEdit,
    edit: &FilterEdit,
) -> Option<(EditReview, Command)> {
    let filters = &model.filters;
    let (kind, current, mine, revision, edit) = match edit {
        FilterEdit::Enabled { on: mine, .. } => {
            let field = &filters.enabled;
            (
                "Blocking",
                on(field.value).to_owned(),
                on(*mine).to_owned(),
                Some(field.revision),
                FilterEdit::Enabled {
                    prior: field.revision,
                    on: *mine,
                },
            )
        }
        FilterEdit::RulesTrusted { on: mine, .. } => {
            let field = &filters.rules_trusted;
            (
                "Trusted rules",
                on(field.value).to_owned(),
                on(*mine).to_owned(),
                Some(field.revision),
                FilterEdit::RulesTrusted {
                    prior: field.revision,
                    on: *mine,
                },
            )
        }
        FilterEdit::Space { id, on: mine, .. } if *id == space => {
            let field = &model.spaces.get(id)?.filters;
            let label = |value: Option<bool>| value.map_or("Follow every Space", on).to_owned();
            (
                "Blocking in this Space",
                label(field.value),
                label(*mine),
                Some(field.revision),
                FilterEdit::Space {
                    id: *id,
                    prior: field.revision,
                    on: *mine,
                },
            )
        }
        FilterEdit::Space { .. } => return None,
        FilterEdit::List { id, on: mine, .. } => {
            let known = catalog().iter().find(|entry| entry.id == *id);
            let field = filters.lists.get(id);
            let value = field.map(|f| f.value).or(known.map(|entry| entry.on))?;
            let name = known.map_or(id.as_str(), |entry| entry.name.as_str());
            (
                "Filter list",
                format!("{name} · {}", on(value)),
                format!("{name} · {}", on(*mine)),
                field.map(|f| f.revision),
                FilterEdit::List {
                    id: id.clone(),
                    prior: field.map(|f| f.revision),
                    on: *mine,
                },
            )
        }
        FilterEdit::Source {
            id, source: mine, ..
        } => {
            let field = filters.sources.get(id);
            let value = field.and_then(|f| f.value.as_ref());
            (
                "Filter list",
                source(value),
                source(mine.as_ref()),
                field.map(|f| f.revision),
                FilterEdit::Source {
                    id: *id,
                    prior: field.map(|f| f.revision),
                    source: mine.clone(),
                },
            )
        }
        FilterEdit::Site { site, on: mine, .. } => {
            let field = filters.sites.get(site);
            let name = match site.strip_prefix('=') {
                Some(host) => format!("Only {host}"),
                None => site.clone(),
            };
            let label =
                |value: Option<bool>| format!("{name} · {}", value.map_or("No site setting", on));
            (
                "Blocking on a site",
                label(field.and_then(|f| f.value)),
                label(*mine),
                field.map(|f| f.revision),
                FilterEdit::Site {
                    site: site.clone(),
                    prior: field.map(|f| f.revision),
                    on: *mine,
                },
            )
        }
        FilterEdit::Rules { remove, add, .. } => {
            // Lines never lose a race. They only stop fitting beside what
            // other devices added, or belong to an identifier in use.
            if entry.reason != Conflict::Invalid {
                return None;
            }
            let present: BTreeSet<_> = filters.rules.iter().map(|line| line.id).collect();
            let remove: Vec<_> = (remove.iter().copied())
                .filter(|id| present.contains(id))
                .collect();
            let add: Vec<_> = (add.iter().filter(|line| !present.contains(&line.id)))
                .cloned()
                .collect();
            if remove.is_empty() && add.is_empty() {
                return None;
            }
            let used = rule_bytes(&filters.rules).div_ceil(1024);
            let mut mine = match add.len() {
                1 => "1 line from this device".to_owned(),
                count => format!("{count} lines from this device"),
            };
            for line in add.iter().take(3) {
                mine.push('\n');
                mine.extend(line.text.chars().take(80));
            }
            (
                "My rules",
                format!("{used} of {} KB in use", RULES_LIMIT / 1024),
                mine,
                None,
                FilterEdit::Rules {
                    remove,
                    add,
                    after: filters.rules.last().map(|line| line.id),
                },
            )
        }
    };
    if current == mine {
        return None;
    }
    let command = Command::Filter(edit);
    let blocked = (model.clone().apply(Id::new_v4(), &command).is_err()).then(|| {
        "There is no room for this change. Remove other rules, sites or lists first.".into()
    });
    Some((
        EditReview {
            token: entry.op.to_string(),
            space: space.to_string(),
            revision: revision.map(|id| id.to_string()).unwrap_or_default(),
            kind: kind.into(),
            current,
            mine,
            blocked,
        },
        command,
    ))
}

pub(crate) fn reviews(session: &Session, space: Id) -> Vec<EditReview> {
    session
        .client
        .review_lost(DONE, |model, lost, done: &Done| {
            if !model.spaces.contains_key(&space) {
                return vec![];
            }
            candidates(lost)
                .filter(|(entry, _)| !done.0.contains(&entry.op))
                .filter_map(|(entry, edit)| Some(review(model, space, entry, edit)?.0))
                .collect()
        })
        .unwrap_or_default()
}

/// None when this is not about a filter edit.
pub(crate) fn resolve(
    session: &Session,
    space: Id,
    choice: &EditReview,
    use_mine: bool,
) -> Option<Result<(), LabError>> {
    let token: Id = choice.token.parse().ok()?;
    let ours = session.client.review_lost(DONE, |_, lost, _: &Done| {
        candidates(lost).any(|(entry, _)| entry.op == token)
    });
    if !ours.unwrap_or(false) {
        return None;
    }
    let result = session
        .client
        .resolve_lost(DONE, |model, lost, done: &mut Done| {
            if done.0.contains(&token) || !model.spaces.contains_key(&space) {
                return Err(LabError::Changed.into());
            }
            // Rebuild the command from the encrypted log, never from a dialog.
            let (current, command) = candidates(lost)
                .find(|(entry, _)| entry.op == token)
                .and_then(|(entry, edit)| review(model, space, entry, edit))
                .ok_or(LabError::Changed)?;
            if current != *choice || (use_mine && current.blocked.is_some()) {
                return Err(LabError::Changed.into());
            }
            done.add(token);
            Ok(use_mine.then_some(command))
        });
    Some(result.map_err(|error| error.downcast().unwrap_or(LabError::Save)))
}
