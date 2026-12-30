use mellow_model::{Axis, Command, Id, Model, Pane, Parent};
use mellow_zen::{Error, Plan, prepare};
use serde_json::{Value, json};
use std::collections::BTreeSet;

const SCOPE: Id = Id::from_u128(77);
fn ordinary(key: &str, group: &str) -> Value {
    json!({"zenSyncId":key,"groupId":group,"zenWorkspace":"w","index":1,
        "entries":[{"url":"https://lake.test/","title":key},{"url":"https://never.test/","title":"forward secret"}],
        "formdata":{"value":"form secret"},"storage":{"secret":"local secret"}})
}
fn source() -> Value {
    let mut tile = ordinary("tile", "");
    tile["zenWorkspace"] = Value::Null;
    tile["zenEssential"] = json!(true);
    tile["_zenPinnedInitialState"] = json!({"entry":{"url":"https://start.test","title":"Start"}});
    let mut regular = ordinary("regular", "inner");
    regular["zenStaticLabel"] = json!("My notes");
    regular["_zenPinnedInitialState"] = json!({"entry":{"url":"https://stale.test/"}});
    json!({"lastCollected": 1730000000456_u64,
        "spaces":[{"uuid":"w","name":"Travel"},{"uuid":"work","name":"Design"}],
        "folders":[
            {"id":"inner","name":"Reading","parentId":"outer","workspaceId":"w"},
            {"id":"outer","name":"Research","workspaceId":"w"},
            {"id":"group","splitViewGroup":true,"parentId":"inner"},
            {"id":"vacant","name":"Empty","workspaceId":"w"}
        ],
        "tabs":[tile,ordinary("first",""),ordinary("plain","outer"),regular,
            ordinary("left","group"),ordinary("top","group"),ordinary("bottom","group"),
            {"zenIsEmpty":true,"zenWorkspace":"w","groupId":"vacant"},
            ordinary("last","")],
        "splitViewData":[{"groupId":"group","tabs":["left","top","bottom"],"gridType":"grid",
            "layoutTree":{"type":"splitter","direction":"row","children":[
                {"type":"leaf","tabId":"left","sizeInParent":62},
                {"type":"splitter","direction":"column","sizeInParent":38,"children":[
                    {"type":"leaf","tabId":"top","sizeInParent":35.1},
                    {"type":"leaf","tabId":"bottom","sizeInParent":64.9}
                ]}
            ]}
        }],
        "cookies":[{"secret":"cookie secret"}],"windows":[{"tabs":[{"title":"closed secret"}]}]
    })
}

fn plan(data: &Value) -> Plan {
    prepare(serde_json::to_vec(data).unwrap(), SCOPE, &Model::default()).unwrap()
}
fn apply(cmds: Vec<Command>) -> Model {
    let mut model = Model::default();
    for cmd in cmds {
        model.apply(Id::new_v4(), &cmd).unwrap();
    }
    model.validate().unwrap();
    model
}
fn labels(m: &Model, parent: Parent) -> Vec<&str> {
    m.children(parent)
        .iter()
        .map(|id| m.label(*id).unwrap())
        .collect()
}
#[test]
fn compressed_projection_preserves_strip_order_static_names_and_split_geometry() {
    let plain = serde_json::to_vec(&source()).unwrap();
    let mut file = b"mozLz40\0".to_vec();
    file.extend(lz4_flex::block::compress_prepend_size(&plain));
    let p = prepare(file, SCOPE, &Model::default()).unwrap();
    let stats = p.summary();
    assert_eq!(stats.collected_ms, Some(1730000000456));
    assert_eq!(
        (
            stats.spaces,
            stats.folders,
            stats.tabs,
            stats.essentials,
            stats.splits
        ),
        (2, 3, 7, 1, 1)
    );
    assert_eq!(
        (stats.skipped_tabs, stats.placeholders, stats.existing),
        (0, 1, 0)
    );
    assert!(!stats.only_pins);
    assert_eq!(p.differences().len(), 1);
    let home = p.first_space().unwrap();
    let commands = p.into_commands(&BTreeSet::new());
    let json = serde_json::to_string(&commands).unwrap();
    for word in [
        "secret",
        "stale.test",
        "never.test",
        "formdata",
        "cookies",
        "storage",
        "zenWorkspace",
    ] {
        assert!(!json.contains(word));
    }
    let m = apply(commands);
    assert_eq!(m.space_order[0], home);
    assert_eq!(m.spaces[&home].name.value, "Travel");
    assert_eq!(m.spaces[&m.space_order[1]].name.value, "Design");
    assert_eq!(labels(&m, Parent::Essentials), ["Start"]);
    assert_eq!(
        labels(&m, Parent::Root(home)),
        ["first", "Research", "Empty", "last"]
    );
    let outer = m.spaces[&home].roots[1];
    assert_eq!(labels(&m, Parent::Folder(outer)), ["plain", "Reading"]);
    let inner = m.children(Parent::Folder(outer))[1];
    let leaves = m.children(Parent::Folder(inner));
    assert_eq!(
        labels(&m, Parent::Folder(inner)),
        ["My notes", "left", "top", "bottom"]
    );
    assert!(m.tab(leaves[0]).unwrap().renamed);
    assert_eq!(m.tab(leaves[0]).unwrap().url.value, "https://lake.test/");
    let grid = m.grids.values().next().unwrap();
    let mut tabs = vec![];
    grid.tree.visit(&mut |t| tabs.push(t));
    assert_eq!(tabs, leaves[1..]);
    let Pane::Split {
        axis: Axis::Horizontal,
        first_percent: 62,
        second,
        ..
    } = &grid.tree
    else {
        panic!()
    };
    assert!(matches!(
        **second,
        Pane::Split {
            axis: Axis::Vertical,
            first_percent: 35,
            ..
        }
    ));
}

#[test]
fn repeat_imports_do_not_duplicate_navigate_reopen_or_move_existing_tabs() {
    let mut src = source();
    let p = plan(&src);
    let pin = &p.differences()[0];
    assert_eq!(pin.pinned_url, "https://start.test/");
    assert_eq!(pin.current_url, "https://lake.test/");
    let tile = pin.tab;
    let mut m = apply(p.into_commands(&[tile].into()));
    assert_eq!(m.label(tile), Some("tile"));
    let first = m.spaces[&m.space_order[0]].roots[0];
    m.apply(Id::new_v4(), &Command::close(first)).unwrap();
    src["tabs"][0]["entries"][0]["url"] = json!("https://changed.test");
    src["lastCollected"] = json!(42);
    let rerun = prepare(serde_json::to_vec(&src).unwrap(), SCOPE, &m).unwrap();
    assert!(rerun.is_empty());
    assert_eq!(rerun.summary().existing, 14);
    src["tabs"]
        .as_array_mut()
        .unwrap()
        .push(ordinary("new", "inner"));
    let next = prepare(serde_json::to_vec(&src).unwrap(), SCOPE, &m).unwrap();
    assert_eq!(next.summary().tabs, 1);
    let cmd = next.into_commands(&BTreeSet::new());
    assert_eq!(cmd.len(), 1);
    m.apply(Id::new_v4(), &cmd[0]).unwrap();
    assert!(!m.nodes.contains_key(&first));
    assert_eq!(m.tab(tile).unwrap().url.value, "https://lake.test/");
    m.validate().unwrap();
}

#[test]
fn protected_container_live_placeholder_ambiguous_and_unsafe_records_never_cross() {
    let mut tabs = vec![
        ordinary("good", ""),
        ordinary("duplicate", ""),
        ordinary("duplicate", ""),
    ];
    for (field, val) in [
        ("zenWorkspace", json!("private")),
        ("zenWorkspace", json!("other")),
        ("userContextId", json!(6)),
        ("userContextId", json!("4")),
        ("zenIsGlance", json!(true)),
        ("zenLiveFolderItemId", json!("x")),
        ("isPrivate", json!(true)),
        ("groupId", json!("live")),
        ("groupId", json!("wrong")),
        ("groupId", json!("cycle")),
        ("groupId", json!("missing")),
        ("zenIsEmpty", json!(true)),
    ] {
        let mut tab = ordinary(&format!("hidden{}", tabs.len()), "");
        tab[field] = val;
        tab["entries"][0]["title"] = json!("secret");
        tabs.push(tab);
    }
    for url in [
        "about:config",
        "chrome://browser/",
        "file:///tmp/test",
        "javascript:alert(1)",
        "https://user:pass@site.test/",
        "https://bad.test/\n",
    ] {
        let mut tab = ordinary(&format!("invalid{}", tabs.len()), "");
        tab["entries"][0]["url"] = json!(url);
        tabs.push(tab);
    }
    let mut post = ordinary("post", "");
    post["entries"][0]["postdata_b64"] = json!("secret");
    tabs.push(post);
    let p = plan(&json!({
        "spaces":[{"uuid":"w","name":"Public"},{"uuid":"private","locked":true,"name":"secret"},{"uuid":"other","containerTabId":"1","name":"secret"}],
        "folders":[{"id":"live","name":"secret","isLiveFolder":true,"workspaceId":"w"},
            {"id":"wrong","name":"secret","workspaceId":"private"},
            {"id":"cycle","name":"secret","parentId":"cycle","workspaceId":"w"}],
        "tabs":tabs
    }));
    assert_eq!(p.summary().protected_spaces, 2);
    assert_eq!(p.summary().protected_tabs, 5);
    assert_eq!(p.summary().skipped_folders, 3);
    assert_eq!(p.summary().tabs, 1);
    let commands = p.into_commands(&BTreeSet::new());
    assert_eq!(commands.len(), 2);
    assert!(!serde_json::to_string(&commands).unwrap().contains("secret"));
}

#[test]
fn malformed_layouts_leave_valid_tabs_ordered_but_unlinked() {
    for mode in 0..7 {
        let mut data = source();
        let split = &mut data["splitViewData"][0];
        match mode {
            0 => split["layoutTree"]["children"][0]["sizeInParent"] = json!(54),
            1 => split["layoutTree"]["children"][0]["tabId"] = json!("top"),
            2 => split["tabs"][0] = json!("absent"),
            3 => split["layoutTree"]["direction"] = json!("diagonal"),
            4 => split["tabs"][2] = json!("left"),
            5 => data["tabs"][6]["groupId"] = Value::Null,
            6 => data["tabs"][6]["userContextId"] = json!(123),
            _ => unreachable!(),
        }
        let p = plan(&data);
        assert_eq!(p.summary().skipped_splits, 1);
        let m = apply(p.into_commands(&BTreeSet::new()));
        assert!(m.grids.is_empty());
        assert_eq!(m.nodes.len(), if mode == 6 { 10 } else { 11 });
    }
}

#[test]
fn old_grids_use_columns_of_pairs_with_a_full_height_last_pane() {
    let mut data = source();
    data["splitViewData"][0]
        .as_object_mut()
        .unwrap()
        .remove("layoutTree");
    let m = apply(plan(&data).into_commands(&BTreeSet::new()));
    let tree = &m.grids.values().next().unwrap().tree;
    let Pane::Split {
        axis: Axis::Horizontal,
        first_percent: 50,
        first,
        second,
        ..
    } = tree
    else {
        panic!()
    };
    assert!(matches!(
        **first,
        Pane::Split {
            axis: Axis::Vertical,
            first_percent: 50,
            ..
        }
    ));
    assert!(matches!(**second, Pane::Tab { .. }));
    data["splitViewData"][0]["gridType"] = json!("hsep");
    let m = apply(plan(&data).into_commands(&BTreeSet::new()));
    assert!(matches!(
        m.grids.values().next().unwrap().tree,
        Pane::Split {
            axis: Axis::Vertical,
            first_percent: 33,
            ..
        }
    ));
}

#[test]
fn reject_non_snapshots_private_windows_and_unbounded_sequences() {
    for raw in [
        json!({"windows":[]}),
        json!({"tabs":[], "spaces":[]}),
        json!({"isPrivate":true,"tabs":[],"spaces":[{"uuid":"p"}]}),
        json!({"tabs":vec![0;10001], "spaces":[{"uuid":"w"}]}),
    ] {
        assert!(matches!(
            prepare(serde_json::to_vec(&raw).unwrap(), SCOPE, &Model::default()),
            Err(Error::Format)
        ));
    }
}
#[test]
fn malformed_privacy_flags_do_not_default_to_public() {
    for unsafe_flag in [json!({"yes":true}), json!([]), json!("unknown"), json!(1)] {
        let mut data = source();
        data["spaces"][0]["locked"] = unsafe_flag;
        let p = plan(&data);
        assert_eq!(p.summary().tabs, 0);
        assert_eq!(p.summary().folders, 0);
        assert!(p.summary().skipped_spaces + p.summary().protected_spaces > 0);
    }
    let mut tab = ordinary("key", "");
    tab["userContextId"] = json!({"bad":"value"});
    let p = plan(&json!({"tabs":[tab],"spaces":[{"uuid":"w","name":"Travel"}]}));
    assert_eq!(p.summary().tabs, 0);
    assert_eq!(p.summary().skipped_tabs, 1);
}
#[test]
fn empty_folders_follow_their_saved_siblings_even_without_sentinels() {
    let data = json!({
    "spaces":[{"uuid":"w","name":"Travel"}],
    "tabs":[ordinary("first",""),ordinary("last","")],
    "folders":[
        {"id":"top","name":"Top","workspaceId":"w","prevSiblingInfo":{"type":"start","id":null}},
        {"id":"empty","name":"Middle","workspaceId":"w","prevSiblingInfo":{"type":"tab","id":"first"}},
        {"id":"other","name":"Second","workspaceId":"w","prevSiblingInfo":{"type":"group","id":"empty"}},
    ]});
    let m = apply(plan(&data).into_commands(&BTreeSet::new()));
    assert_eq!(
        labels(&m, Parent::Root(m.space_order[0])),
        ["Top", "first", "Middle", "Second", "last"]
    );
}
#[test]
fn ambiguous_container_numbers_never_fall_back_to_ordinary_tabs() {
    for value in [
        json!("00"),
        json!("0 "),
        json!("-2"),
        json!(true),
        json!(-1),
        json!(4_294_967_296u64),
        json!(1.5),
    ] {
        let mut tab = ordinary("context", "");
        tab["userContextId"] = value;
        let p = plan(&json!({"tabs":[tab],"spaces":[{"uuid":"w","name":"Travel"}]}));
        assert_eq!(p.summary().tabs, 0);
        assert_eq!(p.summary().skipped_tabs, 1);
    }
}
#[test]
fn containers_keep_their_own_tree_essentials_and_split_layout_in_home() {
    let mut snapshot = source();
    snapshot["spaces"][0]["containerTabId"] = json!(7);
    snapshot["tabs"][0]["userContextId"] = json!("7");
    snapshot["tabs"][0]["_zenPinnedInitialState"]["userContextId"] = json!(7);
    snapshot["folders"][0]["userContextId"] = json!(7);
    let mut other = ordinary("separate", "");
    other["userContextId"] = json!(12);
    snapshot["tabs"].as_array_mut().unwrap().push(other);
    let bytes = serde_json::to_vec(&snapshot).unwrap();
    let plain = plan(&snapshot);
    assert_eq!(plain.summary().tabs + plain.summary().essentials, 0);
    let mut candidates =
        mellow_zen::isolated(bytes.clone(), SCOPE, &Model::default(), false).unwrap();
    assert_eq!(candidates.len(), 2);
    let second = candidates.pop().unwrap();
    assert_eq!(second.container, Some(12));
    let separate = apply(second.plan.into_commands(&BTreeSet::new()));
    let root = separate.children(Parent::Root(mellow_model::HOME))[0];
    assert_eq!(labels(&separate, Parent::Folder(root)), ["separate"]);
    let selected = candidates.pop().unwrap();
    assert_eq!(selected.container, Some(7));
    assert!(selected.locked_space.is_none());
    let p = selected.plan;
    assert_eq!(p.summary().spaces, 0);
    assert_eq!(p.summary().tabs, 7);
    assert_eq!(p.summary().folders, 4);
    assert_eq!(p.summary().splits, 1);
    let commands = p.into_commands(&BTreeSet::new());
    let wire = serde_json::to_string(&commands).unwrap();
    assert!(!wire.contains("separate") && !wire.contains("secret"));
    let m = apply(commands);
    assert_eq!(m.spaces.len(), 1);
    assert_eq!(labels(&m, Parent::Essentials), ["Start"]);
    assert_eq!(labels(&m, Parent::Root(mellow_model::HOME)), ["Travel"]);
    let root = m.children(Parent::Root(mellow_model::HOME))[0];
    assert_eq!(
        labels(&m, Parent::Folder(root)),
        ["first", "Research", "Empty", "last"]
    );
    assert_eq!(m.grids.values().next().unwrap().space, mellow_model::HOME);
    let repeat = mellow_zen::isolated(bytes, SCOPE, &m, false).unwrap();
    assert!(
        repeat
            .iter()
            .find(|c| c.container == Some(7))
            .unwrap()
            .plan
            .is_empty()
    );
}

#[test]
fn no_container_tabs_have_their_own_review_in_a_workspace_with_a_default() {
    let mut snapshot = json!({
        "spaces":[{"uuid":"w","name":"Travel","containerTabId":7},
            {"uuid":"d","name":"Design","containerTabId":7}],
        "folders":[{"id":"empty","name":"Empty","workspaceId":"w"},
            {"id":"nested","name":"Research","workspaceId":"w"}],
        "tabs":[ordinary("first",""),{"zenIsEmpty":true,"groupId":"empty","userContextId":0},
            ordinary("last",""),ordinary("own","nested"),ordinary("other",""),ordinary("private","")]
    });
    let tabs = &mut snapshot["tabs"];
    tabs[0]["userContextId"] = json!(7);
    tabs[3]["userContextId"] = json!(0);
    tabs[4]["userContextId"] = json!("0");
    tabs[4]["zenWorkspace"] = json!("d");
    tabs[5]["userContextId"] = json!(0);
    tabs[5]["isPrivate"] = json!(true);
    assert!(plan(&snapshot).is_empty());
    let bytes = serde_json::to_vec(&snapshot).unwrap();
    let choices = mellow_zen::isolated(bytes.clone(), SCOPE, &Model::default(), false).unwrap();
    assert_eq!(choices.len(), 3);
    for choice in choices {
        let in_container = choice.container == Some(7);
        let m = apply(choice.plan.into_commands(&BTreeSet::new()));
        let root = Parent::Root(mellow_model::HOME);
        let heading = m.children(root)[0];
        let folder = Parent::Folder(heading);
        if in_container {
            assert_eq!(labels(&m, root), ["Travel"]);
            assert_eq!(labels(&m, folder), ["first", "Empty", "last", "Research"]);
        } else if labels(&m, root) == ["Travel"] {
            assert_eq!(labels(&m, folder), ["Research"]);
            assert_eq!(labels(&m, Parent::Folder(m.children(folder)[0])), ["own"]);
        } else {
            assert_eq!(labels(&m, root), ["Design"]);
            assert_eq!(labels(&m, folder), ["other"]);
        }
        let repeated = mellow_zen::isolated(bytes.clone(), SCOPE, &m, false).unwrap();
        assert_eq!(repeated.iter().filter(|c| c.plan.is_empty()).count(), 1);
    }
}

#[test]
fn a_locked_workspace_keeps_uncontained_tabs_behind_the_same_lock() {
    let mut snapshot = json!({
        "spaces":[{"uuid":"w","name":"Travel","containerTabId":7,"locked":true}],
        "tabs":[ordinary("personal",""),ordinary("assigned","")]
    });
    snapshot["tabs"][0]["userContextId"] = json!(0);
    let bytes = serde_json::to_vec(&snapshot).unwrap();
    assert!(plan(&snapshot).is_empty());
    assert!(
        mellow_zen::isolated(bytes.clone(), SCOPE, &Model::default(), false)
            .unwrap()
            .is_empty()
    );
    let choices = mellow_zen::isolated(bytes, SCOPE, &Model::default(), true).unwrap();
    assert_eq!(choices.len(), 2);
    for choice in choices {
        assert_eq!(choice.locked_space, Some((1, "Travel".to_string())));
        let m = apply(choice.plan.into_commands(&BTreeSet::new()));
        let root = m.children(Parent::Root(mellow_model::HOME))[0];
        let expected = if choice.container.is_some() {
            "assigned"
        } else {
            "personal"
        };
        assert_eq!(labels(&m, Parent::Folder(root)), [expected]);
    }
}

#[test]
fn locked_sources_need_a_protected_destination_even_for_a_known_container() {
    let mut data = source();
    data["spaces"][0]["isLocked"] = json!(true);
    data["tabs"][1]["userContextId"] = json!(8);
    data["tabs"][1]["entries"][0]["title"] = json!("locked pin");
    data["tabs"][2]["isPrivate"] = json!(true);
    let mut second = ordinary("regular container", "");
    second["zenWorkspace"] = json!("work");
    second["userContextId"] = json!(8);
    data["tabs"].as_array_mut().unwrap().push(second);
    let bytes = serde_json::to_vec(&data).unwrap();
    let mut candidates =
        mellow_zen::isolated(bytes.clone(), SCOPE, &Model::default(), false).unwrap();
    assert_eq!(candidates.len(), 1);
    let regular = candidates.pop().unwrap();
    assert_eq!(regular.container, Some(8));
    let safe = serde_json::to_string(&regular.plan.into_commands(&BTreeSet::new())).unwrap();
    assert!(safe.contains("regular container"));
    assert!(!safe.contains("Travel") && !safe.contains("locked pin"));
    let protected = mellow_zen::isolated(bytes, SCOPE, &Model::default(), true).unwrap();
    assert_eq!(protected.len(), 3);
    for choice in protected {
        let wire = serde_json::to_string(&choice.plan.into_commands(&BTreeSet::new())).unwrap();
        assert!(!wire.contains("plain") && !wire.contains("secret"));
        assert_eq!(wire.contains("Travel"), choice.locked_space.is_some());
        assert_eq!(
            wire.contains("locked pin"),
            choice.locked_space.is_some() && choice.container == Some(8)
        );
        assert_eq!(
            wire.contains("regular container"),
            choice.locked_space.is_none()
        );
    }
}

#[test]
fn reject_cross_container_pins_and_ambiguous_workspace_or_folder_owners() {
    let mut data = source();
    data["tabs"][0]["userContextId"] = json!(7);
    data["tabs"][0]["_zenPinnedInitialState"]["userContextId"] = json!(8);
    data["tabs"][2]["userContextId"] = json!(7);
    data["folders"][1]["userContextId"] = json!(9);
    data["tabs"][1]["userContextId"] = json!(7);
    let bytes = serde_json::to_vec(&data).unwrap();
    let choices = mellow_zen::isolated(bytes, SCOPE, &Model::default(), false).unwrap();
    let p = choices
        .into_iter()
        .find(|c| c.container == Some(7))
        .unwrap()
        .plan;
    assert!(p.differences().is_empty());
    assert_eq!(p.summary().essentials, 0);
    assert_eq!(p.summary().tabs, 1);
    let wire = serde_json::to_string(&p.into_commands(&BTreeSet::new())).unwrap();
    assert!(wire.contains("first"));
    assert!(!wire.contains("start.test") && !wire.contains("plain") && !wire.contains("Research"));
    data["spaces"][1]["uuid"] = json!("w");
    assert!(
        mellow_zen::isolated(
            serde_json::to_vec(&data).unwrap(),
            SCOPE,
            &Model::default(),
            true
        )
        .unwrap()
        .is_empty()
    );
}

#[test]
fn never_join_different_source_workspaces_into_one_grid() {
    let mut data = source();
    for space in data["spaces"].as_array_mut().unwrap() {
        space["containerTabId"] = json!(1);
    }
    data["folders"][2]["parentId"] = Value::Null;
    data["tabs"][6]["zenWorkspace"] = json!("work");
    let plans = mellow_zen::isolated(
        serde_json::to_vec(&data).unwrap(),
        SCOPE,
        &Model::default(),
        false,
    )
    .unwrap();
    assert_eq!(plans.len(), 1);
    assert_eq!(plans[0].plan.summary().tabs, 7);
    assert_eq!(plans[0].plan.summary().skipped_splits, 1);
    assert_eq!(plans[0].plan.summary().splits, 0);
}

#[test]
fn do_not_allocate_unlimited_review_plans_for_a_snapshot() {
    let mut data = source();
    data["tabs"] = Value::Array(
        (1..=129)
            .map(|id| {
                let mut tab = ordinary(&format!("tab-{id}"), "");
                tab["userContextId"] = json!(id);
                tab
            })
            .collect(),
    );
    assert!(matches!(
        mellow_zen::isolated(
            serde_json::to_vec(&data).unwrap(),
            SCOPE,
            &Model::default(),
            false
        ),
        Err(Error::Limit)
    ));
}
#[test]
fn isolated_headers_follow_the_space_order_when_tabs_are_interleaved() {
    let mut data = source();
    for space in data["spaces"].as_array_mut().unwrap() {
        space["containerTabId"] = json!(2);
    }
    data["tabs"][1]["zenWorkspace"] = json!("work");
    let mut choices = mellow_zen::isolated(
        serde_json::to_vec(&data).unwrap(),
        SCOPE,
        &Model::default(),
        false,
    )
    .unwrap();
    let m = apply(choices.pop().unwrap().plan.into_commands(&BTreeSet::new()));
    assert_eq!(
        labels(&m, Parent::Root(mellow_model::HOME)),
        ["Travel", "Design"]
    );
    let second = m.children(Parent::Root(mellow_model::HOME))[1];
    assert_eq!(labels(&m, Parent::Folder(second)), ["first"]);
}
