//! Decisions that stay on this device, including a single automatic
//! resubmission when compatible dividers were changed on different devices.
use crate::LostEdit;
use mellow_model::{Command, Conflict, Id};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

pub const DECISIONS: u32 = 45;
const LIMIT: usize = 100;

#[derive(Default, Debug, Serialize, Deserialize)]
#[serde(from = "Stored")]
pub struct Decisions {
    dismissed: BTreeSet<Id>,
    #[serde(default)]
    pub(crate) automatic: Option<Id>,
}

// Older stores used just the set of locally dismissed operation IDs.
#[derive(Deserialize)]
#[serde(untagged)]
enum Stored {
    List(BTreeSet<Id>),
    Current {
        dismissed: BTreeSet<Id>,
        automatic: Option<Id>,
    },
}

impl From<Stored> for Decisions {
    fn from(value: Stored) -> Self {
        match value {
            Stored::List(dismissed) => Self {
                dismissed,
                automatic: None,
            },
            Stored::Current {
                dismissed,
                automatic,
            } => Self {
                dismissed,
                automatic,
            },
        }
    }
}

impl Decisions {
    pub fn contains(&self, op: &Id) -> bool {
        self.dismissed.contains(op)
    }

    pub fn record(&mut self, lost: &[LostEdit], token: Id) {
        let recent: BTreeSet<_> = candidates(lost).map(|entry| entry.op).collect();
        self.dismissed.retain(|op| recent.contains(op));
        self.dismissed.insert(token);
    }
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Field {
    Name(Id),
    SpaceName(Id),
    Position(Id),
    Layout(Id),
}

// Bound each category independently, before filtering by Space or decision.
// A burst of moves should never push a name out of the review list.
pub fn candidates(lost: &[LostEdit]) -> impl Iterator<Item = &LostEdit> {
    let mut seen = BTreeSet::new();
    let mut names = LIMIT;
    let mut moves = LIMIT;
    let mut layouts = LIMIT;
    lost.iter().rev().filter(move |entry| {
        let (key, remaining) = match entry.command {
            Command::Rename { id, .. } if entry.reason == Conflict::Stale => {
                (Field::Name(id), &mut names)
            }
            Command::RenameSpace { id, .. } if entry.reason == Conflict::Stale => {
                (Field::SpaceName(id), &mut names)
            }
            Command::Move { id, .. } => (Field::Position(id), &mut moves),
            Command::Grid { id, .. } => (Field::Layout(id), &mut layouts),
            _ => return false,
        };
        if *remaining == 0 {
            return false;
        }
        *remaining -= 1;
        // Only offer the final edit to this field, even after it is dismissed.
        seen.insert(key)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn old_decisions_survive_the_record_upgrade() {
        let first = Id::new_v4();
        let data = serde_json::to_vec(&BTreeSet::from([first])).unwrap();
        let mut decisions: Decisions = serde_json::from_slice(&data).unwrap();
        assert!(decisions.contains(&first));
        assert_eq!(decisions.automatic, None);
        let pending = Id::new_v4();
        decisions.automatic = Some(pending);
        let data = serde_json::to_vec(&decisions).unwrap();
        let restored: Decisions = serde_json::from_slice(&data).unwrap();
        assert!(restored.contains(&first));
        assert_eq!(restored.automatic, Some(pending));
    }
}
