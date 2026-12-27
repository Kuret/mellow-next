//! A one-way copy into personal sync. Review requests carry no browser
//! commands. A shell can confirm only the group it explicitly inspected.
mod plan;
use crate::{LabError, Session};
use mellow_model::{Id, Model};
use plan::Plan;
use std::sync::Arc;

#[derive(Clone, Default, uniffi::Record)]
pub struct LocalGroup {
    pub name: String,
    pub destination: String,
    pub essentials: bool,
    pub create_space: bool,
    pub engine: String,
    pub tabs: u32,
    pub folders: u32,
    pub splits: u32,
    pub skipped: u32,
}

#[derive(Clone, Default, uniffi::Record)]
pub struct LocalItem {
    pub title: String,
    pub folder: bool,
    pub url: String,
    pub depth: u32,
    /// Nonempty if this item would be added to an existing synced folder.
    pub parent: String,
    pub engine: String,
    /// Members of the same copied layout have the same nonzero number.
    pub split: u32,
}

#[derive(uniffi::Record)]
pub struct LocalIndex {
    pub ticket: String,
    pub groups: Vec<LocalGroup>,
}

#[derive(uniffi::Record)]
pub struct LocalReview {
    pub ticket: String,
    pub group: LocalGroup,
    pub items: Vec<LocalItem>,
}

pub(super) struct Draft {
    ticket: String,
    linked: Arc<Model>,
    stage: Stage,
}

#[derive(Clone)]
struct Base {
    source: Arc<Model>,
    scope: Id,
}

enum Stage {
    Reading,
    Choose(Base, Vec<Plan>),
    Review(Base, Box<Plan>),
}

impl Draft {
    fn same_linked(&self, session: &Session) -> bool {
        session
            .client
            .snapshot()
            .model
            .as_ref()
            .is_some_and(|model| Arc::ptr_eq(model, &self.linked) || model == &self.linked)
    }
}

#[uniffi::export]
impl Session {
    /// Explicit action only. Opening Sync must never read the other profile.
    pub fn review_local_tabs(&self) -> Result<LocalIndex, LabError> {
        let _enrollment = self.enrolling.try_lock().map_err(|_| LabError::LinkBusy)?;
        let ticket = Id::new_v4().to_string();
        let linked = {
            let mut active = self.local_copy.lock().map_err(|_| LabError::Save)?;
            if !self.can_copy_local_tabs() {
                return Err(LabError::LocalProfile);
            }
            let linked = self
                .client
                .snapshot()
                .model
                .clone()
                .ok_or(LabError::Locked)?;
            *active = Some(Draft {
                ticket: ticket.clone(),
                linked: linked.clone(),
                stage: Stage::Reading,
            });
            linked
        };
        // The platform may need to unlock its device store. A lock request
        // can still clear the ticket while a read is in flight.
        let result = self.read_offline_tabs().map(|view| {
            let plans = plan::groups(
                &view.model,
                &linked,
                view.scope,
                self.files.binding.stream.scope,
            );
            let groups = plans.iter().map(|p| p.group.clone()).collect();
            let base = Base {
                source: view.model,
                scope: view.scope,
            };
            (groups, Stage::Choose(base, plans))
        });
        let mut active = self.local_copy.lock().map_err(|_| LabError::Save)?;
        let Some(draft) = active.as_mut().filter(|d| d.ticket == ticket) else {
            return Err(LabError::LocalChanged);
        };
        if !draft.same_linked(self) {
            *active = None;
            return Err(LabError::LocalChanged);
        }
        let (groups, stage) = result.inspect_err(|_| *active = None)?;
        active.as_mut().ok_or(LabError::LocalChanged)?.stage = stage;
        Ok(LocalIndex { ticket, groups })
    }

    pub fn select_local_tabs(&self, ticket: String, index: u32) -> Result<LocalReview, LabError> {
        let mut active = self.local_copy.lock().map_err(|_| LabError::Save)?;
        let draft = active
            .as_mut()
            .filter(|d| d.ticket == ticket)
            .ok_or(LabError::LocalChanged)?;
        if !draft.same_linked(self) {
            return Err(LabError::LocalChanged);
        }
        let Stage::Choose(base, plans) = &mut draft.stage else {
            return Err(LabError::LocalChanged);
        };
        let index = index as usize;
        if plans.get(index).is_none_or(|p| p.items.is_empty()) {
            return Err(LabError::LocalChanged);
        }
        let mut plan = plans.swap_remove(index);
        let ticket = Id::new_v4().to_string();
        draft.ticket.clone_from(&ticket);
        let group = plan.group.clone();
        let items = std::mem::take(&mut plan.items);
        draft.stage = Stage::Review(base.clone(), Box::new(plan));
        Ok(LocalReview {
            ticket,
            group,
            items,
        })
    }

    pub fn cancel_local_tabs(&self, ticket: String) {
        if let Ok(mut active) = self.local_copy.lock()
            && active.as_ref().is_some_and(|d| d.ticket == ticket)
        {
            *active = None;
        }
    }

    /// Keep the source writer excluded through the commit. Neither a live
    /// source edit nor a concurrent synced edit may change a reviewed copy.
    pub fn confirm_local_tabs(&self, ticket: String) -> Result<String, LabError> {
        let _enrollment = self.enrolling.try_lock().map_err(|_| LabError::LinkBusy)?;
        let matches = |d: &Draft| d.ticket == ticket && matches!(d.stage, Stage::Review(..));
        if !self
            .local_copy
            .lock()
            .map_err(|_| LabError::Save)?
            .as_ref()
            .is_some_and(matches)
        {
            return Err(LabError::LocalChanged);
        }
        let source = self.read_offline_tabs();
        let mut active = self.local_copy.lock().map_err(|_| LabError::Save)?;
        if !active.as_ref().is_some_and(matches) {
            return Err(LabError::LocalChanged);
        }
        let draft = active.take().ok_or(LabError::LocalChanged)?;
        let Stage::Review(base, plan) = draft.stage else {
            return Err(LabError::LocalChanged);
        };
        let source = source?;
        if source.scope != base.scope || source.model != base.source {
            return Err(LabError::LocalChanged);
        }
        let mut destination = String::new();
        let mut error = LabError::LocalSave;
        self.client
            .edit_batch(|model, push| {
                if !std::ptr::eq(draft.linked.as_ref(), model) && draft.linked.as_ref() != model {
                    error = LabError::LocalChanged;
                    anyhow::bail!("Sidebar changed.");
                }
                destination = plan.append(push);
                Ok(())
            })
            .map_err(|_| error)?;
        Ok(destination)
    }
}
