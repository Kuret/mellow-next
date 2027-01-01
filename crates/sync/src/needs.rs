//! What a reader must understand before it may use a saved model.
//!
//! Readers skip a field they don't know. For a model that is silent loss:
//! the reader would work without the setting, and later save or share its
//! copy without it. A model that holds more than the first format is
//! therefore saved as `{"needs": [...], "saved": ...}`. A build from before
//! this form finds no model there and refuses it. Later builds refuse every
//! need that they don't know. Without needs, the saved bytes stay as they
//! always were.
//!
//! For a new kind of setting, add a name to `KNOWN` and to `of`, in the
//! same release that can first write the setting.
use crate::Key;
use anyhow::Result;
use mellow_model::Model;
use serde::{Deserialize, Serialize, de::DeserializeOwned, de::IgnoredAny};
use std::fmt;

const FILTERS: &str = "filters";
const PASSWORDS: &str = "passwords";
const KNOWN: &[&str] = &[FILTERS, PASSWORDS];

/// This copy was saved by a newer build. Nothing was changed or adopted.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct NeedsUpdate;

impl fmt::Display for NeedsUpdate {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(
            "A newer version of Mellow Next saved this data. Update this device to open it.",
        )
    }
}

impl std::error::Error for NeedsUpdate {}

fn of(model: &Model) -> Vec<&'static str> {
    let filters = model.filters != Default::default()
        || model
            .spaces
            .values()
            .any(|space| space.filters.value.is_some() || !space.filters.revision.is_nil());
    let passwords = !model.password_accounts.is_empty()
        || model
            .spaces
            .values()
            .any(|space| !space.passwords.is_default());
    filters
        .then_some(FILTERS)
        .into_iter()
        .chain(passwords.then_some(PASSWORDS))
        .collect()
}

/// A later copy of the same stream can only have gained settings. One that
/// lost a kind came from a build that read past it.
pub(crate) fn kept(old: &Model, new: &Model) -> bool {
    let new = of(new);
    of(old).iter().all(|need| new.contains(need))
}

#[derive(Serialize)]
#[serde(untagged)]
pub(crate) enum Form<'a, T> {
    Plain(&'a T),
    Marked {
        needs: Vec<&'static str>,
        saved: &'a T,
    },
}

impl<'a, T: Serialize> Form<'a, T> {
    /// `value` contains `model`, in whatever layout its readers know.
    pub fn new(model: &Model, value: &'a T) -> Self {
        match of(model) {
            needs if needs.is_empty() => Self::Plain(value),
            needs => Self::Marked {
                needs,
                saved: value,
            },
        }
    }
}

/// Check the needs before reading the rest, which may have any shape.
pub(crate) fn open<T: DeserializeOwned>(
    key: &Key,
    context: impl Serialize,
    sealed: &str,
) -> Result<T> {
    #[derive(Deserialize)]
    struct Mark {
        needs: Option<Vec<String>>,
    }
    #[derive(Deserialize)]
    struct Marked<T> {
        #[serde(rename = "needs")]
        _needs: IgnoredAny,
        saved: T,
    }
    key.open_with(context, sealed, |bytes| {
        let mark: Mark = serde_json::from_slice(bytes)?;
        let Some(needs) = mark.needs else {
            return Ok(serde_json::from_slice(bytes)?);
        };
        if !needs.iter().all(|need| KNOWN.contains(&need.as_str())) {
            return Err(NeedsUpdate.into());
        }
        Ok(serde_json::from_slice::<Marked<T>>(bytes)?.saved)
    })
}

#[cfg(test)]
mod tests;
