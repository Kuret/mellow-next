//! A directory entry alone never authorizes a move into a protected Space.
//! The menu shows live destinations. An interrupted move stays reviewable
//! after a lock, but can then only be stopped until the Space is reopened.
use super::{Access, LabError, Session, SpaceChoice, SpaceKind};
use crate::protected::Directory;
use mellow_model::{HOME, Id, ProtectedSpace};
use std::sync::{Arc, Mutex};

pub(super) struct Route {
    pub choice: SpaceChoice,
    pub available: bool,
    pub unlock: Option<String>,
}

impl Session {
    fn family(&self) -> Result<Arc<Mutex<Directory>>, LabError> {
        match &self.access {
            Access::Ordinary(dir) => Ok(dir.clone()),
            _ => self.siblings.upgrade().ok_or(LabError::Locked),
        }
    }

    /// The random ID only distinguishes unlocks on this device. It cannot
    /// unlock a Space or bypass the check of the live grant on the session.
    pub(super) fn move_unlock(&self) -> Result<Option<String>, LabError> {
        self.require_unlocked()?;
        let Access::Protected(grant) = &self.access else {
            return Ok(None);
        };
        let grant = grant.lock().map_err(|_| LabError::Locked)?;
        Ok(Some(grant.as_ref().ok_or(LabError::Locked)?.id.to_string()))
    }

    pub(super) fn routes(&self) -> Result<Vec<Route>, LabError> {
        self.require_unlocked()?;
        let parent = if self.is_isolated() {
            self.ordinary_client().ok_or(LabError::Locked)?
        } else {
            self.client.clone()
        };
        let snapshot = parent.snapshot();
        let model = snapshot.model.as_ref().ok_or(LabError::Locked)?;
        let mut routes = vec![];
        if self.is_isolated() {
            for id in std::iter::once(&HOME).chain(&model.space_order) {
                routes.push(Route {
                    choice: SpaceChoice {
                        id: id.to_string(),
                        label: model.spaces[id].name.value.clone(),
                        kind: SpaceKind::Ordinary,
                    },
                    available: true,
                    unlock: None,
                });
            }
        }
        let family = self.family()?;
        let mut dir = family.lock().map_err(|_| LabError::Save)?;
        let (mut isolated, mut protected) = (0, 0);
        for entry in &model.protected {
            let id = entry.id;
            let (kind, label, available, unlock) = match entry.format {
                ProtectedSpace::PASSWORD => {
                    protected += 1;
                    let unlock = dir
                        .children
                        .get(&id)
                        .and_then(|child| child.move_unlock().ok().flatten());
                    (
                        SpaceKind::Protected,
                        format!("Protected Space {protected}"),
                        unlock.is_some(),
                        unlock,
                    )
                }
                ProtectedSpace::VAULT => {
                    isolated += 1;
                    // The owner can open a passwordless journal on demand.
                    // A sibling can only use an already open journal.
                    let available = !self.is_isolated()
                        || dir.children.get(&id).is_some_and(|c| {
                            matches!(c.access, Access::Isolated)
                                && c.client.snapshot().model.is_some()
                        });
                    (
                        SpaceKind::Isolated,
                        dir.isolated_label(id, isolated),
                        available,
                        None,
                    )
                }
                _ => continue,
            };
            if self.is_isolated() && self.files.binding.stream.scope == id {
                continue;
            }
            routes.push(Route {
                choice: SpaceChoice {
                    id: id.to_string(),
                    label,
                    kind,
                },
                available,
                unlock,
            });
        }
        Ok(routes)
    }

    /// Keep a strong reference through the destination write. The directory
    /// cannot issue a new unlock to this child until that reference is gone.
    pub(super) fn destination_child(
        &self,
        target: &SpaceChoice,
    ) -> Result<Option<Arc<Session>>, LabError> {
        if target.kind == SpaceKind::Ordinary {
            return if self.is_isolated() {
                Ok(None)
            } else {
                Err(LabError::Destination)
            };
        }
        let id: Id = target.id.parse().map_err(|_| LabError::Destination)?;
        let family = self.family()?;
        let child = family
            .lock()
            .map_err(|_| LabError::Save)?
            .children
            .get(&id)
            .cloned();
        if let Some(window) = child {
            if window.is_protected() != (target.kind == SpaceKind::Protected) {
                return Err(LabError::Destination);
            }
            if window.require_unlocked().is_ok() {
                return Ok(Some(window));
            }
        }
        if self.is_isolated() || target.kind == SpaceKind::Protected {
            return Err(LabError::Locked);
        }
        self.open_isolated(target.id.clone()).map(Some)
    }
}
