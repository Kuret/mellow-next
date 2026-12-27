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
        let bytes = std::fs::read(entry.path()).unwrap();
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
    let stale = s.review_snapshot(|| {
        s.lock().unwrap();
        s.unlock().unwrap();
        Ok(data())
    });
    assert!(matches!(stale, Err(LabError::ZenChanged)));
    let mut current = None;
    let stale = s.review_snapshot(|| {
        current = Some(s.review_zen(data()).unwrap());
        Ok(data())
    });
    assert!(matches!(stale, Err(LabError::ZenChanged)));
    assert!(s.confirm_zen(current.unwrap().ticket, vec![]).is_ok());
}
