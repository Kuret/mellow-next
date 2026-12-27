use mellow_model::*;

fn apply(m: &mut Model, c: Command) -> Id {
    let id = Id::new_v4();
    m.apply(id, &c).unwrap();
    m.validate().unwrap();
    id
}

fn reject(m: &mut Model, c: Command) {
    let before = m.clone();
    assert!(m.apply(Id::new_v4(), &c).is_err());
    assert_eq!(before, *m);
}

#[test]
fn old_checkpoints_gain_a_default_space_name() {
    let mut json = serde_json::to_value(Model::default()).unwrap();
    json["spaces"][HOME.to_string()]
        .as_object_mut()
        .unwrap()
        .remove("name");
    let restored: Model = serde_json::from_value(json).unwrap();
    assert_eq!(restored, Model::default());
}

#[test]
fn deleting_a_space_can_never_delete_tabs_or_the_home_space() {
    let mut m = Model::default();
    let id = Id::new_v4();
    reject(
        &mut m,
        Command::RemoveEmptySpace {
            id: HOME,
            prior: HOME,
        },
    );
    for name in ["", "  ", "A\nB", &"C".repeat(129)] {
        reject(
            &mut m,
            Command::CreateSpace {
                id,
                name: name.into(),
            },
        );
    }
    let old = apply(
        &mut m,
        Command::CreateSpace {
            id,
            name: "Design".into(),
        },
    );
    let prior = apply(
        &mut m,
        Command::RenameSpace {
            id,
            prior: old,
            name: "Studio".into(),
        },
    );
    reject(&mut m, Command::RemoveEmptySpace { id, prior: old });
    let f = Id::new_v4();
    let tab = Id::new_v4();
    apply(
        &mut m,
        Command::Folder {
            id: f,
            title: "Reading".into(),
            at: Placement::end(id),
        },
    );
    apply(
        &mut m,
        Command::Open {
            id: tab,
            title: "Today".into(),
            url: "https://example.test/".into(),
            at: Placement {
                parent: Parent::Folder(f),
                ..Placement::end(id)
            },
        },
    );
    reject(&mut m, Command::RemoveEmptySpace { id, prior });
    apply(&mut m, Command::Close { id: f });
    reject(&mut m, Command::RemoveEmptySpace { id, prior });
    apply(&mut m, Command::Close { id: tab });
    apply(&mut m, Command::RemoveEmptySpace { id, prior });
    reject(&mut m, Command::NewSpace { id });
}
#[test]
fn essentials_are_ordered_tabs_independent_of_space_lifetime_and_defaults() {
    let mut m = Model::default();
    let space = Id::new_v4();
    let space_rev = apply(&mut m, Command::NewSpace { id: space });
    let at = Placement {
        parent: Parent::Essentials,
        ..Placement::end(space)
    };
    let one = Id::new_v4();
    let two = Id::new_v4();
    let open = |id, at| Command::Open {
        id,
        title: "Page".into(),
        url: "https://example.test/".into(),
        at,
    };
    reject(
        &mut m,
        Command::Folder {
            id: one,
            title: "Folder".into(),
            at,
        },
    );
    let first = apply(&mut m, open(one, Placement::end(space)));
    apply(
        &mut m,
        Command::Move {
            id: one,
            prior: first,
            at,
        },
    );
    apply(
        &mut m,
        open(
            two,
            Placement {
                before: Some(one),
                ..at
            },
        ),
    );
    assert!(m.spaces[&space].roots.is_empty());
    assert_eq!(m.essentials, [two, one]);
    apply(
        &mut m,
        Command::RemoveEmptySpace {
            id: space,
            prior: space_rev,
        },
    );
    apply(
        &mut m,
        Command::Engine {
            target: Target::Space(HOME),
            prior: HOME,
            requested: Some(Engine::Gecko),
        },
    );
    apply(
        &mut m,
        Command::Engine {
            target: Target::Global,
            prior: HOME,
            requested: Some(Engine::Chromium),
        },
    );
    assert_eq!(m.requested(one), Some(Engine::Chromium));
    apply(&mut m, Command::Close { id: one });
    let prior = m.nodes[&two].parent.revision;
    apply(
        &mut m,
        Command::Move {
            id: two,
            prior,
            at: Placement::end(HOME),
        },
    );
    assert!(m.essentials.is_empty());
    assert_eq!(m.requested(two), Some(Engine::Gecko));
    assert_eq!(m.spaces[&HOME].roots, [two]);
}
#[test]
fn the_space_pager_follows_creation_order_across_renames_and_deletions() {
    let mut m = Model::default();
    let a = Id::from_u128(22);
    let b = Id::from_u128(11);
    let c = Id::from_u128(33);
    let _a = apply(
        &mut m,
        Command::CreateSpace {
            id: a,
            name: "Zebra".into(),
        },
    );
    let b_rev = apply(&mut m, Command::NewSpace { id: b });
    let c_rev = apply(
        &mut m,
        Command::CreateSpace {
            id: c,
            name: "Hills".into(),
        },
    );
    apply(
        &mut m,
        Command::RenameSpace {
            id: c,
            prior: c_rev,
            name: "Alpine".into(),
        },
    );
    assert_eq!(m.space_order, [a, b, c]);
    apply(
        &mut m,
        Command::RemoveEmptySpace {
            id: b,
            prior: b_rev,
        },
    );
    assert_eq!(m.space_order, [a, c]);
    for broken in [vec![a], vec![HOME, c], vec![a, a], vec![b, c]] {
        m.space_order = broken;
        assert!(m.validate().is_err());
    }
}
