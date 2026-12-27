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
    m.apply(Id::new_v4(), &Command::Close { id: first })
        .unwrap();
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
