//! Minimal edit bookkeeping for a returning peer. An authenticated
//! checkpoint can cover an offline interval only if it accounts for all
//! authors, including this device's last confirmed operation. No journal
//! commands, drafts or local recovery entries go into the shared copy.
use super::{Header, Id, Model, Seq};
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
}

impl Trail {
    pub(super) fn observe(&mut self, header: Header, closed: Option<Id>) {
        if self.authors.len() < AUTHORS || self.authors.contains_key(&header.author) {
            self.authors.insert(
                header.author,
                Last {
                    counter: header.counter,
                    op: header.op,
                },
            );
        }
        if let Some(id) = closed {
            if self.closed.len() == CLOSES {
                self.closed.pop_front();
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
            && self.closed.iter().all(|id| model.closed.contains(id))
            && self.closed.iter().collect::<BTreeSet<_>>().len() == self.closed.len()
    }
}
