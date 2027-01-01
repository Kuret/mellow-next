use mellow_model::*;

#[test]
fn old_checkpoints_gain_no_filter_fields() {
    // This fixture predates the removal of ChromiumUblock. Its retired
    // adapter tag is the only change already made by the engine reader.
    let old: serde_json::Value =
        serde_json::from_str(include_str!("data/chromium-ubo.json")).unwrap();
    let model: Model = serde_json::from_value(old["checkpoint"].clone()).unwrap();
    model.validate().unwrap();
    assert_eq!(model.filters, Filters::default());
    assert!(model.filters.enabled.value);
    assert!(!model.filters.rules_trusted.value);
    assert_eq!(model.spaces[&HOME].filters.value, None);
    let expected = include_str!("data/pre-filters.json").trim_end();
    assert_eq!(serde_json::to_string(&model).unwrap(), expected);
    assert_eq!(serde_json::from_str::<Model>(expected).unwrap(), model);
}

#[test]
fn returning_to_inherited_settings_keeps_the_revision() {
    let mut model = Model::default();
    let mut prior = HOME;
    for on in [Some(false), None] {
        let rev = Id::new_v4();
        let command = Command::Filter(FilterEdit::Space {
            id: HOME,
            prior,
            on,
        });
        model.apply(rev, &command).unwrap();
        prior = rev;
    }
    let bytes = serde_json::to_vec(&model).unwrap();
    let saved: Model = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(
        saved.spaces[&HOME].filters,
        Field {
            value: None,
            revision: prior
        }
    );
}

#[test]
fn deleted_sources_keep_their_revision() {
    let mut model = Model::default();
    let id = Id::new_v4();
    let first = Id::new_v4();
    let add = Command::Filter(FilterEdit::Source {
        id,
        prior: None,
        source: Some(ListSource {
            url: "https://lists.test/ads".into(),
            title: "Ads".into(),
            trusted: false,
            on: true,
        }),
    });
    model.apply(first, &add).unwrap();
    model
        .apply(
            Id::new_v4(),
            &Command::Filter(FilterEdit::Source {
                id,
                prior: Some(first),
                source: None,
            }),
        )
        .unwrap();
    let before = model.clone();
    assert_eq!(model.apply(Id::new_v4(), &add), Err(Conflict::Stale));
    assert_eq!(before, model);
}

#[test]
fn concurrent_line_replacements_both_survive() {
    let mut model = Model::default();
    let original = Id::new_v4();
    let edit = |remove, id, text: &str| {
        Command::Filter(FilterEdit::Rules {
            remove,
            add: vec![RuleLine {
                id,
                text: text.into(),
            }],
            after: None,
        })
    };
    model
        .apply(Id::new_v4(), &edit(vec![], original, "old"))
        .unwrap();
    for new in ["one", "two"] {
        model
            .apply(Id::new_v4(), &edit(vec![original], Id::new_v4(), new))
            .unwrap();
    }
    let mut lines: Vec<_> = model
        .filters
        .rules
        .iter()
        .map(|line| line.text.as_str())
        .collect();
    lines.sort();
    assert_eq!(lines, ["one", "two"]);
    let before = model.clone();
    for bad in ["line\nbreak", &"x".repeat(4097)] {
        assert_eq!(
            model.apply(
                Id::new_v4(),
                &edit(vec![before.filters.rules[0].id], Id::new_v4(), bad)
            ),
            Err(Conflict::Invalid)
        );
        assert_eq!(model, before);
    }
}
