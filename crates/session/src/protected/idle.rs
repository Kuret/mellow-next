use super::Access;
use crate::{LabError, Session};
use mellow_model::Id;
use std::{
    sync::Arc,
    time::{Duration, Instant, SystemTime},
};

const LIMIT: Duration = Duration::from_secs(5 * 60);
const WATCHDOG: Duration = Duration::from_secs(5);

pub(crate) struct Grant {
    pub(super) id: Id,
    last_active: Instant,
    check: Instant,
    wall: SystemTime,
}

impl Grant {
    fn new() -> Self {
        let now = Instant::now();
        Self {
            id: Id::new_v4(),
            last_active: now,
            check: now,
            wall: SystemTime::now(),
        }
    }

    fn valid(&mut self, now: Instant, wall: SystemTime, active: bool) -> bool {
        // A sleeping device can advance either clock. Expire early across a
        // paused program, a backwards wall clock or a missed watchdog interval.
        if now.duration_since(self.last_active) >= LIMIT
            || now.duration_since(self.check) >= WATCHDOG
            || !matches!(wall.duration_since(self.wall),Ok(elapsed) if elapsed < WATCHDOG)
        {
            return false;
        }
        self.wall = wall;
        self.check = now;
        if active {
            self.last_active = now;
        }
        true
    }
}

impl Session {
    pub(super) fn arm(session: &Arc<Self>) -> Result<(), LabError> {
        let Access::Protected(timer) = &session.access else {
            return Err(LabError::Locked);
        };
        let grant = Grant::new();
        let id = grant.id;
        *timer.lock().map_err(|_| LabError::Save)? = Some(grant);
        let handle = Arc::downgrade(session);
        std::thread::Builder::new()
            .name("space-idle".into())
            .spawn(move || {
                loop {
                    std::thread::sleep(Duration::from_secs(1));
                    let Some(session) = handle.upgrade() else {
                        return;
                    };
                    if !session.check_grant(false, Some(id)) {
                        return;
                    }
                }
            })
            .map_err(|_| LabError::Save)?;
        Ok(())
    }

    pub(super) fn check_grant(&self, active: bool, only: Option<Id>) -> bool {
        let Access::Protected(timer) = &self.access else {
            return false;
        };
        let Ok(mut guard) = timer.lock() else {
            return false;
        };
        let Some(grant) = guard.as_mut() else {
            return false;
        };
        if only.is_some_and(|id| id != grant.id) {
            return false;
        }
        if grant.valid(Instant::now(), SystemTime::now(), active) {
            return self.client.snapshot().model.is_some();
        }
        *guard = None;
        let _ = self.lock_client();
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn keeping_a_url_rechecks_the_grant_before_the_next_watchdog_tick() {
        let dir = tempfile::tempdir().unwrap();
        let root = Session::desktop(dir.path(), None).unwrap();
        let child = crate::protected::tests::new_space(&root);
        let Access::Protected(timer) = &child.access else {
            panic!()
        };
        timer.lock().unwrap().as_mut().unwrap().check -= WATCHDOG;
        let result = child.open_in_folder(
            child.sidebar().space_id,
            String::new(),
            "https://private.test/link".into(),
        );
        assert!(matches!(result, Err(crate::LabError::Locked)));
        assert!(child.sidebar().locked);
        assert!(root.sidebar().rows.is_empty());
    }

    #[test]
    fn delayed_undo_and_history_reads_cannot_outlive_a_grant() {
        let dir = tempfile::tempdir().unwrap();
        let root = Session::desktop(dir.path(), None).unwrap();
        let child = crate::protected::tests::new_space(&root);
        let id = child.partition_id().unwrap();
        let url = "https://closed.test/";
        let visit = child.open_url(String::new(), url.into()).unwrap();
        child
            .remember_visit(visit.id.clone(), visit.navigation_id)
            .unwrap();
        child.close_tab(visit.id).unwrap();
        let token = child.saved_tabs(String::new())[0].token.clone();
        let hidden = child
            .open_url(String::new(), "https://hidden.test/".into())
            .unwrap();
        let expire = |s: &Session| {
            let Access::Protected(timer) = &s.access else {
                panic!()
            };
            timer.lock().unwrap().as_mut().unwrap().check -= WATCHDOG;
        };
        let open = || crate::protected::tests::unlock(&root, &id).unwrap();

        expire(&child);
        assert!(child.restore_tab(String::new(), token.clone()).is_err());
        assert!(child.sidebar().locked);
        drop(child);

        let child = open();
        assert_eq!(child.recent()[0].url, url);
        expire(&child);
        assert!(child.recent().is_empty());
        assert!(child.sidebar().locked);
        drop(child);

        let child = open();
        assert!(child.current_visit(hidden.id.clone()).is_some());
        expire(&child);
        assert!(child.current_visit(hidden.id).is_none());
        assert!(child.sidebar().locked);
        drop(child);

        let child = open();
        assert_eq!(child.sidebar().rows.len(), 1);
        expire(&child);
        let side = child.sidebar();
        assert!(side.locked && side.rows.is_empty() && side.spaces.is_empty());
        drop(child);
        assert_eq!(open().restore_tab(String::new(), token).unwrap().url, url);
        assert!(root.sidebar().rows.is_empty());
    }

    #[test]
    fn address_confirmation_cannot_export_after_a_missed_watchdog_tick() {
        let dir = tempfile::tempdir().unwrap();
        let root = Session::desktop(dir.path(), None).unwrap();
        let child = crate::protected::tests::new_space(&root);
        let id = child.partition_id().unwrap();
        let link = child
            .open_url(String::new(), "https://private.test/link".into())
            .unwrap();
        let request = child
            .review_address_move(link.id, root.sidebar().space_id)
            .unwrap();
        let Access::Protected(timer) = &child.access else {
            panic!()
        };
        timer.lock().unwrap().as_mut().unwrap().check -= WATCHDOG;
        assert!(child.confirm_address_move(request).is_err());
        assert!(child.sidebar().locked);
        assert!(child.pending_address_moves().is_empty());
        assert!(root.sidebar().rows.is_empty());
        drop(child);
        let child = crate::protected::tests::unlock(&root, &id).unwrap();
        assert_eq!(child.sidebar().rows.len(), 1);
        assert!(child.pending_address_moves().is_empty());
    }

    #[test]
    fn a_timed_lock_invalidates_the_sidebar_cursor_before_the_next_refresh() {
        let dir = tempfile::tempdir().unwrap();
        let root = Session::desktop(dir.path(), None).unwrap();
        let child = crate::protected::tests::new_space(&root);
        let id = child.partition_id().unwrap();
        child
            .open_url(String::new(), "https://private.test/one".into())
            .unwrap();
        let mut view = child.workspace_patch(String::new(), String::new()).fresh;
        assert_eq!(view.rows.len(), 1);
        let old = view.cursor.clone();
        let Access::Protected(timer) = &child.access else {
            panic!()
        };
        timer.lock().unwrap().as_mut().unwrap().check -= WATCHDOG;
        child.refresh_workspace(&mut view);
        assert!(view.locked && view.rows.is_empty() && view.cursor.is_empty());
        drop(child);
        let again = crate::protected::tests::unlock(&root, &id).unwrap();
        let fresh = again.workspace_patch(String::new(), old);
        assert!(fresh.runs.is_empty());
        assert_eq!(fresh.fresh.rows[0].url, "https://private.test/one");
    }

    #[test]
    fn a_timed_lock_discards_the_zen_chooser() {
        let dir = tempfile::tempdir().unwrap();
        let root = Session::desktop(dir.path(), None).unwrap();
        let child = crate::protected::tests::new_space(&root);
        let bytes=br#"{"spaces":[{"uuid":"s","locked":true}],"tabs":[{"zenSyncId":"t","zenWorkspace":"s","entries":[{"url":"https://private.test/"}]}]}"#.to_vec();
        let choices = child.review_zen(bytes).unwrap();
        assert_eq!(choices.sources.len(), 1);
        assert!(child.zen.lock().unwrap().is_some());
        let Access::Protected(timer) = &child.access else {
            panic!()
        };
        timer.lock().unwrap().as_mut().unwrap().check -= WATCHDOG;
        assert!(!child.protected_active());
        assert!(child.zen.lock().unwrap().is_none());
        assert!(child.select_zen_source(choices.ticket, 0).is_err());
    }

    #[test]
    fn reading_for_an_hour_is_active_then_the_full_idle_period_starts() {
        let mut grant = Grant::new();
        let (start, wall) = (grant.check, grant.wall);
        for i in 1..3600 + LIMIT.as_secs() {
            let d = Duration::from_secs(i);
            assert!(grant.valid(start + d, wall + d, i <= 3600));
        }
        let deadline = Duration::from_secs(3600) + LIMIT;
        assert!(!grant.valid(start + deadline, wall + deadline, true));
    }

    #[test]
    fn a_display_report_cannot_reopen_a_closed_or_suspended_space() {
        let dir = tempfile::tempdir().unwrap();
        let root = Session::desktop(dir.path(), None).unwrap();
        let child = crate::protected::tests::new_space(&root);
        assert!(child.protected_display(true));
        let Access::Protected(timer) = &child.access else {
            panic!()
        };
        timer.lock().unwrap().as_mut().unwrap().check -= WATCHDOG;
        assert!(!child.protected_display(true));
        assert!(child.sidebar().locked);
        assert!(!child.protected_display(false));
    }

    #[test]
    fn choosing_an_empty_space_renews_only_an_unexpired_grant() {
        let dir = tempfile::tempdir().unwrap();
        let root = Session::desktop(dir.path(), None).unwrap();
        let child = crate::protected::tests::new_space(&root);
        let Access::Protected(timer) = &child.access else {
            panic!()
        };
        let old = Instant::now() - (LIMIT - Duration::from_secs(5));
        timer.lock().unwrap().as_mut().unwrap().last_active = old;
        assert!(child.protected_active());
        assert!(child.protected_display(false));
        assert_eq!(timer.lock().unwrap().as_ref().unwrap().last_active, old);
        // Selecting an open Space is local input, including when its last
        // live page has been evicted and cannot report a visible frame.
        let selected = Instant::now();
        assert!(child.protected_input());
        assert!(timer.lock().unwrap().as_ref().unwrap().last_active >= selected);
        timer.lock().unwrap().as_mut().unwrap().last_active = Instant::now() - LIMIT;
        assert!(!child.protected_input());
        assert!(child.sidebar().locked);
    }

    #[test]
    fn frequent_checks_do_not_renew_idle_time() {
        let mut grant = Grant::new();
        let (start, wall) = (grant.check, grant.wall);
        for i in 1..300 {
            let d = Duration::from_secs(i);
            assert!(grant.valid(start + d, wall + d, false));
        }
        assert!(!grant.valid(start + LIMIT, wall + LIMIT, true));
    }

    #[test]
    fn input_extends_the_deadline_but_suspend_always_expires_it() {
        let mut grant = Grant::new();
        let (start, wall) = (grant.check, grant.wall);
        for i in 1..=370 {
            let d = Duration::from_secs(i);
            assert!(grant.valid(start + d, wall + d, i == 110));
        }
        assert!(!grant.valid(grant.check, grant.wall + WATCHDOG, true));
        assert!(!grant.valid(grant.check + WATCHDOG, grant.wall, true));
        assert!(!grant.valid(grant.check, grant.wall - Duration::from_secs(1), true));
    }
}
