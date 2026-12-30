use super::*;
use mellow_model::{Axis, HOME};

fn leaf(tab: Id) -> Pane {
    Pane::Tab {
        pane: Id::new_v4(),
        tab,
    }
}

fn join(first: Pane, second: Pane) -> Pane {
    Pane::Split {
        divider: Id::new_v4(),
        axis: Axis::Horizontal,
        first_percent: 40,
        first: Box::new(first),
        second: Box::new(second),
    }
}

fn split() -> (Model, [Id; 3]) {
    let ids = [1, 2, 3].map(Id::from_u128);
    let mut model = Model::default();
    for id in ids {
        let open = Command::Open {
            id,
            title: "Test".into(),
            url: "https://example.test/".into(),
            at: Placement::end(HOME),
        };
        model.apply(Id::new_v4(), &open).unwrap();
    }
    let grid = Command::Grid {
        id: Id::new_v4(),
        space: HOME,
        prior: None,
        tree: Some(join(leaf(ids[0]), join(leaf(ids[1]), leaf(ids[2])))),
    };
    model.apply(Id::new_v4(), &grid).unwrap();
    (model, ids)
}

#[test]
fn an_entry_from_an_older_store_reopens_without_a_pane() {
    let (mut model, [_, tab, last]) = split();
    let entry = ClosedTab::from_model(&model, tab).unwrap().seated(&model);
    let plain = ClosedTab::from_model(&model, tab).unwrap();
    model.apply(Id::new_v4(), &Command::close(tab)).unwrap();
    let fresh = entry.restored_id().unwrap();
    assert!(entry.reseat(&model, fresh).is_some());
    // A close outside a split is stored exactly as before.
    let mut stored = serde_json::to_value(&entry).unwrap();
    assert_ne!(stored, serde_json::to_value(&plain).unwrap());
    assert!(stored.as_object_mut().unwrap().remove("seat").is_some());
    assert_eq!(stored, serde_json::to_value(&plain).unwrap());
    let old: ClosedTab = serde_json::from_value(stored).unwrap();
    assert_eq!(old, plain);
    assert!(old.reseat(&model, fresh).is_none());
    // Another close ends the split, so there is no pane to return to.
    model.apply(Id::new_v4(), &Command::close(last)).unwrap();
    assert!(entry.reseat(&model, fresh).is_none());
}

#[test]
fn a_layout_is_only_restored_onto_the_revision_it_was_compared_with() {
    let (mut model, [first, tab, last]) = split();
    let entry = ClosedTab::from_model(&model, tab).unwrap().seated(&model);
    model.apply(Id::new_v4(), &Command::close(tab)).unwrap();
    let (&grid, current) = model.grids.iter().next().unwrap();
    let fresh = entry.restored_id().unwrap();
    let Some(Command::Grid {
        id,
        space,
        prior,
        tree: Some(tree),
    }) = entry.reseat(&model, fresh)
    else {
        panic!("Expected a layout.");
    };
    assert_eq!((id, space, prior), (grid, HOME, Some(current.revision)));
    let mut seen = Vec::new();
    tree.visit(&mut |id| seen.push(id));
    assert_eq!(seen, [first, fresh, last]);
    assert_eq!(tree.detach(fresh), Some(current.tree.clone()));
}

#[test]
fn the_same_address_in_every_pane_does_not_make_two_layouts_identical() {
    let (model, _) = split();
    let (&id, current) = model.grids.iter().next().unwrap();
    let displayed = |tree| Command::Grid {
        id,
        space: current.space,
        prior: Some(Id::new_v4()),
        tree: Some(tree),
    };
    assert!(already_restored(&model, &displayed(current.tree.clone())));
    let mut desired = current.tree.clone();
    if let Pane::Split { first_percent, .. } = &mut desired {
        *first_percent += 1;
    }
    assert!(!already_restored(&model, &displayed(desired)));
    let mut swapped = current.tree.clone();
    if let Pane::Split { first, second, .. } = &mut swapped {
        std::mem::swap(first, second);
    }
    assert!(!already_restored(&model, &displayed(swapped)));
}

#[test]
fn rebuilding_the_same_tree_under_another_grid_does_not_restore_into_it() {
    let (mut model, [_, tab, _]) = split();
    let entry = ClosedTab::from_model(&model, tab).unwrap().seated(&model);
    let fresh = entry.restored_id().unwrap();
    model.apply(Id::new_v4(), &Command::close(tab)).unwrap();
    let (&id, current) = model.grids.iter().next().unwrap();
    let original = current.clone();
    for (id, prior, tree) in [
        (id, Some(original.revision), None),
        (Id::new_v4(), None, Some(original.tree)),
    ] {
        model
            .apply(
                Id::new_v4(),
                &Command::Grid {
                    id,
                    space: HOME,
                    prior,
                    tree,
                },
            )
            .unwrap();
    }
    assert!(entry.reseat(&model, fresh).is_none());
}
