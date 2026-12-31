use super::*;
use crate::{Action, DropTarget};
use serde_json::json;

fn data() -> Vec<u8> {
    serde_json::to_vec(&json!({
        "lastCollected": 1730010000111u64,
        "spaces":[{"uuid":"s","name":"Travel"},{"uuid":"p","locked":true}],
        "folders":[{"id":"f","name":"Notes","workspaceId":"s"}],
        "tabs":[
            {"zenSyncId":"tile","zenEssential":true,"entries":[{"url":"https://lake.test/next","title":"Next"}],
                "_zenPinnedInitialState":{"entry":{"url":"https://lake.test/","title":"Lake"}}},
            {"zenSyncId":"a","zenWorkspace":"s","groupId":"f","entries":[{"url":"https://ridge.test/","title":"Ridge"}]},
            {"zenSyncId":"b","zenWorkspace":"p","entries":[{"url":"https://private.test/"}]},
            {"zenSyncId":"c","zenWorkspace":"s","entries":[{"url":"file:///sensitive"}]}
        ],
        "formdata":{"key":"do not persist this"}
    })).unwrap()
}

fn setup() -> (tempfile::TempDir, Session) {
    let dir = tempfile::tempdir().unwrap();
    let session = Session::desktop(dir.path(), None).unwrap();
    (dir, session)
}

#[test]
fn current_addresses_for_ordinary_pins_leave_essentials_alone() {
    let (_directory, session) = setup();
    let mut snapshot: serde_json::Value = serde_json::from_slice(&data()).unwrap();
    for host in ["lake", "valley"] {
        snapshot["tabs"].as_array_mut().unwrap().push(json!({
            "zenSyncId":host, "zenWorkspace":"s", "pinned":true,
            "entries":[{"url":format!("https://{host}.test/article")}],
            "_zenPinnedInitialState":{"entry":{"url":format!("https://{host}.test/")}}
        }));
    }
    let report = session
        .review_zen(serde_json::to_vec(&snapshot).unwrap())
        .unwrap();
    assert_eq!(report.pins.len(), 3);
    let ordinary: Vec<_> = report
        .pins
        .into_iter()
        .filter(|p| !p.essential)
        .map(|p| p.tab)
        .collect();
    assert_eq!(ordinary.len(), 2);
    let space = session.confirm_zen(report.ticket, ordinary).unwrap();
    let imported = session.workspace(space);
    assert_eq!(imported.essentials[0].url, "https://lake.test/");
    let urls: Vec<_> = imported
        .rows
        .iter()
        .filter(|row| !row.folder)
        .map(|r| r.url.as_str())
        .collect();
    assert_eq!(
        urls,
        [
            "https://ridge.test/",
            "https://lake.test/article",
            "https://valley.test/article"
        ]
    );
}

#[test]
fn preview_requires_explicit_one_time_consent_for_the_exact_review() {
    let (dir, s) = setup();
    let first = s.review_zen(data()).unwrap();
    assert!(first.can_import && !first.only_pins && !first.paired);
    assert_eq!(
        (first.spaces, first.tabs, first.folders, first.essentials),
        (1, 1, 1, 1)
    );
    assert_eq!(
        (
            first.protected_spaces,
            first.protected_tabs,
            first.skipped_tabs
        ),
        (1, 1, 1)
    );
    assert_eq!(first.pins.len(), 1);
    assert_eq!(
        first.protected_note.as_deref(),
        Some("Skipped private, locked or container data · 1 Space · 1 tab")
    );
    assert_eq!(
        first.skipped_note.as_deref(),
        Some("Unsupported or incomplete items skipped · 1 tab")
    );
    assert_eq!(first.collected_ms, Some(1730010000111));
    assert_eq!(s.client.snapshot().pending, 0);
    assert!(s.before_import(String::new()).unwrap().is_none());
    s.cancel_zen(first.ticket.clone());
    assert!(s.confirm_zen(first.ticket, vec![]).is_err());
    let a = s.review_zen(data()).unwrap();
    let b = s.review_zen(data()).unwrap();
    s.cancel_zen(a.ticket.clone());
    assert!(s.confirm_zen(a.ticket, vec![]).is_err());
    assert!(
        s.confirm_zen(b.ticket, vec![Id::new_v4().to_string()])
            .is_err()
    );
    let c = s.review_zen(data()).unwrap();
    s.lock().unwrap();
    assert!(matches!(s.review_zen(data()), Err(LabError::Locked)));
    assert!(matches!(
        s.before_import(String::new()),
        Err(LabError::Locked)
    ));
    s.unlock().unwrap();
    assert!(s.confirm_zen(c.ticket, vec![]).is_err());
    assert_eq!(s.client.snapshot().pending, 0);
    let stale = s.review_zen(data()).unwrap();
    s.create_space("Mine".into()).unwrap();
    assert!(matches!(
        s.confirm_zen(stale.ticket, vec![]),
        Err(LabError::ZenChanged)
    ));
    let last = s.review_zen(data()).unwrap();
    drop(s);
    let restored = Session::desktop(dir.path(), None).unwrap();
    assert!(restored.confirm_zen(last.ticket, vec![]).is_err());
    assert_eq!(restored.sidebar().spaces.len(), 2);
    assert!(restored.sidebar().essentials.is_empty());
    assert_eq!(restored.client.snapshot().pending, 1);
}

#[test]
fn imported_tabs_stay_unloaded_and_recovery_never_overwrites_current_data() {
    let (dir, s) = setup();
    let src = dir.path().join("zen-sessions.json");
    std::fs::write(&src, data()).unwrap();
    let own = s.create_space("Work".into()).unwrap();
    let folder = s
        .perform(Action::NewFolder, own.clone(), "Drafts".into())
        .unwrap();
    let old = s
        .open_url(own.clone(), "https://work.test/".into())
        .unwrap();
    s.relocate(old.id.clone(), DropTarget::Inside, folder)
        .unwrap();
    let prior = s.client.snapshot().model.clone().unwrap();
    let report = s.review_zen_file(&src).unwrap();
    let first = s
        .confirm_zen(report.ticket.clone(), vec![report.pins[0].tab.clone()])
        .unwrap();
    assert!(s.confirm_zen(report.ticket, vec![]).is_err());
    assert_eq!(std::fs::read(&src).unwrap(), data());
    let imported = s.workspace(first.clone());
    assert_eq!(&imported.space_name, "Travel");
    assert_eq!(&imported.essentials[0].url, "https://lake.test/next");
    assert_eq!(&imported.essentials[0].title, "Next");
    assert_eq!(imported.rows.len(), 2);
    assert_eq!(imported.rows[1].parent_id, imported.rows[0].id);
    assert_eq!(imported.rows[1].url, "https://ridge.test/");
    assert!(s.recent().is_empty());
    assert!(s.probe.get().is_none());
    assert_eq!(
        s.client
            .read_local::<Option<Model>>(BEFORE_IMPORT)
            .unwrap()
            .as_ref(),
        Some(prior.as_ref())
    );
    s.close_tab(imported.rows[1].id.clone()).unwrap();
    s.close_tab(old.id.clone()).unwrap();
    s.checkpoint().unwrap();
    drop(s);
    let s = Session::desktop(dir.path(), None).unwrap();
    let second = s.review_zen(data()).unwrap();
    assert!(!second.can_import);
    assert_eq!(second.existing, 4);
    assert!(s.confirm_zen(second.ticket, vec![]).is_err());
    assert_eq!(s.workspace(first).rows.len(), 1);
    let previous = s.before_import(own.clone()).unwrap().unwrap();
    assert_eq!(previous.spaces.len(), 2);
    assert_eq!(previous.rows.len(), 2);
    assert_eq!(previous.rows[1].id, old.id);
    assert_eq!(previous.rows[1].url, "https://work.test/");
    assert_eq!(s.workspace(own).rows.len(), 1);
    s.forget_before_import().unwrap();
    assert!(s.before_import(String::new()).unwrap().is_none());
    assert_eq!(s.sidebar().spaces.len(), 3);
    for entry in std::fs::read_dir(dir.path()).unwrap().flatten() {
        if entry.path() == src {
            continue;
        }
        let bytes = crate::tests::profile_bytes(&entry.path()).unwrap();
        for secret in [
            "do not persist this",
            "lake.test",
            "ridge.test",
            "work.test",
            "private.test",
            "sensitive",
        ] {
            assert!(!bytes.windows(secret.len()).any(|x| x == secret.as_bytes()));
        }
    }
}

#[test]
fn files_are_read_only_explicit_and_bounded() {
    let (dir, s) = setup();
    let big = dir.path().join("sparse");
    File::create(&big)
        .unwrap()
        .set_len(zen_file_limit() as u64 + 1)
        .unwrap();
    assert!(matches!(s.review_zen_file(&big), Err(LabError::ZenSize)));
    assert!(matches!(
        s.review_zen_file(dir.path()),
        Err(LabError::ZenFormat)
    ));
    assert!(matches!(
        s.review_zen(b"mozLz40\0zzz".to_vec()),
        Err(LabError::ZenFormat)
    ));
    assert_eq!(s.client.snapshot().pending, 0);
    let report = s.review_zen(data()).unwrap();
    s.confirm_zen(report.ticket, vec![]).unwrap();
    assert_eq!(s.sidebar().essentials[0].url, "https://lake.test/");
}

#[test]
fn large_offline_import_is_durable_as_a_single_local_change() {
    let (dir, s) = setup();
    let tabs: Vec<_> = (0..1000).map(|i|json!({
        "zenSyncId":i.to_string(),"zenWorkspace":"w","entries":[{"url":format!("https://test.invalid/{i}")}]
    })).collect();
    let bytes = serde_json::to_vec(&json!({"spaces":[{"uuid":"w","name":"Unsorted"}],"tabs":tabs}))
        .unwrap();
    let before = s.client.snapshot();
    let report = s.review_zen(bytes.clone()).unwrap();
    assert_eq!(report.tabs, 1000);
    let sid = s.confirm_zen(report.ticket, vec![]).unwrap();
    assert_eq!(before.pending, 0);
    assert_eq!(s.client.snapshot().pending, 1001);
    drop(s);
    let s = Session::desktop(dir.path(), None).unwrap();
    let view = s.workspace(sid);
    assert_eq!(view.rows.len(), 1000);
    assert_eq!(view.rows[999].url, "https://test.invalid/999");
    let review = s.review_zen(bytes).unwrap();
    assert_eq!(review.existing, 1001);
    assert!(!review.can_import);
}
#[test]
fn a_file_read_cannot_recreate_a_review_after_lock_or_replace_a_newer_choice() {
    let (_dir, s) = setup();
    let stale = s.review_snapshot(None, || {
        s.lock().unwrap();
        s.unlock().unwrap();
        Ok(Files::from(data()))
    });
    assert!(matches!(stale, Err(LabError::ZenChanged)));
    let mut current = None;
    let stale = s.review_snapshot(None, || {
        current = Some(s.review_zen(data()).unwrap());
        Ok(Files::from(data()))
    });
    assert!(matches!(stale, Err(LabError::ZenChanged)));
    assert!(s.confirm_zen(current.unwrap().ticket, vec![]).is_ok());
}
fn mixed() -> Vec<u8> {
    let mut snapshot: serde_json::Value = serde_json::from_slice(&data()).unwrap();
    snapshot["spaces"][0]["containerTabId"] = json!(7);
    snapshot["spaces"][1]["name"] = json!("Locked notes");
    snapshot["tabs"][0]["userContextId"] = json!(7);
    snapshot["tabs"].as_array_mut().unwrap().push(json!({
        "zenWorkspace":"s","userContextId":8, "zenSyncId":"other",
        "entries":[{"url":"https://separate.test/"}]
    }));
    serde_json::to_vec(&snapshot).unwrap()
}

#[test]
fn choose_a_single_container_before_reviewing_its_urls() {
    let (_dir, root) = setup();
    let work = root.create_isolated("Field notes".into()).unwrap();
    let before = work
        .open_url(String::new(), "https://existing.test/".into())
        .unwrap();
    let choices = work.review_zen(mixed()).unwrap();
    assert_eq!(choices.destination.as_deref(), Some("Field notes"));
    assert_eq!(choices.sources.len(), 2);
    assert_eq!(choices.sources[0].label, "Container 7");
    assert_eq!(choices.sources[1].label, "Container 8");
    assert!(choices.pins.is_empty() && !choices.can_import);
    assert!(!format!("{choices:?}").contains(".test/"));
    assert!(work.confirm_zen(choices.ticket.clone(), vec![]).is_err());
    assert!(work.select_zen_source(choices.ticket.clone(), 2).is_err());
    assert!(root.select_zen_source(choices.ticket.clone(), 0).is_err());
    let review = work.select_zen_source(choices.ticket.clone(), 0).unwrap();
    assert_ne!(review.ticket, choices.ticket);
    assert_eq!(review.source.as_deref(), Some("Container 7"));
    assert!(review.sources.is_empty() && review.can_import);
    assert_eq!(review.pins.len(), 1);
    assert_eq!(review.folders, 2);
    assert!(work.confirm_zen(choices.ticket, vec![]).is_err());
    assert!(root.confirm_zen(review.ticket.clone(), vec![]).is_err());
    assert_eq!(
        work.confirm_zen(review.ticket, vec![review.pins[0].tab.clone()])
            .unwrap(),
        HOME.to_string()
    );
    let live = work.sidebar();
    assert_eq!(live.essentials[0].url, "https://lake.test/next");
    assert_eq!(live.rows.len(), 4);
    assert_eq!(live.rows[3].url, "https://ridge.test/");
    assert!(work.recent().is_empty() && work.probe.get().is_none());
    let backup = work.before_import(String::new()).unwrap().unwrap();
    assert_eq!(backup.rows.len(), 1);
    assert_eq!(backup.rows[0].id, before.id);
    assert!(root.before_import(String::new()).unwrap().is_none());
    assert!(root.sidebar().rows.is_empty() && root.sidebar().essentials.is_empty());
    let another = work.review_zen(mixed()).unwrap();
    work.rename_space(String::new(), "Updated".into()).unwrap();
    assert!(matches!(
        work.select_zen_source(another.ticket, 1),
        Err(LabError::ZenChanged)
    ));
    let choices = work.review_zen(mixed()).unwrap();
    assert!(
        !work
            .select_zen_source(choices.ticket, 0)
            .unwrap()
            .can_import
    );
    work.forget_before_import().unwrap();
    assert!(work.before_import(String::new()).unwrap().is_none());
}

#[test]
fn locked_sources_and_their_recovery_copy_stay_in_the_password_space() {
    let (_dir, root) = setup();
    let password = "Synthetic protected import".to_string();
    let child = root
        .create_protected(root.begin_protected().unwrap(), password.clone())
        .unwrap();
    let id = root.protected_spaces().remove(0).id;
    let initial = child.review_zen(mixed()).unwrap();
    assert_eq!(initial.sources.len(), 3);
    assert!(initial.sources[2].label.contains("Locked notes"));
    let secret = child.select_zen_source(initial.ticket, 2).unwrap();
    assert_eq!((secret.folders, secret.tabs, secret.essentials), (1, 1, 0));
    root.lock_protected_spaces().unwrap();
    assert!(child.zen.lock().unwrap().is_none());
    assert!(matches!(
        child.confirm_zen(secret.ticket.clone(), vec![]),
        Err(LabError::Locked)
    ));
    assert!(matches!(child.review_zen(mixed()), Err(LabError::Locked)));
    drop(child);
    let child = root
        .open_protected(root.begin_protected().unwrap(), id, password)
        .unwrap();
    assert!(child.confirm_zen(secret.ticket, vec![]).is_err());
    let fresh = child.review_zen(mixed()).unwrap();
    let secret = child.select_zen_source(fresh.ticket, 2).unwrap();
    child.confirm_zen(secret.ticket, vec![]).unwrap();
    assert_eq!(child.sidebar().rows[1].url, "https://private.test/");
    assert!(
        root.find_tabs(String::new(), "private".to_string(), 9)
            .is_empty()
    );
    assert!(child.before_import(String::new()).unwrap().is_some());
    child.lock().unwrap();
    assert!(child.before_import(String::new()).is_err());
    assert!(child.forget_before_import().is_err());
}

#[test]
fn offline_import_reaches_only_the_matching_isolated_stream() {
    use crate::peers::{paired, wait_for};
    let dir = tempfile::tempdir().unwrap();
    let (service, task, a, b) = paired(dir.path());
    let x = a.create_isolated("Trip".into()).unwrap();
    let id = x.isolated_id().unwrap();
    wait_for("the isolated Space", || !b.isolated_spaces().is_empty());
    let y = b.open_isolated(id).unwrap();
    // No initial sidebar poll between opening the Space and reviewing a
    // file. The chooser should reflect the first replay on this connection.
    let first = y.review_zen(mixed()).unwrap();
    assert_eq!(first.destination.as_deref(), Some("Trip"));
    let review = y.select_zen_source(first.ticket, 0).unwrap();
    y.cancel_zen(review.ticket);
    a.set_online(false);
    wait_for("pause before import", || !x.sidebar().connected);
    let chooser = x.review_zen(mixed()).unwrap();
    let review = x.select_zen_source(chooser.ticket, 0).unwrap();
    assert!(review.paired);
    x.confirm_zen(review.ticket, vec![]).unwrap();
    assert!(y.sidebar().rows.is_empty());
    a.set_online(true);
    wait_for("offline import", || {
        y.sidebar().rows.len() == 3 && y.sidebar().essentials.len() == 1
    });
    assert_eq!(y.sidebar().rows[2].url, "https://ridge.test/");
    assert!(y.recent().is_empty() && y.probe.get().is_none());
    assert!(y.before_import(String::new()).unwrap().is_none());
    assert!(b.sidebar().rows.is_empty() && b.sidebar().essentials.is_empty());
    let chooser = y.review_zen(mixed()).unwrap();
    assert!(!y.select_zen_source(chooser.ticket, 0).unwrap().can_import);
    task.abort();
    drop((x, y, a, b, service));
}

fn stale(result: Result<String, LabError>) -> bool {
    matches!(result, Err(LabError::ZenChanged))
}

#[test]
fn pages_refreshing_during_a_review_keep_its_consent_and_reach_the_recovery_copy() {
    let (_dir, s) = setup();
    let own = s.create_space("Work".into()).unwrap();
    let clock = s
        .open_url(own.clone(), "https://clock.test/".into())
        .unwrap();
    let tick = |navigation: &str, title: &str| {
        s.describe(clock.id.clone(), navigation.into(), title.into())
            .unwrap()
    };
    let first = s.review_zen(data()).unwrap();
    assert!(tick(&clock.navigation_id, "12:00:01"));
    // A review of the refreshed sidebar plans and counts exactly the same.
    let mut second = s.review_zen(data()).unwrap();
    assert!(stale(s.confirm_zen(first.ticket.clone(), vec![])));
    let ticket = std::mem::replace(&mut second.ticket, first.ticket.clone());
    assert_eq!(format!("{second:?}"), format!("{first:?}"));
    let reviewed = s.client.snapshot().model.clone().unwrap();

    let visit = s
        .navigate(
            clock.id.clone(),
            clock.navigation_id.clone(),
            "https://clock.test/alarm".into(),
        )
        .unwrap();
    assert!(tick(&visit.navigation_id, "12:00:02"));
    let latest = s.client.snapshot().model.clone().unwrap();
    assert_ne!(reviewed, latest);
    let space = s.confirm_zen(ticket, vec![]).unwrap();
    let imported = s.workspace(space);
    assert_eq!(imported.space_name, "Travel");
    assert_eq!(imported.essentials[0].url, "https://lake.test/");
    assert_eq!(imported.rows[1].url, "https://ridge.test/");

    // Recovery is the sidebar at commit. The reviewed copy is already older.
    assert_eq!(
        s.client
            .read_local::<Option<Model>>(BEFORE_IMPORT)
            .unwrap()
            .as_ref(),
        Some(latest.as_ref())
    );
    let previous = s.before_import(own.clone()).unwrap().unwrap();
    assert_eq!(previous.spaces.len(), 2);
    assert!(previous.essentials.is_empty());
    let page = |side: &Sidebar| {
        assert_eq!(side.rows.len(), 1);
        (side.rows[0].title.clone(), side.rows[0].url.clone())
    };
    let now = ("12:00:02".to_owned(), "https://clock.test/alarm".to_owned());
    assert_eq!(page(&previous), now);
    assert_eq!(page(&s.workspace(own)), now);
}

#[test]
fn any_other_edit_during_a_review_still_requires_a_new_one() {
    let (_dir, s) = setup();
    let own = s.create_space("Work".into()).unwrap();
    let folder = s
        .perform(Action::NewFolder, own.clone(), "Drafts".into())
        .unwrap();
    let tab = s
        .open_url(own.clone(), "https://clock.test/".into())
        .unwrap();
    let id = || tab.id.clone();

    // A page title is not a way around the lock or the one-time ticket.
    let locked = s.review_zen(data()).unwrap();
    assert!(
        s.describe(id(), tab.navigation_id.clone(), "12:00:01".into())
            .unwrap()
    );
    s.lock().unwrap();
    s.unlock().unwrap();
    assert!(stale(s.confirm_zen(locked.ticket, vec![])));

    let edits: [(&str, &dyn Fn()); 8] = [
        ("name", &|| {
            s.perform(Action::Rename, id(), "Mine".into()).unwrap();
        }),
        ("engine", &|| {
            s.perform(Action::TabEngine, id(), String::new()).unwrap();
        }),
        ("place", &|| {
            s.relocate(id(), DropTarget::Inside, folder.clone())
                .unwrap()
        }),
        ("new tab", &|| {
            s.open_url(own.clone(), "https://later.test/".into())
                .unwrap();
        }),
        ("Space engine", &|| {
            s.perform(Action::SpaceEngine, own.clone(), String::new())
                .unwrap();
        }),
        ("default engine", &|| {
            s.perform(Action::GlobalEngine, String::new(), String::new())
                .unwrap();
        }),
        ("Space name", &|| {
            s.rename_space(own.clone(), "Office".into()).unwrap()
        }),
        ("closed tab", &|| s.close_tab(id()).unwrap()),
    ];
    for (changed, edit) in edits {
        let review = s.review_zen(data()).unwrap();
        edit();
        assert!(stale(s.confirm_zen(review.ticket, vec![])), "{changed}");
    }
    let live = s.sidebar();
    assert_eq!(live.spaces.len(), 2);
    assert!(live.essentials.is_empty());
    assert!(s.before_import(String::new()).unwrap().is_none());
}

fn with_anchored_folder(bytes: &[u8]) -> Vec<u8> {
    // The new folder is anchored after a tab from the earlier import.
    let mut snapshot: serde_json::Value = serde_json::from_slice(bytes).unwrap();
    snapshot["folders"].as_array_mut().unwrap().push(json!({
        "id":"g","name":"Later","workspaceId":"s","parentId":"f",
        "prevSiblingInfo":{"type":"tab","id":"a"}
    }));
    serde_json::to_vec(&snapshot).unwrap()
}

#[test]
fn an_isolated_source_rechecks_the_reviewed_anchor_before_showing_the_plan() {
    let (_dir, root) = setup();
    let work = root.create_isolated("Field notes".into()).unwrap();
    let choices = work.review_zen(mixed()).unwrap();
    let review = work.select_zen_source(choices.ticket, 0).unwrap();
    work.confirm_zen(review.ticket, vec![]).unwrap();

    let choices = work.review_zen(with_anchored_folder(&mixed())).unwrap();
    let anchor = work
        .sidebar()
        .rows
        .into_iter()
        .find(|row| row.url == "https://ridge.test/")
        .unwrap();
    assert!(
        work.describe(anchor.id, anchor.navigation_id, "Live".into())
            .unwrap()
    );
    assert!(matches!(
        work.select_zen_source(choices.ticket, 0),
        Err(LabError::ZenChanged)
    ));
}

#[test]
fn a_page_the_plan_names_must_be_the_one_reviewed() {
    let (_dir, s) = setup();
    let first = s.review_zen(data()).unwrap();
    let space = s.confirm_zen(first.ticket, vec![]).unwrap();
    let anchored = with_anchored_folder(&data());
    let retitle = |row: &crate::Row, title: &str| {
        s.describe(row.id.clone(), row.navigation_id.clone(), title.into())
            .unwrap()
    };
    let side = s.workspace(space.clone());
    let (anchor, tile) = (&side.rows[1], &side.essentials[0]);
    assert_eq!(anchor.url, "https://ridge.test/");

    let review = s.review_zen(anchored.clone()).unwrap();
    assert_eq!((review.folders, review.existing), (1, 4));
    assert!(retitle(anchor, "Ridge · live"));
    assert!(stale(s.confirm_zen(review.ticket, vec![])));
    assert_eq!(s.workspace(space.clone()).rows.len(), 2);

    let review = s.review_zen(anchored).unwrap();
    assert!(retitle(tile, "Lake · 3 new"));
    s.confirm_zen(review.ticket, vec![]).unwrap();
    let side = s.workspace(space);
    assert_eq!(side.essentials[0].title, "Lake · 3 new");
    assert_eq!(side.rows[1].title, "Ridge · live");
    assert_eq!(side.rows[2].title, "Later");
    assert_eq!(side.rows[2].parent_id, side.rows[0].id);
}

#[test]
fn an_isolated_choice_survives_page_refreshes_but_not_a_renamed_destination() {
    let (_dir, root) = setup();
    let work = root.create_isolated("Field notes".into()).unwrap();
    let live = work
        .open_url(String::new(), "https://existing.test/".into())
        .unwrap();
    let choices = work.review_zen(mixed()).unwrap();
    assert!(
        work.describe(
            live.id.clone(),
            live.navigation_id.clone(),
            "1 unread".into()
        )
        .unwrap()
    );
    let review = work.select_zen_source(choices.ticket, 0).unwrap();
    assert_eq!(review.destination.as_deref(), Some("Field notes"));
    assert_eq!(review.source.as_deref(), Some("Container 7"));
    assert_eq!((review.folders, review.tabs, review.pins.len()), (2, 1, 1));
    work.navigate(
        live.id.clone(),
        live.navigation_id,
        "https://existing.test/inbox".into(),
    )
    .unwrap();
    work.confirm_zen(review.ticket, vec![]).unwrap();
    assert_eq!(work.sidebar().rows.len(), 4);
    let backup = work.before_import(String::new()).unwrap().unwrap();
    assert_eq!(backup.rows.len(), 1);
    assert_eq!(backup.rows[0].id, live.id);
    assert_eq!(backup.rows[0].url, "https://existing.test/inbox");
    assert!(root.before_import(String::new()).unwrap().is_none());
    assert!(root.sidebar().rows.is_empty() && root.sidebar().essentials.is_empty());

    let choices = work.review_zen(mixed()).unwrap();
    let review = work.select_zen_source(choices.ticket, 1).unwrap();
    assert!(review.can_import);
    work.rename_space(String::new(), "Updated".into()).unwrap();
    assert!(stale(work.confirm_zen(review.ticket, vec![])));
    assert_eq!(work.sidebar().rows.len(), 4);
}

#[test]
fn no_container_is_a_source_choice_only_in_an_open_isolated_space() {
    let (_dir, root) = setup();
    let work = root.create_isolated("Field notes".into()).unwrap();
    let mut snapshot: serde_json::Value = serde_json::from_slice(&mixed()).unwrap();
    snapshot["tabs"][1]["userContextId"] = json!(0);
    let bytes = serde_json::to_vec(&snapshot).unwrap();
    let plain = root.review_zen(bytes.clone()).unwrap();
    assert!(!plain.can_import && plain.sources.is_empty());
    assert_eq!(plain.protected_tabs, 5);
    let choices = work.review_zen(bytes).unwrap();
    let label = "No container · Space 1 · Travel";
    let index = choices
        .sources
        .iter()
        .position(|choice| choice.label == label)
        .unwrap();
    let review = work
        .select_zen_source(choices.ticket, index as u32)
        .unwrap();
    assert_eq!(review.source.as_deref(), Some(label));
    assert_eq!((review.folders, review.tabs, review.essentials), (2, 1, 0));
    work.confirm_zen(review.ticket, vec![]).unwrap();
    let shown = work.sidebar();
    assert_eq!(shown.rows[2].url, "https://ridge.test/");
    assert!(shown.essentials.is_empty() && root.sidebar().rows.is_empty());
}

fn extra_tabs() -> Vec<u8> {
    serde_json::to_vec(&json!({
        "session":{"lastUpdate":1729000000000u64},
        "windows":[{
            "spaces":[{"uuid":"s","name":"Travel"},{"uuid":"p","locked":true}],
            "tabs":[
                {"zenSyncId":"a","zenWorkspace":"s","entries":[{"url":"https://ignored.test/"}]},
                {"zenSyncId":"new","zenWorkspace":"s","entries":[{"url":"https://valley.test/"}]},
                {"zenSyncId":"container","zenWorkspace":"s","userContextId":4,"entries":[{"url":"https://work.test/"}]},
                {"zenSyncId":"locked","zenWorkspace":"p","entries":[{"url":"https://locked.test/"}]}
            ]
        }]
    })).unwrap()
}

#[test]
fn one_consent_covers_both_files_regardless_of_picker_order() {
    let (dir, s) = setup();
    let side = dir.path().join("zen-sessions.jsonlz4");
    let other = dir.path().join("sessionstore.jsonlz4");
    std::fs::write(&side, data()).unwrap();
    std::fs::write(&other, extra_tabs()).unwrap();
    assert!(matches!(
        s.review_zen_file(&other),
        Err(LabError::ZenFiles(Error::MissingSidebar))
    ));
    assert!(matches!(
        s.review_zen_paths(&[&other, &side, &side], None),
        Err(LabError::ZenFiles(Error::Mismatch))
    ));
    let first = s.review_zen_file(&side).unwrap();
    assert_eq!(first.open_tabs, None);
    let next = s
        .review_zen_paths(&[&other, &side], Some(&first.ticket))
        .unwrap();
    assert_ne!(first.ticket, next.ticket);
    assert_eq!((next.tabs, next.open_tabs), (2, Some(1)));
    assert_eq!(next.open_collected_ms, Some(1729000000000));
    assert!(s.sidebar().rows.is_empty());
    assert!(s.confirm_zen(first.ticket, vec![]).is_err());
    let saved = s.confirm_zen(next.ticket, vec![]).unwrap();
    let live = s.workspace(saved);
    assert_eq!(live.rows[2].url, "https://valley.test/");
    let repeat = s.review_zen_pair(data(), extra_tabs(), None).unwrap();
    assert_eq!(repeat.open_tabs, Some(0));
    assert!(!repeat.can_import);
    assert_eq!(std::fs::read(&side).unwrap(), data());
    assert_eq!(std::fs::read(&other).unwrap(), extra_tabs());
}

#[test]
fn a_failed_addition_keeps_the_first_review_but_cancellation_wins() {
    let (_dir, s) = setup();
    let ticket = s.review_zen(data()).unwrap().ticket;
    assert!(matches!(
        s.review_zen_pair(data(), data(), Some(ticket.clone())),
        Err(LabError::ZenFiles(Error::Mismatch))
    ));
    assert!(s.confirm_zen(ticket, vec![]).is_ok());

    let work = s.create_isolated("Separate".into()).unwrap();
    let ticket = work.review_zen(mixed()).unwrap().ticket;
    let pending = work.review_snapshot(Some(&ticket), || {
        work.cancel_zen(ticket.clone());
        Ok(Files::pair(data(), extra_tabs()))
    });
    assert!(matches!(pending, Err(LabError::ZenChanged)));
    assert!(matches!(
        work.review_zen_pair(data(), extra_tabs(), Some(ticket)),
        Err(LabError::ZenChanged)
    ));
    assert!(work.sidebar().rows.is_empty());
}

#[test]
fn an_open_container_can_be_chosen_even_when_the_first_file_had_none() {
    let (_dir, s) = setup();
    let work = s.create_isolated("Separate".into()).unwrap();
    assert!(work.review_zen(data()).unwrap().sources.is_empty());
    let list = work.review_zen_pair(extra_tabs(), data(), None).unwrap();
    assert_eq!(list.sources.len(), 1);
    assert_eq!(list.sources[0].label, "Container 4");
    let review = work.select_zen_source(list.ticket, 0).unwrap();
    assert_eq!(review.open_tabs, Some(1));
    work.confirm_zen(review.ticket, vec![]).unwrap();
    let live = work.sidebar();
    assert_eq!(live.rows.len(), 2);
    assert_eq!(live.rows[1].url, "https://work.test/");
    assert!(s.sidebar().rows.is_empty());
}
