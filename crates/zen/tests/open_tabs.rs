use mellow_model::{Axis, HOME, Id, Model, Pane, Parent};
use mellow_zen::{Error, Files, Plan, isolated, prepare};
use serde_json::{Value, json};
use std::collections::BTreeSet;

const SCOPE: Id = Id::from_u128(77);

fn bytes(item: &Value) -> Vec<u8> {
    serde_json::to_vec(item).unwrap()
}

fn compressed(item: &Value) -> Vec<u8> {
    let mut file = b"mozLz40\0".to_vec();
    file.extend(lz4_flex::block::compress_prepend_size(&bytes(item)));
    file
}

fn pair(sidebar: &Value, extra: &Value) -> Files {
    Files::pair(bytes(sidebar), compressed(extra))
}

fn tab(id: &str, title: &str) -> Value {
    json!({"zenSyncId": id, "zenWorkspace": "w", "userContextId": 0, "index": 1,
        "entries":[{"url":format!("https://test.invalid/{id}"),"title":title},
            {"url":"https://private.invalid/forward"}],
        "formdata":{"field":"private"}, "storage":{"other":"private"}})
}

fn sidebar() -> Value {
    let mut pin = tab("pin", "Saved pin");
    pin["pinned"] = json!(true);
    json!({"spaces":[{"uuid":"w","name":"Travel"}],
        "folders":[{"id":"f","workspaceId":"w","name":"Ideas"}],
        "tabs":[pin], "lastCollected": 3000})
}

fn window(tabs: Vec<Value>) -> Value {
    json!({"spaces":[{"uuid":"w","name":"Older title"}],
        "tabs":tabs, "cookies":["private"], "_closedTabs":[tab("closed","private")]})
}

fn session(windows: Vec<Value>) -> Value {
    json!({"windows":windows,"session":{"lastUpdate":1000},
        "_closedWindows":[window(vec![tab("old","private")])], "cookies":["private"]})
}

fn run(plan: Plan, mut model: Model) -> Model {
    let commands = plan.into_commands(&BTreeSet::new());
    let serialized = serde_json::to_string(&commands).unwrap();
    assert!(!serialized.contains("private") && !serialized.contains("Older title"));
    for command in commands {
        model.apply(Id::new_v4(), &command).unwrap();
    }
    model.validate().unwrap();
    model
}

fn labels(model: &Model, group: Parent) -> Vec<&str> {
    model
        .children(group)
        .iter()
        .map(|id| model.label(*id).unwrap())
        .collect()
}

#[test]
fn a_second_session_adds_only_missing_tabs_in_first_seen_order() {
    let primary = sidebar();
    let mut stand_in = tab("second", "private");
    stand_in["entries"] = json!([{"url":"about:blank"}]);
    stand_in["_zenIsActiveTab"] = json!(true);
    let mut last = tab("third", "Current");
    last["_zenIsActiveTab"] = json!(true);
    let mut nested = tab("nested", "Lake");
    nested["groupId"] = json!("f");
    let extra = session(vec![
        window(vec![
            tab("pin", "private"),
            tab("first", "First"),
            stand_in.clone(),
            tab("third", "private"),
        ]),
        window(vec![last, tab("second", "Second"), nested]),
        window(vec![stand_in, tab("third", "private")]),
    ]);
    for files in [
        pair(&primary, &extra),
        Files::pair(bytes(&extra), compressed(&primary)),
    ] {
        let p = prepare(files, SCOPE, &Model::default()).unwrap();
        let stats = p.summary();
        assert_eq!(stats.collected_ms, Some(3000));
        assert_eq!(stats.open_tabs.unwrap().collected_ms, Some(1000));
        assert_eq!(stats.open_tabs.unwrap().tabs, 4);
        assert_eq!((stats.tabs, stats.folders, stats.skipped_tabs), (5, 1, 0));
        assert!(!stats.only_pins);
        let space = p.first_space().unwrap();
        let m = run(p, Model::default());
        let root = Parent::Root(space);
        assert_eq!(
            labels(&m, root),
            ["Saved pin", "First", "Second", "Current", "Ideas"]
        );
        assert_eq!(labels(&m, Parent::Folder(m.children(root)[4])), ["Lake"]);
        let again = prepare(pair(&primary, &extra), SCOPE, &m).unwrap();
        assert!(again.is_empty());
        assert_eq!(again.summary().open_tabs.unwrap().tabs, 0);
    }
    let initial = prepare(bytes(&primary), SCOPE, &Model::default()).unwrap();
    assert!(initial.summary().only_pins && initial.summary().open_tabs.is_none());
    let m = run(initial, Model::default());
    let just_missing = prepare(pair(&primary, &extra), SCOPE, &m).unwrap();
    assert_eq!(just_missing.summary().tabs, 4);
    run(just_missing, m);
}

#[test]
fn unpinned_split_geometry_is_restored_only_for_a_complete_group() {
    let mut left = tab("a", "Left");
    let mut right = tab("b", "Right");
    left["groupId"] = json!("side");
    right["groupId"] = json!("side");
    let mut w = window(vec![left, right]);
    w["splitViewData"] = json!([{"groupId":"side","tabs":["a","b"],
        "layoutTree":{"type":"splitter","direction":"row","children":[
            {"type":"leaf","tabId":"a","sizeInParent":35},{"type":"leaf","tabId":"b","sizeInParent":65}]}}]);
    let extra = session(vec![w.clone(), w.clone()]);
    let p = prepare(pair(&sidebar(), &extra), SCOPE, &Model::default()).unwrap();
    assert_eq!((p.summary().tabs, p.summary().splits), (3, 1));
    let m = run(p, Model::default());
    assert!(matches!(
        m.grids.values().next().unwrap().tree,
        Pane::Split {
            axis: Axis::Horizontal,
            first_percent: 35,
            ..
        }
    ));

    for (field, val) in [
        ("userContextId", json!(7)),
        ("isPrivate", json!(true)),
        ("entries", json!([])),
    ] {
        let mut single = w.clone();
        single["tabs"][0][field] = val;
        let p = prepare(
            pair(&sidebar(), &session(vec![single])),
            SCOPE,
            &Model::default(),
        )
        .unwrap();
        assert_eq!((p.summary().tabs, p.summary().splits), (2, 0), "{field}");
        run(p, Model::default());
    }
    let mut snapshot = sidebar();
    snapshot["splitViewData"] = json!([{"groupId":"side","tabs":["a","b"],"gridType":"hsep"}]);
    let p = prepare(pair(&snapshot, &extra), SCOPE, &Model::default()).unwrap();
    let m = run(p, Model::default());
    assert!(matches!(
        m.grids.values().next().unwrap().tree,
        Pane::Split {
            axis: Axis::Vertical,
            first_percent: 50,
            ..
        }
    ));
}

#[test]
fn copies_that_disagree_on_destination_or_privacy_never_contribute_a_url() {
    let primary = sidebar();
    let mut first = vec![tab("shared", "Public")];
    let mut second = vec![tab("pin", "private")];
    for (n, (field, val)) in [
        ("isPrivate", json!(true)),
        ("pinned", json!(true)),
        ("zenEssential", json!(true)),
        ("zenIsEmpty", json!(true)),
        ("zenIsGlance", json!(true)),
        ("userContextId", json!(3)),
        ("userContextId", json!({})),
        ("zenWorkspace", json!("different")),
    ]
    .into_iter()
    .enumerate()
    {
        let mut candidate = tab(&format!("t{n}"), "private");
        first.push(candidate.clone());
        candidate[field] = val;
        second.push(candidate);
    }
    let mut invalid = tab("bad", "private");
    invalid["entries"][0]["postdata_b64"] = json!("omit");
    first.push(invalid);
    first.push(json!({"zenWorkspace":"w","entries":[{"url":"https://private.invalid"}]}));
    let mut ignored = vec![];
    for (field, val) in [
        ("isPrivate", json!(true)),
        ("isPopup", json!(true)),
        ("isTaskbarTab", json!(true)),
        ("isZenUnsynced", json!(true)),
        ("isMiniWindow", json!(true)),
        ("isPrivate", json!({})),
        ("spaces", json!([])),
        ("spaces", json!([{"uuid":"w","locked":true}])),
    ] {
        let mut w = window(vec![tab("skipped", "private")]);
        w[field] = val;
        ignored.push(w);
    }
    for (a, b) in [(&first, &second), (&second, &first)] {
        let mut windows = ignored.clone();
        windows.extend([window(a.clone()), window(b.clone()), window(first.clone())]);
        let p = prepare(pair(&primary, &session(windows)), SCOPE, &Model::default()).unwrap();
        assert_eq!(p.summary().tabs, 2);
        assert_eq!(p.summary().open_tabs.unwrap().tabs, 1);
        run(p, Model::default());
    }
}

#[test]
fn an_open_container_only_appears_in_its_own_chooser() {
    let mut primary = sidebar();
    primary["spaces"]
        .as_array_mut()
        .unwrap()
        .push(json!({"uuid":"secret","locked":true,"name":"Notes"}));
    let mut assigned = tab("container", "Separate");
    assigned["userContextId"] = json!(7);
    let mut locked = tab("locked", "Protected");
    locked["zenWorkspace"] = json!("secret");
    let mut source = window(vec![assigned, locked]);
    source["spaces"] = primary["spaces"].clone();
    let extra = session(vec![source]);
    let model = Model::default();
    let ordinary = prepare(pair(&primary, &extra), SCOPE, &model).unwrap();
    assert_eq!(ordinary.summary().open_tabs.unwrap().tabs, 0);
    assert_eq!(ordinary.summary().protected_tabs, 2);
    let text = serde_json::to_string(&ordinary.into_commands(&BTreeSet::new())).unwrap();
    assert!(!text.contains("Separate") && !text.contains("Protected") && !text.contains("Notes"));
    for protected in [false, true] {
        let choices = isolated(pair(&primary, &extra), SCOPE, &model, protected).unwrap();
        assert_eq!(choices.len(), if protected { 2 } else { 1 });
        for choice in choices {
            assert_eq!(choice.plan.summary().open_tabs.unwrap().tabs, 1);
            let name = if choice.container == Some(7) {
                "Separate"
            } else {
                assert!(protected && choice.locked_space.is_some());
                "Protected"
            };
            let model = run(choice.plan, Model::default());
            let heading = model.children(Parent::Root(HOME))[0];
            assert_eq!(labels(&model, Parent::Folder(heading)), [name]);
        }
    }
}

#[test]
fn a_mismatched_or_unreadable_pair_never_silently_becomes_a_single_import() {
    let mut one = sidebar();
    let extra = session(vec![window(vec![tab("a", "One")])]);
    let model = Model::default();
    assert!(matches!(
        prepare(bytes(&extra), SCOPE, &model),
        Err(Error::MissingSidebar)
    ));
    one["windows"] = extra["windows"].clone();
    for invalid in [
        one.clone(),
        session(vec![]),
        json!({"isPrivate":true,"windows":extra["windows"]}),
        json!({"windows":[{"tabs":[],"spaces":[{"uuid":"other"}]}]}),
        json!({"windows":[{"tabs":[],"spaces":[{"uuid":"w","isPrivate":true}]}]}),
        json!({"windows":[{"tabs":[],"spaces":[{"uuid":"w","containerTabId":2}]}]}),
        json!({"windows":[{"tabs":[],"spaces":[{"uuid":"w"},{"uuid":"w"}]}]}),
    ] {
        assert!(matches!(
            prepare(pair(&one, &invalid), SCOPE, &model),
            Err(Error::Mismatch)
        ));
    }
    assert!(matches!(
        prepare(pair(&extra, &extra), SCOPE, &model),
        Err(Error::Mismatch)
    ));
    assert!(matches!(
        prepare(
            Files::pair(bytes(&one), b"mozLz40\0".to_vec()),
            SCOPE,
            &model
        ),
        Err(Error::Compression)
    ));
    let mut bigger_than_budget = b"mozLz40\0".to_vec();
    bigger_than_budget.extend((64u32 * 1024 * 1024).to_le_bytes());
    bigger_than_budget.push(1);
    assert!(matches!(
        prepare(Files::pair(bytes(&one), bigger_than_budget), SCOPE, &model),
        Err(Error::CombinedSize)
    ));
}

#[test]
fn session_copies_cannot_override_a_malformed_sidebar_record() {
    let mut primary = sidebar();
    let mut bad = tab("denied", "private");
    bad["isPrivate"] = json!({});
    primary["tabs"].as_array_mut().unwrap().push(bad);
    let extra = session(vec![window(vec![tab("denied", "private")])]);
    let p = prepare(pair(&primary, &extra), SCOPE, &Model::default()).unwrap();
    assert_eq!(p.summary().open_tabs.unwrap().tabs, 0);
    assert!(p.summary().only_pins);
    run(p, Model::default());
}
