use mellow_model::*;

fn id(n: u128) -> Id {
    Id::from_u128(n)
}
fn new(n: u128) -> Command {
    Command::Open {
        id: id(n),
        title: "Page".into(),
        url: "https://example.test/".into(),
        at: Placement::end(HOME),
    }
}
fn edit(model: &mut Model, rev: u128, command: Command) {
    model.apply(id(rev), &command).unwrap();
    model.validate().unwrap();
}
fn reject(model: &mut Model, command: Command, why: Conflict) {
    let before = model.clone();
    assert_eq!(model.apply(Id::new_v4(), &command), Err(why));
    assert_eq!(model, &before);
}

#[test]
fn competing_moves_cannot_make_cycles_and_deleted_parents_recover_children() {
    let mut m = Model::default();
    let at = Placement::end(HOME);
    for n in 1..=2 {
        edit(
            &mut m,
            n,
            Command::Folder {
                id: id(n),
                title: "Folder".into(),
                at,
            },
        );
    }
    let inside = |n| Placement {
        parent: Parent::Folder(id(n)),
        ..at
    };
    edit(
        &mut m,
        3,
        Command::Move {
            id: id(2),
            prior: id(2),
            at: inside(1),
        },
    );
    reject(
        &mut m,
        Command::Move {
            id: id(1),
            prior: id(1),
            at: inside(2),
        },
        Conflict::Cycle,
    );
    edit(&mut m, 4, Command::close(id(1)));
    edit(
        &mut m,
        5,
        Command::Folder {
            id: id(3),
            title: "Offline".into(),
            at: inside(1),
        },
    );
    assert_eq!(m.children(Parent::Recovered(HOME)), [id(2), id(3)]);
    reject(&mut m, new(1), Conflict::Reused);
}

#[test]
fn field_edits_commute_and_late_navigations_cannot_resurrect() {
    let mut m = Model::default();
    edit(&mut m, 1, new(1));
    edit(&mut m, 2, new(2));
    let at = Placement {
        before: Some(id(1)),
        ..Placement::end(HOME)
    };
    edit(
        &mut m,
        3,
        Command::Move {
            id: id(2),
            prior: id(2),
            at,
        },
    );
    assert_eq!(m.children(Parent::Root(HOME)), [id(2), id(1)]);
    edit(
        &mut m,
        4,
        Command::Rename {
            id: id(2),
            prior: id(2),
            title: "Changed".into(),
        },
    );
    reject(
        &mut m,
        Command::Rename {
            id: id(2),
            prior: id(2),
            title: "Stale".into(),
        },
        Conflict::Stale,
    );
    let navigate = |url: &str| Command::Navigate {
        id: id(2),
        prior: id(2),
        url: url.into(),
    };
    for url in [
        "javascript:alert(0)",
        "file:///etc/hosts",
        "https://user:pass@example.test",
        "about:config",
    ] {
        reject(&mut m, navigate(url), Conflict::Invalid);
    }
    edit(&mut m, 5, Command::close(id(2)));
    reject(
        &mut m,
        navigate("https://example.test/new"),
        Conflict::Missing,
    );
    edit(&mut m, 6, Command::close(id(2)));
}

fn tab(n: u128) -> Pane {
    Pane::Tab {
        pane: id(20 + n),
        tab: id(n),
    }
}
fn split(n: u128, first: Pane, second: Pane) -> Pane {
    Pane::Split {
        divider: id(n),
        axis: Axis::Horizontal,
        first_percent: 40,
        first: Box::new(first),
        second: Box::new(second),
    }
}

#[test]
fn preview_names_only_the_splits_a_folder_move_would_prune() {
    let mut m = Model::default();
    for n in 1..=6 {
        edit(&mut m, n, new(n));
    }
    for (n, parent) in [(7, Parent::Root(HOME)), (8, Parent::Folder(id(7)))] {
        edit(
            &mut m,
            n,
            Command::Folder {
                id: id(n),
                title: "Routes".into(),
                at: Placement {
                    parent,
                    ..Placement::end(HOME)
                },
            },
        );
    }
    for (n, parent) in [(1, 7), (3, 8)] {
        edit(
            &mut m,
            30 + n,
            Command::Move {
                id: id(n),
                prior: id(n),
                at: Placement {
                    parent: Parent::Folder(id(parent)),
                    ..Placement::end(HOME)
                },
            },
        );
    }
    for n in [1, 3, 5] {
        edit(
            &mut m,
            40 + n,
            Command::Grid {
                id: id(40 + n),
                space: HOME,
                prior: None,
                tree: Some(split(50 + n, tab(n), tab(n + 1))),
            },
        );
    }
    edit(&mut m, 9, Command::NewSpace { id: id(9) });
    let local = m.preview_move(id(7), id(7), Placement::end(HOME)).unwrap();
    assert!(local.affected_splits.is_empty());
    let at = Placement::end(id(9));
    let before = m.preview_move(id(7), id(7), at).unwrap();
    assert_eq!(before.affected_splits, [id(41), id(43)]);
    edit(
        &mut m,
        10,
        Command::Move {
            id: id(7),
            prior: id(7),
            at,
        },
    );
    assert_eq!(m.grids.keys().copied().collect::<Vec<_>>(), [id(45)]);
}

#[test]
fn layouts_are_atomic_unique_and_pruned_without_reusing_ids() {
    let mut m = Model::default();
    for n in 1..=4 {
        edit(&mut m, n, new(n));
    }
    let grid = |n, tree| Command::Grid {
        id: id(n),
        space: HOME,
        prior: None,
        tree: Some(tree),
    };
    let pair = split(12, tab(1), tab(2));
    edit(&mut m, 5, grid(5, split(13, pair.clone(), tab(3))));
    reject(
        &mut m,
        grid(6, split(14, tab(1), tab(4))),
        Conflict::InvalidGrid,
    );
    reject(
        &mut m,
        grid(6, split(15, tab(4), tab(4))),
        Conflict::InvalidGrid,
    );
    edit(&mut m, 7, Command::close(id(3)));
    assert_eq!(m.grids[&id(5)].tree, pair);
    reject(
        &mut m,
        Command::Grid {
            id: id(5),
            space: HOME,
            prior: Some(id(5)),
            tree: None,
        },
        Conflict::Stale,
    );
    edit(&mut m, 8, Command::close(id(1)));
    assert!(m.grids.is_empty());
    reject(&mut m, grid(5, split(16, tab(2), tab(4))), Conflict::Reused);
    assert_eq!(
        m,
        serde_json::from_slice(&serde_json::to_vec(&m).unwrap()).unwrap()
    );
}

#[test]
fn inheritance_survives_fallback_and_space_moves() {
    let mut m = Model::default();
    edit(&mut m, 1, new(1));
    edit(&mut m, 2, Command::NewSpace { id: id(2) });
    let choice = |target, prior, requested| Command::Engine {
        target,
        prior,
        requested,
    };
    edit(
        &mut m,
        3,
        choice(Target::Global, HOME, Some(Engine::Chromium)),
    );
    edit(
        &mut m,
        4,
        choice(Target::Space(HOME), HOME, Some(Engine::Gecko)),
    );
    edit(
        &mut m,
        5,
        choice(Target::Tab(id(1)), id(1), Some(Engine::Chromium)),
    );
    assert_eq!(m.requested(id(1)), Some(Engine::Chromium));
    edit(&mut m, 6, choice(Target::Tab(id(1)), id(5), None));
    let ios = Adapter {
        engine: Engine::WebKit,
        isolated: true,
        blocker: Blocking::BuiltIn,
        isolated_extensions: false,
    };
    assert_eq!(
        resolve(m.requested(id(1)), &[ios], Requirements::default())
            .unwrap()
            .engine,
        Engine::WebKit
    );
    assert_eq!(m.requested(id(1)), Some(Engine::Gecko));
    edit(
        &mut m,
        7,
        Command::Move {
            id: id(1),
            prior: id(1),
            at: Placement::end(id(2)),
        },
    );
    assert_eq!(m.requested(id(1)), Some(Engine::Chromium));
}

#[test]
fn isolation_never_falls_back_to_an_extension_with_shared_access() {
    let shared = Adapter {
        engine: Engine::Gecko,
        isolated: true,
        blocker: Blocking::FullUbo,
        isolated_extensions: false,
    };
    let isolated = Adapter {
        engine: Engine::WebKit,
        blocker: Blocking::BuiltIn,
        ..shared
    };
    let rules = Requirements {
        isolated: true,
        blocking: true,
        full_ubo: false,
    };
    assert!(resolve(None, &[shared], rules).is_none());
    assert_eq!(
        resolve(Some(Engine::Gecko), &[shared, isolated], rules)
            .unwrap()
            .engine,
        Engine::WebKit
    );
    assert!(
        resolve(
            None,
            &[shared, isolated],
            Requirements {
                full_ubo: true,
                ..rules
            }
        )
        .is_none()
    );
}
#[test]
fn page_titles_follow_the_navigation_and_never_undo_a_rename() {
    let mut m = Model::default();
    edit(&mut m, 1, new(1));
    let title = |n| Command::DocumentTitle {
        id: id(1),
        navigation: id(n),
        title: format!("Title {n}"),
    };
    edit(&mut m, 2, title(1));
    assert_eq!(m.label(id(1)), Some("Title 1"));
    let nav = |prior| Command::Navigate {
        id: id(1),
        prior: id(prior),
        url: "https://fresh.test/a".into(),
    };
    edit(&mut m, 3, nav(1));
    edit(&mut m, 4, title(1));
    assert_eq!(m.label(id(1)), Some("fresh.test"));
    edit(&mut m, 5, title(3));
    assert_eq!(m.label(id(1)), Some("Title 3"));
    edit(
        &mut m,
        6,
        Command::Rename {
            id: id(1),
            prior: id(1),
            title: "Handbook".into(),
        },
    );
    edit(&mut m, 7, nav(3));
    edit(&mut m, 8, title(7));
    assert_eq!(m.label(id(1)), Some("Handbook"));
    reject(&mut m, nav(3), Conflict::Stale);
    edit(&mut m, 9, Command::close(id(1)));
    reject(&mut m, title(7), Conflict::Missing);
}
#[test]
fn snapshots_share_unchanged_tabs_without_changing_their_wire_format() {
    use std::sync::Arc;
    let mut model = Model::default();
    edit(&mut model, 1, new(1));
    edit(&mut model, 2, new(2));
    let before = model.clone();
    let first = Arc::downgrade(&before.nodes[&id(1)]);
    assert!(Arc::ptr_eq(&before.nodes[&id(1)], &model.nodes[&id(1)]));
    edit(
        &mut model,
        3,
        Command::DocumentTitle {
            id: id(2),
            title: "Revision".into(),
            navigation: id(2),
        },
    );
    assert!(Arc::ptr_eq(&before.nodes[&id(1)], &model.nodes[&id(1)]));
    assert!(!Arc::ptr_eq(&before.nodes[&id(2)], &model.nodes[&id(2)]));
    assert_ne!(before.label(id(2)), model.label(id(2)));
    let encoded = serde_json::to_value(&model).unwrap();
    // Check compatibility with the earlier mapping of IDs directly to nodes.
    let nodes: std::collections::BTreeMap<Id, Node> =
        serde_json::from_value(encoded["nodes"].clone()).unwrap();
    assert_eq!(&nodes[&id(2)], model.nodes[&id(2)].as_ref());
    let restored: Model = serde_json::from_value(encoded).unwrap();
    assert_eq!(restored, model);
    drop(before);
    edit(&mut model, 4, Command::close(id(1)));
    assert!(first.upgrade().is_none());
}
#[test]
fn preview_positions_match_the_move_even_when_an_anchor_disappears() {
    let mut m = Model::default();
    for n in 1..=4 {
        edit(&mut m, n, new(n));
    }
    let anchors = [None, Some(id(1)), Some(id(2)), Some(id(4)), Some(id(7))];
    for before in anchors {
        for after in anchors {
            for parent in [Parent::Root(HOME), Parent::Essentials] {
                let at = Placement {
                    before,
                    after,
                    parent,
                    space: HOME,
                };
                let preview = m.preview_move(id(2), id(2), at).unwrap();
                let mut next = m.clone();
                edit(
                    &mut next,
                    10,
                    Command::Move {
                        id: id(2),
                        prior: id(2),
                        at,
                    },
                );
                assert_eq!(preview.parent, parent);
                assert_eq!(next.children(parent)[preview.index], id(2));
                assert!(preview.affected_splits.is_empty());
                assert_eq!(next.preview_move(id(2), id(2), at), Err(Conflict::Stale));
            }
        }
    }
}
#[test]
fn an_undo_hint_does_not_change_what_a_close_removes() {
    #[derive(serde::Deserialize)]
    enum EarlierCommand {
        Close { id: Id },
    }
    let tab = id(101);
    let bare = Command::close(tab);
    let json = serde_json::json!({"Close": {"id": tab}});
    assert_eq!(serde_json::to_value(&bare).unwrap(), json);
    assert_eq!(serde_json::from_value::<Command>(json).unwrap(), bare);
    let member = Command::Close {
        id: tab,
        group: Some(CloseGroup {
            first: id(3),
            index: 0,
            count: 2,
        }),
    };
    let encoded = serde_json::to_vec(&member).unwrap();
    let EarlierCommand::Close { id: old } = serde_json::from_slice(&encoded).unwrap();
    assert_eq!(old, tab);
    assert_eq!(serde_json::from_slice::<Command>(&encoded).unwrap(), member);

    let mut left = Model::default();
    edit(&mut left, 1, new(101));
    edit(&mut left, 2, new(102));
    let mut right = left.clone();
    edit(&mut left, 3, bare);
    edit(&mut right, 3, member);
    assert_eq!(left, right);
    assert!(left.tab(id(102)).is_some());
}
