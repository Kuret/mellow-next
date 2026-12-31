//! An unknown Engine stops older clients' entire tab stream. Keep the
//! original keys and revisions in edits, undo records and join checkpoints.
//! Previous clients see Chromium. New readers prefer a recognized adapter.
use super::Engine;
use crate::{Field, Revision};
use serde::{Deserialize, Deserializer, Serialize, Serializer};

#[derive(Serialize, Deserialize)]
enum Specific {
    Ladybird,
    ChromiumUblock,
    #[serde(other)]
    Unknown,
}

fn encode(value: Option<Engine>) -> (Option<Engine>, Option<Specific>) {
    match value {
        Some(Engine::Ladybird) => (Some(Engine::Chromium), Some(Specific::Ladybird)),
        Some(Engine::ChromiumUblock) => (Some(Engine::Chromium), Some(Specific::ChromiumUblock)),
        _ => (value, None),
    }
}

fn decode(value: Option<Engine>, adapter: Option<Specific>) -> Option<Engine> {
    match (value, adapter) {
        (Some(Engine::Chromium), Some(Specific::Ladybird)) => Some(Engine::Ladybird),
        (Some(Engine::Chromium), Some(Specific::ChromiumUblock)) => Some(Engine::ChromiumUblock),
        _ => value,
    }
}

// Each edit keeps its existing field name. No extra key is written for
// Inherit, Chromium, Gecko or WebKit.
macro_rules! preference {
    ($module:ident, $key:ident) => {
        pub mod $module {
            use super::*;

            #[derive(Serialize, Deserialize)]
            struct Preference {
                $key: Option<Engine>,
                #[serde(skip_serializing_if = "Option::is_none")]
                adapter: Option<Specific>,
            }

            pub fn serialize<S: Serializer>(
                value: &Option<Engine>,
                s: S,
            ) -> Result<S::Ok, S::Error> {
                let ($key, adapter) = encode(*value);
                Preference { $key, adapter }.serialize(s)
            }

            pub fn deserialize<'de, D: Deserializer<'de>>(
                d: D,
            ) -> Result<Option<Engine>, D::Error> {
                let pref = Preference::deserialize(d)?;
                Ok(decode(pref.$key, pref.adapter))
            }
        }
    };
}
preference!(choice, engine);
preference!(requested, requested);

pub(crate) mod comparison {
    use super::*;

    pub fn serialize<S: Serializer>(value: &Engine, s: S) -> Result<S::Ok, S::Error> {
        choice::serialize(&Some(*value), s)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Engine, D::Error> {
        choice::deserialize(d)?.ok_or_else(|| serde::de::Error::missing_field("engine"))
    }
}

pub(crate) mod field {
    use super::*;

    #[derive(Serialize, Deserialize)]
    struct Preference {
        value: Option<Engine>,
        revision: Revision,
        #[serde(skip_serializing_if = "Option::is_none")]
        adapter: Option<Specific>,
    }

    pub fn serialize<S: Serializer>(
        field: &Field<Option<Engine>>,
        s: S,
    ) -> Result<S::Ok, S::Error> {
        let (value, adapter) = encode(field.value);
        Preference {
            value,
            revision: field.revision,
            adapter,
        }
        .serialize(s)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Field<Option<Engine>>, D::Error> {
        let pref = Preference::deserialize(d)?;
        Ok(Field::new(decode(pref.value, pref.adapter), pref.revision))
    }
}
