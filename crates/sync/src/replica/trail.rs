//! Minimal edit bookkeeping for a returning peer. An authenticated
//! checkpoint can cover an offline interval only if it accounts for all
//! authors, including this device's last confirmed operation. No journal
//! commands, drafts or local recovery entries go into the shared copy.
use super::{Header, Id, Model, Seq};
use crate::recovery::Member;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, VecDeque};

const AUTHORS: usize = 1024;
const CLOSES: usize = 64;

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
struct Last {
    counter: u64,
    op: Id,
}

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub(super) struct Trail {
    authors: BTreeMap<Id, Last>,
    // Keep only opaque IDs, in commit order. A device that needs an
    // earlier ordering for undo can always use the full relay log.
    closed: VecDeque<Id>,
    // No tab contents or geometry. Readers without this optional field
    // retain individual undo, as they do for a legacy close command.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    members: BTreeMap<Id, Member>,
}

impl Trail {
    pub(super) fn observe(&mut self, header: Header, closed: Option<(Id, Option<Member>)>) {
        if self.authors.len() < AUTHORS || self.authors.contains_key(&header.author) {
            self.authors.insert(
                header.author,
                Last {
                    counter: header.counter,
                    op: header.op,
                },
            );
        }
        if let Some((id, member)) = closed {
            if self.closed.len() == CLOSES
                && let Some(expired) = self.closed.pop_front()
            {
                self.members.remove(&expired);
            }
            if let Some(member) = member {
                self.members.insert(id, member);
            }
            self.closed.push_back(id);
        }
    }

    pub(super) fn last_for(&self, author: Id) -> Option<(u64, Id)> {
        self.authors.get(&author).map(|h| (h.counter, h.op))
    }

    pub(super) fn follows(&self, old: &Self) -> bool {
        old.authors.iter().all(|(author, previous)| {
            self.authors
                .get(author)
                .is_some_and(|head| head.counter > previous.counter || head == previous)
        })
    }

    pub(super) fn members(&self) -> &BTreeMap<Id, Member> {
        &self.members
    }

    pub(super) fn closes(&self) -> &VecDeque<Id> {
        &self.closed
    }

    pub(super) fn covers(&self, seq: Seq, tip: Header, model: &Model) -> bool {
        // Legacy local checkpoints don't know every author yet. A relay
        // assigns consecutive counters per author, so their sum must match
        // the cut exactly before offering this optimization.
        self.authors.len() <= AUTHORS
            && self
                .authors
                .get(&tip.author)
                .is_some_and(|last| last.counter == tip.counter && last.op == tip.op)
            && self.authors.iter().try_fold(0_u64, |total, (id, last)| {
                if id.is_nil() || last.op.is_nil() || last.counter == 0 {
                    return None;
                }
                total.checked_add(last.counter)
            }) == Some(seq)
            && self.closed.len() <= CLOSES
            && self.members.len() <= self.closed.len()
            && self.members.iter().all(|(id, member)| {
                self.closed.contains(id)
                    && member.covered_by(|author| self.authors.get(&author).map(|h| h.counter))
            })
            && self.closed.iter().all(|id| model.closed.contains(id))
            && self.closed.iter().collect::<BTreeSet<_>>().len() == self.closed.len()
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use mellow_model::CloseGroup;
    use mellow_wire::{Stream, VERSION};

    #[test]
    fn only_recent_reviewed_closes_carry_an_undo_hint() {
        let first = Id::new_v4();
        let author = Id::new_v4();
        let stream = Stream {
            server: Id::new_v4(),
            scope: Id::new_v4(),
            epoch: Id::new_v4(),
        };
        let mut trail = Trail::default();
        let mut model = Model::default();
        let mut tip = Header {
            version: VERSION,
            author,
            stream,
            op: first,
            counter: 1,
        };
        for index in 0..(CLOSES + 2) {
            tip.counter = 1 + index as u64;
            if index != 0 {
                tip.op = Id::new_v4();
            }
            let member = if index < 2 {
                Member::from_close(
                    &tip,
                    Some(CloseGroup {
                        first,
                        index: index as u32,
                        count: 2,
                    }),
                )
            } else {
                None
            };
            let id = Id::new_v4();
            model.closed.insert(id);
            trail.observe(tip, Some((id, member)));
            assert!(trail.covers(tip.counter, tip, &model));
            if index == 1 {
                assert_eq!(trail.members().len(), 2);
                let mut raw = serde_json::to_value(&trail).unwrap();
                raw.as_object_mut().unwrap().remove("members");
                let old: Trail = serde_json::from_value(raw).unwrap();
                assert!(old.covers(tip.counter, tip, &model));
                assert_eq!(old.closes(), trail.closes());
                assert!(old.members().is_empty());
                let mut unrelated = trail.clone();
                unrelated.members.remove(&id);
                unrelated.members.insert(Id::new_v4(), member.unwrap());
                assert!(!unrelated.covers(tip.counter, tip, &model));
            }
        }
        assert_eq!(trail.closes().len(), CLOSES);
        assert!(trail.members().is_empty());
        assert!(
            serde_json::to_value(&trail)
                .unwrap()
                .get("members")
                .is_none()
        );
    }
}
