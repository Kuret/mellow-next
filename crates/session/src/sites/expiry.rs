//! A local choice for one engine-store generation. Count whole days from
//! the user's choice or last reset. Rotate only before opening a new session.
use super::*;

pub(super) fn now() -> u64 {
    std::time::UNIX_EPOCH
        .elapsed()
        .unwrap_or_default()
        .as_secs()
}

#[derive(Clone, Copy, Serialize, Deserialize)]
pub(super) struct Schedule {
    pub(super) days: u16,
    pub(super) since: u64,
}

impl Record {
    pub(super) fn interval(&self) -> u16 {
        self.schedule.map_or(0, |s| s.days)
    }

    pub(super) fn due(&self, at: u64) -> bool {
        self.active.is_some()
            && self
                .schedule
                .is_some_and(|s| at.saturating_sub(s.since) >= u64::from(s.days) * 86_400)
    }

    fn info(&self, cleared: bool) -> MobileSiteStorage {
        MobileSiteStorage {
            key: self.active.map(|id| id.to_string()),
            clear_after_days: self.interval(),
            cleared,
        }
    }

    fn open_mobile(
        &mut self,
        protected: bool,
        named: bool,
        at: u64,
    ) -> Result<MobileSiteStorage, LabError> {
        let expired = self.due(at);
        if expired || (!protected && self.active.is_none()) {
            let new = Id::new_v4();
            self.replace(self.active, Some(new), at)?;
            if !named {
                self.gecko_only.push(new);
            }
        }
        if named {
            self.gecko_only.retain(|id| Some(*id) != self.active);
        }
        Ok(self.info(expired))
    }
}

impl Session {
    pub fn set_site_interval(&self, expected: Id, days: u16) -> Result<(), LabError> {
        self.schedule_site_clear(SITES, expected, days, now())
    }

    pub(super) fn schedule_site_clear(
        &self,
        slot: u32,
        expected: Id,
        days: u16,
        at: u64,
    ) -> Result<(), LabError> {
        self.require_site_access()?;
        if !matches!(days, 0 | 1 | 7 | 30) {
            return Err(LabError::Changed);
        }
        let mut applied = Err(LabError::Changed);
        self.client
            .update_local(slot, |record: &mut Record| {
                if record.active == Some(expected) {
                    if record.interval() != days {
                        record.schedule = (days > 0).then_some(Schedule { days, since: at });
                    }
                    applied = Ok(());
                }
            })
            .map_err(|_| LabError::Save)?;
        applied
    }

    pub(super) fn prepare_mobile_at(
        &self,
        named: bool,
        at: u64,
    ) -> Result<MobileSiteStorage, LabError> {
        self.require_site_access()?;
        let saved = self
            .client
            .read_local::<Record>(MOBILE)
            .map_err(|_| LabError::Save)?;
        let protected = self.is_protected();
        let create = saved.active.is_none() && !protected;
        let upgrade = named
            && saved
                .active
                .is_some_and(|id| saved.gecko_only.contains(&id));
        if !create && !upgrade && !saved.due(at) {
            return Ok(saved.info(false));
        }
        let mut result = Err(LabError::Save);
        self.client
            .update_local(MOBILE, |record: &mut Record| {
                result = record.open_mobile(protected, named, at);
            })
            .map_err(|_| LabError::Save)?;
        result
    }
}

#[cfg(test)]
mod tests;
