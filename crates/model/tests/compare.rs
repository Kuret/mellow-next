use mellow_model::*;

fn initial() -> (Model, Comparison) {
    let mut m = Model::default();
    let folder = Id::new_v4();
    let source = Id::new_v4();
    let navigation = Id::new_v4();
    m.apply(
        Id::new_v4(),
        &Command::Folder {
            id: folder,
            title: "UI checks".into(),
            at: Placement::end(HOME),
        },
    )
    .unwrap();
    m.apply(
        navigation,
        &Command::Open {
            id: source,
            title: "Shore".into(),
            url: "https://site.test/lake".into(),
            at: Placement {
                parent: Parent::Folder(folder),
                ..Placement::end(HOME)
            },
        },
    )
    .unwrap();
    let pair = Comparison {
        source,
        copy: Id::new_v4(),
        navigation,
        engine: Engine::Gecko,
        grid: Id::new_v4(),
        prior: None,
        divider: Id::new_v4(),
        original_pane: Id::new_v4(),
        new_pane: Id::new_v4(),
        axis: Axis::Horizontal,
        space: HOME,
    };
    (m, pair)
}

#[test]
fn the_copy_is_adjacent_with_a_separate_navigation_and_engine() {
    let (mut m, pair) = initial();
    let parent = m.nodes[&pair.source].parent.value;
    let operation = Id::new_v4();
    let mut peer = m.clone();
    let cmd = Command::Compare(pair.clone());
    m.apply(operation, &cmd).unwrap();
    peer.apply(
        operation,
        &serde_json::from_slice(&serde_json::to_vec(&cmd).unwrap()).unwrap(),
    )
    .unwrap();
    assert_eq!(peer, m);
    m.validate().unwrap();
    let original = m.tab(pair.source).unwrap();
    let copy = m.tab(pair.copy).unwrap();
    assert_eq!(original.url.value, copy.url.value);
    assert_eq!(copy.url.revision, operation);
    assert_ne!(original.url.revision, copy.url.revision);
    assert_eq!(m.requested(pair.source), None);
    assert_eq!(m.requested(pair.copy), Some(Engine::Gecko));
    assert_eq!(m.children(parent), [pair.source, pair.copy]);
    assert_eq!(m.grids[&pair.grid].revision, operation);
    m.apply(Id::new_v4(), &Command::close(pair.copy)).unwrap();
    assert!(m.grids.is_empty());
    assert_eq!(m.children(parent), [pair.source]);
    m.validate().unwrap();
}

fn reject(mut m: Model, pair: Comparison) {
    let before = m.clone();
    assert!(m.apply(Id::new_v4(), &Command::Compare(pair)).is_err());
    assert_eq!(m, before);
    m.validate().unwrap();
}

#[test]
fn new_engine_edits_keep_a_legacy_choice_even_in_a_join_checkpoint() {
    use serde_json::{from_value, to_value};
    let engine = Engine::Ladybird;
    let (mut model, mut pair) = initial();
    pair.engine = engine;
    let tab = pair.copy;
    let comparison = Command::Compare(pair);
    let json = to_value(&comparison).unwrap();
    assert_eq!(json["Compare"]["engine"], "Chromium");
    assert_eq!(from_value::<Command>(json).unwrap(), comparison);
    model.apply(Id::new_v4(), &comparison).unwrap();
    let change = Command::Engine {
        target: Target::Global,
        prior: HOME,
        requested: Some(engine),
    };
    let mut json = to_value(&change).unwrap();
    assert_eq!(json["Engine"]["requested"], "Chromium");
    assert_eq!(from_value::<Command>(json.clone()).unwrap(), change);
    json["Engine"]["adapter"] = "UnknownFutureChoice".into();
    assert!(matches!(
        from_value::<Command>(json).unwrap(),
        Command::Engine {
            requested: Some(Engine::Chromium),
            ..
        }
    ));
    model.apply(Id::new_v4(), &change).unwrap();
    let checkpoint = to_value(&model).unwrap();
    assert_eq!(checkpoint["global"]["value"], "Chromium");
    assert_eq!(
        checkpoint["nodes"][tab.to_string()]["item"]["Tab"]["engine"]["value"],
        "Chromium"
    );
    let joined = from_value::<Model>(checkpoint).unwrap();
    assert_eq!(joined, model);
    assert_eq!(joined.requested(tab), Some(engine));
    model.validate().unwrap();
}

// Recorded with the last build that had two Chromium engines.
#[test]
fn the_former_second_chromium_choice_loads_as_chromium() {
    use serde_json::{Value, from_value, to_string};
    let recorded: Value = serde_json::from_str(include_str!("data/chromium-ubo.json")).unwrap();
    assert!(recorded.to_string().contains("ChromiumUblock"));
    let model: Model = from_value(recorded["checkpoint"].clone()).unwrap();
    model.validate().unwrap();
    assert_eq!(model.global.value, Some(Engine::Chromium));
    assert_eq!(model.spaces[&HOME].engine.value, Some(Engine::Chromium));
    let copy = Id::from_u128(20);
    assert_eq!(
        model.tab(copy).unwrap().engine.value,
        Some(Engine::Chromium)
    );
    // The next write is what both this build and older ones call Chromium.
    let next = to_string(&model).unwrap();
    assert!(!next.contains("adapter"));
    assert_eq!(serde_json::from_str::<Model>(&next).unwrap(), model);
    for command in recorded["commands"].as_array().unwrap() {
        let command: Command = from_value(command.clone()).unwrap();
        assert!(matches!(
            &command,
            Command::Compare(Comparison {
                engine: Engine::Chromium,
                ..
            }) | Command::Engine {
                requested: Some(Engine::Chromium),
                ..
            }
        ));
        assert!(!to_string(&command).unwrap().contains("adapter"));
    }
}

#[test]
fn a_rejected_comparison_never_leaves_a_duplicate_tab() {
    let (m, pair) = initial();
    for change in [
        Comparison {
            navigation: Id::new_v4(),
            ..pair.clone()
        },
        Comparison {
            copy: pair.source,
            ..pair.clone()
        },
        Comparison {
            copy: pair.grid,
            ..pair.clone()
        },
        Comparison {
            divider: pair.new_pane,
            ..pair.clone()
        },
        Comparison {
            new_pane: Id::nil(),
            ..pair.clone()
        },
        Comparison {
            space: Id::new_v4(),
            ..pair.clone()
        },
        Comparison {
            prior: Some(Id::new_v4()),
            ..pair.clone()
        },
        Comparison {
            grid: pair.source,
            ..pair.clone()
        },
    ] {
        reject(m.clone(), change);
    }
    let mut changed = m.clone();
    changed
        .apply(
            Id::new_v4(),
            &Command::Navigate {
                id: pair.source,
                prior: pair.navigation,
                url: "https://site.test/new".into(),
            },
        )
        .unwrap();
    reject(changed, pair.clone());
    let mut closed = m.clone();
    closed
        .apply(Id::new_v4(), &Command::close(pair.source))
        .unwrap();
    reject(closed, pair.clone());
    let mut essential = m.clone();
    essential
        .apply(
            Id::new_v4(),
            &Command::Move {
                id: pair.source,
                prior: pair.navigation,
                at: Placement {
                    parent: Parent::Essentials,
                    ..Placement::end(HOME)
                },
            },
        )
        .unwrap();
    reject(essential, pair);
}

#[test]
fn overlapping_comparisons_require_the_current_grid_revision() {
    let (mut m, pair) = initial();
    let original = Id::new_v4();
    m.apply(original, &Command::Compare(pair.clone())).unwrap();
    let mut next = Comparison {
        copy: Id::new_v4(),
        divider: Id::new_v4(),
        new_pane: Id::new_v4(),
        axis: Axis::Vertical,
        ..pair.clone()
    };
    reject(m.clone(), next.clone());
    next.prior = Some(original);
    next.grid = Id::new_v4();
    reject(m.clone(), next.clone());
    next.grid = pair.grid;
    m.apply(Id::new_v4(), &Command::Compare(next.clone()))
        .unwrap();
    assert_eq!(m.grids.len(), 1);
    let mut ids = vec![];
    m.grids[&pair.grid].tree.visit(&mut |id| ids.push(id));
    assert_eq!(ids, [pair.source, next.copy, pair.copy]);
    m.validate().unwrap();
}
