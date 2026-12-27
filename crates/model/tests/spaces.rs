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
