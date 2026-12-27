//! A move across a privacy boundary creates a fresh destination tab. Only
//! the reviewed address crosses. Neither a shared parent ID nor a foreign
//! session handle appears in either stream's command log.
use super::{Access, Session};
use crate::{LabError, Visit};
use mellow_address::page;
use mellow_model::{Command, HOME, Id, Placement};
use mellow_sync::Client;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::sync::Arc;

const MOVES: u32 = 37;

/// This is device-local and encrypted under the source journal key. The
/// destination ID is allocated *before* opening the tab so a lost completion
/// can never cause a retry to create a different copy.
#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
struct Intent {
    revision: Id,
    target: Id,
    copy: Id,
}
type Intents = BTreeMap<Id, Intent>;

#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct AddressTarget {
    pub id: String,
    pub label: String,
    pub isolated: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct AddressMove {
    pub tab: String,
    pub revision: String,
    pub url: String,
    pub target: AddressTarget,
    pub receipt: Option<String>,
}

fn uuid(value: &str) -> Result<Id, LabError> {
    value.parse().map_err(|_| LabError::Changed)
}

impl Session {
    fn ordinary_client(&self) -> Option<Arc<Client>> {
        self.vault.as_ref()?.upgrade()
    }

    fn destination(&self, target: Id) -> Result<(Arc<Client>, Id), LabError> {
        match &self.access {
            Access::Ordinary(_) => {
                if let Some(window) = self.directory()?.children.get(&target) {
                    if !matches!(window.access, Access::Isolated) {
                        return Err(LabError::Destination);
                    }
                    if window.client.snapshot().model.is_some() {
                        return Ok((window.client.clone(), HOME));
                    }
                }
                let session = self.open_isolated(target.to_string())?;
                Ok((session.client.clone(), HOME))
            }
            Access::Isolated => Ok((self.ordinary_client().ok_or(LabError::Locked)?, target)),
            Access::Protected(_) => Err(LabError::Destination),
        }
    }

    fn intents(&self) -> Result<Intents, LabError> {
        self.client.read_local(MOVES).map_err(|_| LabError::Save)
    }

    fn check_address_move(&self, request: &AddressMove) -> Result<(), LabError> {
        let visit = self
            .current_visit(request.tab.clone())
            .ok_or(LabError::Changed)?;
        if visit.navigation_id != request.revision
            || visit.url != request.url
            || !self.address_targets().contains(&request.target)
        {
            return Err(LabError::Changed);
        }
        Ok(())
    }

    fn remember_move(&self, request: &AddressMove) -> Result<Intent, LabError> {
        self.check_address_move(request)?;
        let tab = uuid(&request.tab)?;
        let revision = uuid(&request.revision)?;
        let target = uuid(&request.target.id)?;
        let snap = self.client.snapshot();
        let model = snap.model.as_ref().ok_or(LabError::Locked)?;
        let targets = self.address_targets();
        let mut saved = None;
        self.client
            .update_local(MOVES, |pending: &mut Intents| {
                pending.retain(|id, p| {
                    model.tab(*id).is_some_and(|t| t.url.revision == p.revision)
                        && targets
                            .iter()
                            .any(|target| target.id == p.target.to_string())
                });
                if let Some(p) = pending.get(&tab) {
                    if p.target == target
                        && p.revision == revision
                        && request.receipt.as_ref() == Some(&p.copy.to_string())
                    {
                        saved = Some(*p);
                    }
                } else if request.receipt.is_none() && pending.len() < 64 {
                    let p = Intent {
                        revision,
                        target,
                        copy: Id::new_v4(),
                    };
                    pending.insert(tab, p);
                    saved = Some(p);
                }
            })
            .map_err(|_| LabError::Save)?;
        saved.ok_or(LabError::Changed)
    }

    fn save_copy(&self, request: &AddressMove, intent: Intent) -> Result<Visit, LabError> {
        let dest = page(&request.url).ok_or(LabError::Address)?;
        let (client, space) = self.destination(intent.target)?;
        let snap = client.snapshot();
        let model = snap.model.as_ref().ok_or(LabError::Locked)?;
        if !model.spaces.contains_key(&space) || model.closed.contains(&intent.copy) {
            return Err(LabError::Changed);
        }
        if !model.nodes.contains_key(&intent.copy) {
            self.check_address_move(request)?;
            client
                .edit(Command::Open {
                    id: intent.copy,
                    at: Placement::end(space),
                    title: dest.host,
                    url: dest.url.clone(),
                })
                .map_err(|_| LabError::Save)?;
        }
        let stored = client.snapshot();
        let model = stored.model.as_ref().ok_or(LabError::Locked)?;
        let copy = model.tab(intent.copy).ok_or(LabError::Changed)?;
        if model.space_of(intent.copy) != Some(space) || copy.url.value != dest.url {
            return Err(LabError::Changed);
        }
        Ok(Visit {
            id: intent.copy.to_string(),
            navigation_id: copy.url.revision.to_string(),
            url: dest.url,
        })
    }

    fn forget_move(&self, tab: Id, copy: Id) -> Result<(), LabError> {
        self.client
            .update_local(MOVES, |list: &mut Intents| {
                if list.get(&tab).is_some_and(|p| p.copy == copy) {
                    list.remove(&tab);
                }
            })
            .map_err(|_| LabError::Save)
    }
}

#[uniffi::export]
impl Session {
    /// Ordinary moves use relocate(). This list only crosses stream boundaries.
    pub fn address_targets(&self) -> Vec<AddressTarget> {
        if self.client.snapshot().model.is_none() {
            return vec![];
        }
        match &self.access {
            Access::Ordinary(_) => self
                .isolated_spaces()
                .into_iter()
                .map(|s| AddressTarget {
                    id: s.id,
                    label: s.label,
                    isolated: true,
                })
                .collect(),
            Access::Isolated => {
                let Some(parent) = self.ordinary_client() else {
                    return vec![];
                };
                let snapshot = parent.snapshot();
                let Some(model) = &snapshot.model else {
                    return vec![];
                };
                std::iter::once(&HOME)
                    .chain(model.space_order.iter())
                    .map(|id| AddressTarget {
                        id: id.to_string(),
                        label: model.spaces[id].name.value.clone(),
                        isolated: false,
                    })
                    .collect()
            }
            Access::Protected(_) => vec![],
        }
    }

    pub fn review_address_move(
        &self,
        tab: String,
        target: String,
    ) -> Result<AddressMove, LabError> {
        let targets = self.address_targets();
        let choice = targets
            .iter()
            .find(|e| e.id == target)
            .cloned()
            .ok_or(LabError::Destination)?;
        let visit = self.current_visit(tab.clone()).ok_or(LabError::Tab)?;
        page(&visit.url).ok_or(LabError::Address)?;
        let receipt = self
            .intents()?
            .get(&uuid(&tab)?)
            .filter(|p| {
                p.revision.to_string() == visit.navigation_id
                    && targets
                        .iter()
                        .any(|choice| choice.id == p.target.to_string())
            })
            .map(|intent| {
                if intent.target.to_string() != target {
                    return Err(LabError::Changed);
                }
                Ok(intent.copy.to_string())
            })
            .transpose()?;
        Ok(AddressMove {
            tab,
            revision: visit.navigation_id,
            url: visit.url,
            target: choice,
            receipt,
        })
    }

    pub fn pending_address_moves(&self) -> Vec<AddressMove> {
        let Ok(all) = self.intents() else {
            return vec![];
        };
        let destinations = self.address_targets();
        all.into_iter()
            .filter_map(|(id, intent)| {
                let tab = id.to_string();
                let visit = self.current_visit(tab.clone())?;
                if visit.navigation_id != intent.revision.to_string() {
                    return None;
                }
                let target = destinations
                    .iter()
                    .find(|d| d.id == intent.target.to_string())?;
                Some(AddressMove {
                    tab,
                    revision: visit.navigation_id,
                    url: visit.url,
                    target: target.clone(),
                    receipt: Some(intent.copy.to_string()),
                })
            })
            .collect()
    }

    /// The shell presents this exact URL and target before confirmation.
    /// No transaction ever holds two SQLite writer locks at once.
    pub fn confirm_address_move(&self, request: AddressMove) -> Result<Visit, LabError> {
        let _guard = self.moving.lock().map_err(|_| LabError::Save)?;
        let intent = self.remember_move(&request)?;
        let visit = self.save_copy(&request, intent)?;
        self.close_at(request.tab.clone(), Some(intent.revision))?;
        // Closing the source invalidates the receipt even if cleanup fails.
        // An old marker can never close a restored tab, which has a fresh ID.
        let _ = self.forget_move(uuid(&request.tab)?, intent.copy);
        Ok(visit)
    }

    /// Stop an interrupted move without ever deleting the original or the copy.
    pub fn stop_address_move(&self, tab: String, receipt: String) -> Result<(), LabError> {
        let _guard = self.moving.lock().map_err(|_| LabError::Save)?;
        self.forget_move(uuid(&tab)?, uuid(&receipt)?)
    }
}

#[cfg(test)]
mod tests;
