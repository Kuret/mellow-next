//! Local-only site storage policy. Neither the location nor a reset command
//! belongs to the shared tab log. All ordinary Spaces use one local store.
use crate::{Id, LabError, Session};
use mellow_sites::Store;
use serde::{Deserialize, Serialize};

mod expiry;
use expiry::{Schedule, now};

const SITES: u32 = 38;
const MOBILE: u32 = 39;
const MAX_PENDING: usize = 16;

#[derive(Default, Serialize, Deserialize)]
struct Record {
    active: Option<Id>,
    retired: Vec<Id>,
    // Only IDs created at the shorter location are looked up there.
    // Missing folders never cause a search in a different partition.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    at_root: Vec<Id>,
    // Absent in older records, which may have used both engines. Only
    // fresh stores created without named WebView support can opt out.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    gecko_only: Vec<Id>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    schedule: Option<Schedule>,
}

impl Record {
    // All engines rotate the generation in the encrypted record before a
    // helper can touch a fresh store or attempt to remove the previous one.
    fn replace(&mut self, expected: Option<Id>, next: Option<Id>, at: u64) -> Result<(), LabError> {
        if self.active != expected {
            return Err(LabError::Changed);
        }
        if let Some(id) = self.active {
            if self.retired.len() >= MAX_PENDING {
                return Err(LabError::Save);
            }
            self.retired.push(id);
        }
        self.active = next;
        self.schedule = next.and(self.schedule).map(|s| Schedule { since: at, ..s });
        Ok(())
    }
}

#[derive(uniffi::Record)]
pub struct RetiredAndroidSite {
    pub key: String,
    pub webview: bool,
}

#[derive(uniffi::Record)]
pub struct MobileSiteStorage {
    pub key: Option<String>,
    pub clear_after_days: u16,
    pub cleared: bool,
}

#[derive(Default)]
pub struct SiteStorage {
    pub saved: Option<Store>,
    pub needs_cleanup: bool,
    pub clear_after_days: u16,
    pub cleared: bool,
}

#[uniffi::export]
impl Session {
    /// An opaque key for named platform stores. Never derive it from a
    /// synced ID or reuse it between the local profile and a paired one.
    pub fn mobile_site_id(&self) -> Result<String, LabError> {
        self.mobile_site_storage()?.ok_or(LabError::Locked)
    }

    /// Ordinary Spaces share their local store. A password-protected Space
    /// stays temporary until the user explicitly opts in on this device.
    pub fn mobile_site_storage(&self) -> Result<Option<String>, LabError> {
        self.android_site_storage(true)
    }

    pub fn android_site_storage(&self, named_profiles: bool) -> Result<Option<String>, LabError> {
        Ok(self.prepare_mobile_sites(named_profiles)?.key)
    }

    /// Call once when opening a local browser profile or unlocking a Space.
    /// No timer is allowed to close or replace a running web session.
    pub fn prepare_mobile_sites(
        &self,
        named_profiles: bool,
    ) -> Result<MobileSiteStorage, LabError> {
        self.prepare_mobile_at(named_profiles, now())
    }

    pub fn set_mobile_site_interval(&self, expected: String, days: u16) -> Result<(), LabError> {
        self.schedule_site_clear(
            MOBILE,
            expected.parse().map_err(|_| LabError::Changed)?,
            days,
            now(),
        )
    }

    pub fn reset_mobile_sites(&self, expected: String) -> Result<String, LabError> {
        self.change_mobile_sites(Some(expected), true)?
            .ok_or(LabError::Save)
    }

    /// Retire the platform store before deleting it. A process death mid-clear
    /// must never make the next page use the old account again. Opt-in and
    /// opt-out start clean and never transfer cookies between generations.
    pub fn change_mobile_sites(
        &self,
        expected: Option<String>,
        remember: bool,
    ) -> Result<Option<String>, LabError> {
        self.change_android_sites(expected, remember, true)
    }

    pub fn change_android_sites(
        &self,
        expected: Option<String>,
        remember: bool,
        named_profiles: bool,
    ) -> Result<Option<String>, LabError> {
        self.require_unlocked()?;
        if expected.is_none() && !remember
            || !self.is_protected() && (!remember || expected.is_none())
        {
            return Err(LabError::Changed);
        }
        let expected = expected
            .map(|s| s.parse::<Id>().map_err(|_| LabError::Changed))
            .transpose()?;
        let next = remember.then(Id::new_v4);
        let at = now();
        let mut applied = Err(LabError::Changed);
        self.client
            .update_local(MOBILE, |record: &mut Record| {
                applied = record.replace(expected, next, at);
                if applied.is_ok()
                    && !named_profiles
                    && let Some(id) = next
                {
                    record.gecko_only.push(id);
                }
            })
            .map_err(|_| LabError::Save)?;
        applied.map(|()| next.map(|id| id.to_string()))
    }

    pub fn retired_mobile_sites(&self) -> Result<Vec<String>, LabError> {
        Ok(self
            .retired_android_sites()?
            .into_iter()
            .map(|site| site.key)
            .collect())
    }

    pub fn retired_android_sites(&self) -> Result<Vec<RetiredAndroidSite>, LabError> {
        self.require_unlocked()?;
        let record = self
            .client
            .read_local::<Record>(MOBILE)
            .map_err(|_| LabError::Save)?;
        if record.active.is_some_and(|id| record.retired.contains(&id)) {
            return Err(LabError::Save);
        }
        Ok(record
            .retired
            .into_iter()
            .map(|id| RetiredAndroidSite {
                key: id.to_string(),
                webview: !record.gecko_only.contains(&id),
            })
            .collect())
    }

    pub fn finish_mobile_reset(&self, retired: String) -> Result<(), LabError> {
        self.require_unlocked()?;
        let id = retired.parse::<Id>().map_err(|_| LabError::Changed)?;
        self.client
            .update_local(MOBILE, |record: &mut Record| {
                if record.active != Some(id) {
                    record.retired.retain(|old| *old != id);
                    record.gecko_only.retain(|old| *old != id);
                }
            })
            .map_err(|_| LabError::Save)
    }
}

impl Session {
    fn recorded_sites(&self) -> Result<Option<Record>, LabError> {
        self.require_unlocked()?;
        self.client.read_local(SITES).map_err(|_| LabError::Save)
    }

    fn site_record(&self) -> Result<Record, LabError> {
        Ok(self.recorded_sites()?.unwrap_or_default())
    }

    fn site_location(&self, at_root: bool) -> Result<(&std::path::Path, Id), LabError> {
        if at_root {
            // When children use the same parent folder as ordinary Spaces,
            // bind their markers to the separate stream instead of the device.
            let root = self.files.site_root.as_deref().ok_or(LabError::Save)?;
            Ok((root, self.files.binding.stream.scope))
        } else {
            Ok((&self.files.directory, self.files.binding.device))
        }
    }

    fn sites(&self, state: &Record, id: Id) -> Result<Store, LabError> {
        let (directory, owner) = self.site_location(state.at_root.contains(&id))?;
        Store::recorded(directory, owner, id).map_err(|_| LabError::Save)
    }

    pub fn site_storage(&self) -> Result<SiteStorage, LabError> {
        self.open_sites_at(now())
    }

    fn open_sites_at(&self, at: u64) -> Result<SiteStorage, LabError> {
        // Only a new desktop installation can opt in by default. An empty
        // existing record means the user switched off saving, even after
        // the last retired directory was successfully removed.
        let mut state = match self.recorded_sites()? {
            Some(record) => record,
            None if self.fresh_on_device && !self.is_protected() => {
                self.replace_site_storage(None, true, at, false)?;
                self.site_record()?
            }
            None => Record::default(),
        };
        let cleared = state.due(at);
        if cleared {
            self.replace_site_storage(state.active, true, at, true)?;
            state = self.site_record()?;
        }
        Ok(SiteStorage {
            saved: state.active.map(|id| self.sites(&state, id)).transpose()?,
            needs_cleanup: !state.retired.is_empty(),
            clear_after_days: state.interval(),
            cleared,
        })
    }

    /// Enabling starts clean. Reset and opt-out retire the old generation
    /// in the same encrypted write, before any file is removed. Do not copy
    /// any cookies out of a running temporary session.
    pub fn change_site_storage(
        &self,
        expected: Option<Id>,
        remember: bool,
    ) -> Result<(), LabError> {
        self.replace_site_storage(expected, remember, now(), false)
    }

    fn replace_site_storage(
        &self,
        expected: Option<Id>,
        remember: bool,
        at: u64,
        automatic: bool,
    ) -> Result<(), LabError> {
        if self.site_record()?.active != expected {
            return Err(LabError::Changed);
        }
        let at_root = self.files.site_root.is_some();
        let next = if remember {
            let (directory, owner) = self.site_location(at_root)?;
            Some(Store::reserve(directory, owner).map_err(|_| LabError::Save)?)
        } else {
            None
        };
        let mut applied = Err(LabError::Changed);
        let write = self.client.update_local(SITES, |record: &mut Record| {
            if !automatic || record.due(at) {
                applied = record.replace(expected, next.as_ref().map(Store::id), at);
                if applied.is_ok()
                    && at_root
                    && let Some(store) = &next
                {
                    record.at_root.push(store.id());
                }
            }
        });
        if (applied.is_err() || write.is_err())
            && let Some(unused) = next
            && self
                .site_record()
                .is_ok_and(|r| r.active != Some(unused.id()))
        {
            let _ = unused.erase();
        }
        write.map_err(|_| LabError::Save)?;
        applied
    }

    /// Run off the UI thread after stopping the old helpers or on reopening
    /// a profile. Failed removals stay in the local journal for another try.
    pub fn clear_retired_sites(&self) -> Result<(), LabError> {
        self.clear_generations(Store::erase)
    }

    /// The Mac shell must confirm removal on the main thread. The worker
    /// keeps the retired record and generation lock until that completes.
    pub fn clear_retired_sites_with_apple_webkit(
        &self,
        remove: impl Fn(Id) -> anyhow::Result<()>,
    ) -> Result<(), LabError> {
        self.clear_generations(|store| store.erase_with_apple_webkit(&remove))
    }

    fn clear_generations(
        &self,
        erase: impl Fn(&Store) -> anyhow::Result<()>,
    ) -> Result<(), LabError> {
        let state = self.site_record()?;
        let mut failed = false;
        for &id in &state.retired {
            if state.active == Some(id) || erase(&self.sites(&state, id)?).is_err() {
                failed = true;
                continue;
            }
            self.client
                .update_local(SITES, |current: &mut Record| {
                    current.retired.retain(|old| *old != id);
                    current.at_root.retain(|old| *old != id);
                })
                .map_err(|_| LabError::Save)?;
        }
        if failed { Err(LabError::Save) } else { Ok(()) }
    }
}

#[cfg(test)]
mod tests {
    use crate::Session;
    use mellow_sites::Engine;
    use std::fs;

    fn active(core: &Session) -> Option<super::Id> {
        core.site_storage().unwrap().saved.map(|s| s.id())
    }

    #[test]
    fn new_device_profiles_remember_one_store_per_privacy_boundary() {
        let dir = tempfile::tempdir().unwrap();
        let vault = std::sync::Arc::new(crate::storage::tests::MemoryStore::default());
        let root = Session::managed(dir.path(), vault.clone()).unwrap();
        let ordinary = active(&root).unwrap();
        root.create_space("Another".into()).unwrap();
        assert_eq!(active(&root), Some(ordinary));
        let work = root.create_isolated("Studio".into()).unwrap();
        let work_id = work.isolated_id().unwrap();
        let private = active(&work).unwrap();
        #[cfg(windows)]
        {
            let at = work.site_storage().unwrap().saved.unwrap();
            let lease = at.claim(Engine::Chromium).unwrap();
            assert!(lease.path().starts_with(dir.path().join("sites")));
            assert!(!lease.path().starts_with(&work.files.directory));
        }
        let third = root.create_isolated("Hiking".into()).unwrap();
        assert_ne!(ordinary, private);
        assert_ne!(active(&third), Some(private));
        let locked = root
            .create_protected(
                root.begin_protected().unwrap(),
                "make-believe practice password".into(),
            )
            .unwrap();
        assert!(active(&locked).is_none());
        assert!(!locked.files.directory.join("sites").exists());
        locked.lock().unwrap();
        work.lock().unwrap();
        drop(work);
        assert_eq!(
            active(&root.open_isolated(work_id.clone()).unwrap()),
            Some(private)
        );
        drop((locked, third, root));
        let reopened = Session::managed(dir.path(), vault).unwrap();
        assert_eq!(active(&reopened), Some(ordinary));
        assert_eq!(
            active(&reopened.open_isolated(work_id).unwrap()),
            Some(private)
        );
    }

    #[test]
    fn shorter_paths_apply_only_to_new_stores() {
        let home = tempfile::tempdir().unwrap();
        let data = home.path().join("child");
        let mut session = Session::desktop(&data, None).unwrap();
        session.change_site_storage(None, true).unwrap();
        let prior = session.site_storage().unwrap().saved.unwrap();
        let engine = prior.claim(Engine::Gecko).unwrap();
        assert!(engine.path().starts_with(&data));
        fs::write(engine.path().join("existing"), b"first").unwrap();

        // Simulate an existing nested store in an upgraded Windows profile.
        session.files.site_root = Some(home.path().to_owned());
        assert_eq!(active(&session), Some(prior.id()));
        session.change_site_storage(Some(prior.id()), true).unwrap();
        let next = session.site_storage().unwrap().saved.unwrap();
        let fresh = next.claim(Engine::Gecko).unwrap();
        assert!(fresh.path().starts_with(home.path().join("sites")));
        assert!(!fresh.path().join("existing").exists());
        assert!(session.clear_retired_sites().is_err());
        assert_eq!(fs::read(engine.path().join("existing")).unwrap(), b"first");
        drop((session, engine, fresh));

        let mut session = Session::desktop(&data, None).unwrap();
        // An older path cannot be substituted for an unavailable root.
        assert!(session.site_storage().is_err());
        session.files.site_root = Some(home.path().to_owned());
        session.clear_retired_sites().unwrap();
        assert!(prior.claim(Engine::Gecko).is_err());
        let next = session.site_storage().unwrap().saved.unwrap();
        let other =
            super::Store::recorded(home.path(), session.files.binding.device, next.id()).unwrap();
        assert!(other.claim(Engine::Gecko).is_err());
        assert!(other.erase().is_err());
        assert!(next.claim(Engine::Gecko).is_ok());
        session.change_site_storage(Some(next.id()), false).unwrap();
        session.clear_retired_sites().unwrap();
        assert!(session.site_record().unwrap().at_root.is_empty());
        assert!(next.claim(Engine::Gecko).is_err());
    }

    #[test]
    fn temporary_storage_stays_temporary_after_cleanup_and_restart() {
        let dir = tempfile::tempdir().unwrap();
        let vault = std::sync::Arc::new(crate::storage::tests::MemoryStore::default());
        let root = Session::managed(dir.path(), vault.clone()).unwrap();
        let original = active(&root).unwrap();
        root.change_site_storage(Some(original), false).unwrap();
        assert!(active(&root).is_none());
        root.clear_retired_sites().unwrap();
        assert!(active(&root).is_none());
        drop(root);
        let reopened = Session::managed(dir.path(), vault).unwrap();
        assert!(active(&reopened).is_none());
    }

    #[test]
    fn older_device_profiles_do_not_acquire_a_store_on_upgrade() {
        let dir = tempfile::tempdir().unwrap();
        let vault = std::sync::Arc::new(crate::storage::tests::MemoryStore::default());
        let older = Session::managed(dir.path(), vault.clone()).unwrap();
        let work = older.create_isolated("Studio".into()).unwrap();
        let work_id = work.isolated_id().unwrap();
        // Simulate a build in which both profiles used the temporary
        // default and never wrote a site-data setting.
        assert!(older.recorded_sites().unwrap().is_none());
        assert!(work.recorded_sites().unwrap().is_none());
        drop((work, older));
        let root = Session::managed(dir.path(), vault).unwrap();
        assert!(active(&root).is_none());
        assert!(active(&root.open_isolated(work_id).unwrap()).is_none());
        assert!(active(&root.create_isolated("New".into()).unwrap()).is_some());
    }

    #[test]
    fn opting_in_is_local_to_this_device_and_partition() {
        let dir = tempfile::tempdir().unwrap();
        let core = Session::desktop(dir.path(), None).unwrap();
        let before = core.sidebar();
        assert!(core.site_storage().unwrap().saved.is_none());
        core.change_site_storage(None, true).unwrap();
        let saved = core.site_storage().unwrap().saved.unwrap();
        let browser = saved.claim(Engine::Gecko).unwrap();
        fs::write(browser.path().join("record"), b"first").unwrap();
        assert!(core.change_site_storage(None, false).is_err());
        assert_eq!(core.sidebar().sequence, before.sequence);
        assert_eq!(core.sidebar().pending, before.pending);
        core.clear_history().unwrap();
        let isolated = core.create_isolated("Studio".into()).unwrap();
        assert!(isolated.site_storage().unwrap().saved.is_none());
        isolated.change_site_storage(None, true).unwrap();
        let separate = isolated.site_storage().unwrap().saved.unwrap();
        let engine = separate.claim(Engine::Gecko).unwrap();
        assert_ne!(browser.path(), engine.path());
        assert!(!engine.path().join("record").exists());
        drop((engine, browser, isolated, core));
        let next = Session::desktop(dir.path(), None).unwrap();
        let again = next.site_storage().unwrap().saved.unwrap();
        assert_eq!(again.id(), saved.id());
        let browser = again.claim(Engine::Gecko).unwrap();
        assert_eq!(fs::read(browser.path().join("record")).unwrap(), b"first");
    }

    #[test]
    fn an_interrupted_reset_never_reopens_a_retired_profile() {
        let dir = tempfile::tempdir().unwrap();
        let core = Session::desktop(dir.path(), None).unwrap();
        core.change_site_storage(None, true).unwrap();
        let original = core.site_storage().unwrap().saved.unwrap();
        let busy = original.claim(Engine::Chromium).unwrap();
        fs::write(busy.path().join("record"), b"first").unwrap();
        core.change_site_storage(Some(original.id()), true).unwrap();
        let next = core.site_storage().unwrap().saved.unwrap();
        assert_ne!(original.id(), next.id());
        assert!(core.clear_retired_sites().is_err());
        assert!(core.site_storage().unwrap().needs_cleanup);
        assert!(
            core.change_site_storage(Some(original.id()), false)
                .is_err()
        );
        drop((busy, core));
        let core = Session::desktop(dir.path(), None).unwrap();
        let state = core.site_storage().unwrap();
        assert_eq!(state.saved.unwrap().id(), next.id());
        assert!(state.needs_cleanup);
        let page = next.claim(Engine::Chromium).unwrap();
        assert!(!page.path().join("record").exists());
        core.clear_retired_sites().unwrap();
        assert!(original.claim(Engine::Chromium).is_err());
        assert!(!core.site_storage().unwrap().needs_cleanup);
        drop(page);
        core.change_site_storage(Some(next.id()), false).unwrap();
        core.clear_retired_sites().unwrap();
        assert!(core.site_storage().unwrap().saved.is_none());
        assert!(next.claim(Engine::Chromium).is_err());
    }

    #[test]
    fn apple_cleanup_retries_the_retired_store_even_after_reopening_the_browser() {
        let dir = tempfile::tempdir().unwrap();
        let vault = std::sync::Arc::new(crate::storage::tests::MemoryStore::default());
        let core = Session::managed(dir.path(), vault.clone()).unwrap();
        let old = core.site_storage().unwrap().saved.unwrap();
        let page = old.claim_apple_webkit().unwrap();
        core.change_site_storage(Some(old.id()), true).unwrap();
        let current = active(&core).unwrap();
        assert_ne!(old.id(), current);
        assert!(
            core.clear_retired_sites_with_apple_webkit(|_| panic!("view still alive"))
                .is_err()
        );
        drop(page);
        assert!(core.clear_retired_sites().is_err());
        assert!(
            core.clear_retired_sites_with_apple_webkit(|id| {
                assert_eq!(id, old.id());
                anyhow::bail!("OS store is busy")
            })
            .is_err()
        );
        drop(core);
        let reopened = Session::managed(dir.path(), vault).unwrap();
        assert!(reopened.site_storage().unwrap().needs_cleanup);
        let removed = std::cell::Cell::new(None);
        reopened
            .clear_retired_sites_with_apple_webkit(|id| {
                removed.set(Some(id));
                Ok(())
            })
            .unwrap();
        assert_eq!(removed.get(), Some(old.id()));
        assert_eq!(active(&reopened), Some(current));
        assert!(!reopened.site_storage().unwrap().needs_cleanup);
        assert!(old.claim_apple_webkit().is_err());
    }

    #[test]
    fn native_stores_are_stable_across_launches_without_sharing_remote_ids() {
        let dir = tempfile::tempdir().unwrap();
        let core = Session::desktop(dir.path(), None).unwrap();
        let ours = core.mobile_site_id().unwrap();
        assert_ne!(ours, core.files.binding.device.to_string());
        assert_ne!(ours, core.files.binding.stream.scope.to_string());
        let child = core.create_isolated("Work".into()).unwrap();
        let scope = child.isolated_id().unwrap();
        let specific = child.mobile_site_id().unwrap();
        assert_ne!(ours, specific);
        assert_ne!(scope, specific);
        drop((core, child));
        let next = Session::desktop(dir.path(), None).unwrap();
        assert_eq!(next.mobile_site_id().unwrap(), ours);
        assert_eq!(
            next.open_isolated(scope).unwrap().mobile_site_id().unwrap(),
            specific
        );
        assert!(!dir.path().join("sites").exists());
    }

    #[test]
    fn mobile_reset_rotates_just_one_partition_before_deleting_site_data() {
        let dir = tempfile::tempdir().unwrap();
        let core = Session::desktop(dir.path(), None).unwrap();
        let regular = core.mobile_site_id().unwrap();
        let another = core.create_space("Trips".into()).unwrap();
        let _ = core.workspace(another);
        assert_eq!(core.mobile_site_id().unwrap(), regular);
        let work = core.create_isolated("Office".into()).unwrap();
        let scope = work.partition_id().unwrap();
        let office = work.mobile_site_id().unwrap();
        assert!(work.reset_mobile_sites(regular.clone()).is_err());
        let next = work.reset_mobile_sites(office.clone()).unwrap();
        assert_ne!(office, next);
        assert!(work.reset_mobile_sites(office.clone()).is_err());
        assert_eq!(core.mobile_site_id().unwrap(), regular);
        assert!(core.retired_mobile_sites().unwrap().is_empty());
        drop((work, core));
        let core = Session::desktop(dir.path(), None).unwrap();
        let work = core.open_isolated(scope).unwrap();
        assert_eq!(work.mobile_site_id().unwrap(), next);
        assert_eq!(work.retired_mobile_sites().unwrap(), vec![office.clone()]);
        work.finish_mobile_reset(next.clone()).unwrap();
        assert_eq!(work.retired_mobile_sites().unwrap().len(), 1);
        work.finish_mobile_reset(office).unwrap();
        assert!(work.retired_mobile_sites().unwrap().is_empty());
        assert_eq!(work.mobile_site_id().unwrap(), next);
        assert_eq!(core.mobile_site_id().unwrap(), regular);
    }

    #[test]
    fn only_a_generation_that_never_had_webview_can_skip_its_cleanup() {
        let dir = tempfile::tempdir().unwrap();
        let core = Session::desktop(dir.path(), None).unwrap();
        let first = core.android_site_storage(false).unwrap().unwrap();
        let second = core
            .change_android_sites(Some(first.clone()), true, false)
            .unwrap()
            .unwrap();
        drop(core);

        let core = Session::desktop(dir.path(), None).unwrap();
        assert_eq!(core.android_site_storage(true).unwrap().unwrap(), second);
        // The same store is now available to WebView. Downgrading the
        // provider must not forget a profile it might have created.
        assert_eq!(core.android_site_storage(false).unwrap().unwrap(), second);
        let fresh = core
            .change_android_sites(Some(second.clone()), true, false)
            .unwrap()
            .unwrap();
        let retired = core.retired_android_sites().unwrap();
        assert_eq!(retired.len(), 2);
        assert_eq!(retired[0].key, first);
        assert!(!retired[0].webview);
        assert_eq!(retired[1].key, second);
        assert!(retired[1].webview);
        core.finish_mobile_reset(first).unwrap();
        core.finish_mobile_reset(fresh.clone()).unwrap();
        core.change_android_sites(Some(fresh), true, false).unwrap();
        let retired = core.retired_android_sites().unwrap();
        assert_eq!(retired.len(), 2);
        assert!(retired[0].webview);
        assert!(!retired[1].webview);
    }

    #[test]
    fn protected_mobile_persistence_is_opt_in_bound_to_one_grant_and_reversible() {
        let dir = tempfile::tempdir().unwrap();
        let core = Session::desktop(dir.path(), None).unwrap();
        let regular = core.mobile_site_id().unwrap();
        let separate = core.create_isolated("Office".into()).unwrap();
        let office = separate.mobile_site_id().unwrap();
        let password = "Synthetic private test password";
        let child = core
            .create_protected(core.begin_protected().unwrap(), password.into())
            .unwrap();
        let id = child.partition_id().unwrap();
        let sequence = child.sidebar().sequence;
        assert_eq!(child.mobile_site_storage().unwrap(), None);
        assert!(child.change_mobile_sites(None, false).is_err());
        assert!(
            core.change_mobile_sites(Some(regular.clone()), false)
                .is_err()
        );
        assert!(separate.change_mobile_sites(None, true).is_err());
        let saved = child.change_mobile_sites(None, true).unwrap().unwrap();
        assert_ne!(saved, regular);
        assert_ne!(saved, office);
        assert_ne!(saved, id);
        assert!(child.change_mobile_sites(None, true).is_err());
        assert!(
            child
                .change_mobile_sites(Some(office.clone()), false)
                .is_err()
        );
        assert_eq!(child.sidebar().sequence, sequence);
        child.lock().unwrap();
        assert!(child.mobile_site_storage().is_err());
        assert!(
            child
                .change_mobile_sites(Some(saved.clone()), false)
                .is_err()
        );
        assert!(child.retired_mobile_sites().is_err());
        drop(child);
        let reopen = || {
            core.open_protected(core.begin_protected().unwrap(), id.clone(), password.into())
                .unwrap()
        };
        let child = reopen();
        assert_eq!(child.mobile_site_id().unwrap(), saved);
        let fresh = child.reset_mobile_sites(saved.clone()).unwrap();
        assert_ne!(saved, fresh);
        assert!(child.reset_mobile_sites(saved.clone()).is_err());
        assert_eq!(
            child
                .change_mobile_sites(Some(fresh.clone()), false)
                .unwrap(),
            None
        );
        child.lock().unwrap();
        assert!(child.finish_mobile_reset(saved.clone()).is_err());
        drop(child);
        let child = reopen();
        assert_eq!(child.mobile_site_storage().unwrap(), None);
        assert_eq!(
            child.retired_mobile_sites().unwrap(),
            vec![saved.clone(), fresh.clone()]
        );
        child.finish_mobile_reset(saved).unwrap();
        child.finish_mobile_reset(fresh).unwrap();
        assert!(child.retired_mobile_sites().unwrap().is_empty());
        assert_eq!(core.mobile_site_id().unwrap(), regular);
        assert_eq!(separate.mobile_site_id().unwrap(), office);
    }

    #[test]
    fn protected_storage_requires_an_active_grant_and_an_explicit_local_choice() {
        let dir = tempfile::tempdir().unwrap();
        let core = Session::desktop(dir.path(), None).unwrap();
        let child = core
            .create_protected(
                core.begin_protected().unwrap(),
                "Synthetic private test password".into(),
            )
            .unwrap();
        assert!(child.mobile_site_id().is_err());
        assert!(child.site_storage().unwrap().saved.is_none());
        assert!(!dir.path().join("sites").exists());
        let id = child.partition_id().unwrap();
        child.change_site_storage(None, true).unwrap();
        let data = child.site_storage().unwrap().saved.unwrap();
        assert!(core.site_storage().unwrap().saved.is_none());
        {
            let engine = data.claim(Engine::Gecko).unwrap();
            fs::write(engine.path().join("record"), b"work").unwrap();
        }
        child.lock().unwrap();
        assert!(child.site_storage().is_err());
        assert!(child.change_site_storage(Some(data.id()), false).is_err());
        drop(child);
        let reopened = core
            .open_protected(
                core.begin_protected().unwrap(),
                id,
                "Synthetic private test password".into(),
            )
            .unwrap();
        let saved = reopened.site_storage().unwrap().saved.unwrap();
        {
            let engine = saved.claim(Engine::Gecko).unwrap();
            assert_eq!(fs::read(engine.path().join("record")).unwrap(), b"work");
        }
        reopened
            .change_site_storage(Some(data.id()), false)
            .unwrap();
        reopened.clear_retired_sites().unwrap();
        assert!(data.claim(Engine::Gecko).is_err());
        let _ = core.mobile_site_id().unwrap();
        core.lock().unwrap();
        assert!(core.mobile_site_id().is_err());
        assert!(core.change_site_storage(None, true).is_err());
        let sites = dir.path().join("sites");
        if cfg!(windows) {
            assert!(fs::read_dir(sites).unwrap().next().is_none());
        } else {
            assert!(!sites.exists());
        }
    }
}
