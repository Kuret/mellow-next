use super::*;
const DAY: u64 = 86400;
const START: u64 = 100 * DAY;

#[test]
fn the_clock_starts_on_selection_or_clear_and_never_while_temporary() {
    let owner = Id::new_v4();
    let mut record = Record {
        active: Some(owner),
        schedule: Some(Schedule {
            days: 7,
            since: START,
        }),
        ..Default::default()
    };
    assert!(!record.due(START.saturating_sub(1)));
    assert!(!record.due(START + 7 * DAY - 1));
    assert!(record.due(START + 7 * DAY));
    let fresh = Id::new_v4();
    record
        .replace(Some(owner), Some(fresh), START + 10 * DAY)
        .unwrap();
    assert_eq!(record.interval(), 7);
    assert!(!record.due(START + 16 * DAY));
    assert!(record.due(START + 17 * DAY));
    record.replace(Some(fresh), None, START + 18 * DAY).unwrap();
    assert_eq!(record.interval(), 0);
    assert!(!record.due(u64::MAX));
}
#[test]
fn desktop_reopen_rotates_only_the_due_store_before_a_helper_can_reuse_it() {
    use mellow_sites::Engine;
    let dir = tempfile::tempdir().unwrap();
    let core = Session::desktop(dir.path(), None).unwrap();
    let other = core.create_space("Holidays".into()).unwrap();
    core.open_url(other, "https://ridge.test/".into()).unwrap();
    core.change_site_storage(None, true).unwrap();
    let saved = core.open_sites_at(START).unwrap().saved.unwrap();
    let home = saved.claim(Engine::Gecko).unwrap();
    std::fs::write(home.path().join("marker"), "ordinary").unwrap();
    let separate = core.create_isolated("Studio".into()).unwrap();
    let partition = separate.partition_id().unwrap();
    separate.change_site_storage(None, true).unwrap();
    let private = separate.open_sites_at(START).unwrap().saved.unwrap();
    let owner = private.claim(Engine::Gecko).unwrap();
    std::fs::write(owner.path().join("marker"), "private").unwrap();
    drop((owner, home));
    let before = core.sidebar();
    assert!(core.set_site_interval(private.id(), 1).is_err());
    assert!(core.set_site_interval(saved.id(), 2).is_err());
    core.schedule_site_clear(SITES, saved.id(), 7, START)
        .unwrap();
    // Selecting the same interval on day six must not postpone the reset.
    core.schedule_site_clear(SITES, saved.id(), 7, START + 6 * DAY)
        .unwrap();
    assert_eq!(
        core.open_sites_at(START + 7 * DAY - 1)
            .unwrap()
            .saved
            .unwrap()
            .id(),
        saved.id()
    );
    assert_eq!(core.sidebar().sequence, before.sequence);
    assert_eq!(core.sidebar().pending, before.pending);
    drop((separate, core));
    let core = Session::desktop(dir.path(), None).unwrap();
    let state = core.open_sites_at(START + 7 * DAY).unwrap();
    assert!(state.needs_cleanup && state.cleared);
    assert_eq!(state.clear_after_days, 7);
    let next = state.saved.unwrap();
    assert_ne!(saved.id(), next.id());
    assert!(
        !next
            .claim(Engine::Gecko)
            .unwrap()
            .path()
            .join("marker")
            .exists()
    );
    assert!(core.set_site_interval(saved.id(), 0).is_err());
    assert!(!core.open_sites_at(START + 13 * DAY).unwrap().cleared);
    drop(core); // Interrupt before physical erasure.
    let core = Session::desktop(dir.path(), None).unwrap();
    assert_eq!(
        core.open_sites_at(START + 13 * DAY)
            .unwrap()
            .saved
            .unwrap()
            .id(),
        next.id()
    );
    core.clear_retired_sites().unwrap();
    assert!(saved.claim(Engine::Gecko).is_err());
    let separate = core.open_isolated(partition).unwrap();
    let prior = separate.open_sites_at(u64::MAX).unwrap().saved.unwrap();
    assert_eq!(private.id(), prior.id());
    assert_eq!(
        std::fs::read(prior.claim(Engine::Gecko).unwrap().path().join("marker")).unwrap(),
        b"private"
    );
    let later = core.open_sites_at(START + 14 * DAY).unwrap();
    assert!(later.cleared);
    let newest = later.saved.unwrap();
    core.set_site_interval(newest.id(), 0).unwrap();
    assert_eq!(
        core.open_sites_at(u64::MAX).unwrap().saved.unwrap().id(),
        newest.id()
    );
}

#[test]
fn mobile_expiry_is_independent_of_webview_support_and_an_ordinary_space_switch() {
    let dir = tempfile::tempdir().unwrap();
    let core = Session::desktop(dir.path(), None).unwrap();
    let regular = core.prepare_mobile_at(false, START).unwrap().key.unwrap();
    core.create_space("Other".into()).unwrap();
    assert_eq!(core.mobile_site_id().unwrap(), regular);
    let private = core.create_isolated("Studio".into()).unwrap();
    let initial = private.prepare_mobile_at(false, START).unwrap();
    assert!(!initial.cleared);
    let key = initial.key.unwrap();
    assert!(core.set_mobile_site_interval(key.clone(), 30).is_err());
    private
        .schedule_site_clear(MOBILE, key.parse().unwrap(), 30, START)
        .unwrap();
    let same = private
        .prepare_mobile_at(false, START + 30 * DAY - 1)
        .unwrap();
    assert_eq!(same.key.as_ref(), Some(&key));
    assert_eq!(same.clear_after_days, 30);
    let fresh = private.prepare_mobile_at(true, START + 30 * DAY).unwrap();
    assert!(fresh.cleared);
    assert_eq!(fresh.clear_after_days, 30);
    let next = fresh.key.unwrap();
    assert_ne!(next, key);
    let retired = private.retired_android_sites().unwrap();
    assert_eq!(retired.len(), 1);
    assert_eq!(retired[0].key, key);
    assert!(!retired[0].webview);
    let later = private.prepare_mobile_at(false, START + 60 * DAY).unwrap();
    assert!(later.cleared);
    let stale = private.retired_android_sites().unwrap();
    assert_eq!(stale.len(), 2);
    assert!(stale[1].webview);
    assert_eq!(stale[1].key, next);
    assert!(private.set_mobile_site_interval(next.clone(), 0).is_err());
    private.finish_mobile_reset(key).unwrap();
    private.finish_mobile_reset(next).unwrap();
    private
        .set_mobile_site_interval(later.key.clone().unwrap(), 0)
        .unwrap();
    assert_eq!(
        private.prepare_mobile_at(true, u64::MAX).unwrap().key,
        later.key
    );
    assert_eq!(
        core.prepare_mobile_at(true, u64::MAX).unwrap().key,
        Some(regular)
    );
}

#[test]
fn protected_site_timers_require_the_grant_and_go_away_on_opt_out() {
    let dir = tempfile::tempdir().unwrap();
    let core = Session::desktop(dir.path(), None).unwrap();
    let password = "A private synthetic password";
    let child = core
        .create_protected(core.begin_protected().unwrap(), password.into())
        .unwrap();
    let partition = child.partition_id().unwrap();
    assert!(child.prepare_mobile_at(true, START).unwrap().key.is_none());
    let saved = child.change_mobile_sites(None, true).unwrap().unwrap();
    child
        .schedule_site_clear(MOBILE, saved.parse().unwrap(), 1, START)
        .unwrap();
    child.change_site_storage(None, true).unwrap();
    let store = child.open_sites_at(START).unwrap().saved.unwrap();
    child
        .schedule_site_clear(SITES, store.id(), 1, START)
        .unwrap();
    child.lock().unwrap();
    assert!(child.set_site_interval(store.id(), 0).is_err());
    assert!(child.set_mobile_site_interval(saved.clone(), 0).is_err());
    assert!(child.prepare_mobile_at(true, START + DAY).is_err());
    assert!(child.open_sites_at(START + DAY).is_err());
    drop(child);
    let open = core
        .open_protected(core.begin_protected().unwrap(), partition, password.into())
        .unwrap();
    let phone = open.prepare_mobile_at(true, START + DAY).unwrap();
    let desktop = open.open_sites_at(START + DAY).unwrap();
    assert!(phone.cleared && desktop.cleared);
    assert_eq!(open.retired_mobile_sites().unwrap(), vec![saved]);
    open.change_mobile_sites(phone.key, false).unwrap();
    open.change_site_storage(Some(desktop.saved.unwrap().id()), false)
        .unwrap();
    assert_eq!(open.open_sites_at(u64::MAX).unwrap().clear_after_days, 0);
    assert_eq!(
        open.prepare_mobile_at(true, u64::MAX)
            .unwrap()
            .clear_after_days,
        0
    );
}

#[test]
fn a_full_cleanup_journal_never_returns_the_expired_generation() {
    let active = Id::new_v4();
    let mut record = Record {
        active: Some(active),
        schedule: Some(Schedule {
            days: 1,
            since: START,
        }),
        retired: (0..MAX_PENDING).map(|_| Id::new_v4()).collect(),
        ..Default::default()
    };
    assert!(record.open_mobile(false, true, START + DAY).is_err());
    assert_eq!(record.active, Some(active));
    assert!(record.due(START + DAY));
    record.retired.pop();
    let fresh = record.open_mobile(false, true, START + DAY).unwrap();
    assert!(fresh.cleared);
    assert_ne!(fresh.key, Some(active.to_string()));
    assert_eq!(record.retired.last(), Some(&active));
}

#[test]
fn existing_profiles_keep_manual_clearing_until_the_user_chooses_an_interval() {
    let active = Id::new_v4();
    let mut record: Record =
        serde_json::from_value(serde_json::json!({"active":active,"retired":[]})).unwrap();
    let state = record.open_mobile(false, true, u64::MAX).unwrap();
    assert!(!state.cleared);
    assert_eq!(state.clear_after_days, 0);
    assert_eq!(state.key, Some(active.to_string()));
}
