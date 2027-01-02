use ml_style_vm::{
    EvalContext, Feature, GeometryType, Properties, PropertyValue, TagTable, Value,
    style::{CompiledLayers, Key, Paint},
};
use serde_json::{Value as J, json};
use std::sync::Arc;

fn color(expr: J) -> PropertyValue {
    paint(Paint::FillColor, expr)
}

fn paint(prop: Paint, expr: J) -> PropertyValue {
    let (layers, errors) =
        CompiledLayers::compile(&json!({"layers":[{"id":"p","type":"fill","source":"s","paint":{prop.name():expr}}]}));
    assert!(errors.is_empty(), "{errors:?}");
    layers[0].paint(prop).clone()
}

#[test]
fn classification_matches_effective_colors() {
    for expr in [
        json!(["match", ["id"], [2, 4], "red", 5, "blue", "yellow"]),
        json!(["match", ["get", "x"], ["a", "b"], "red", "c", "green", "blue"]),
        json!(["step", ["get", "x"], "red", 2, "green", 4, "rgba(0,0,255,0.5)"]),
    ] {
        let prop = color(expr.clone());
        let classes = prop.color_classification().unwrap_or_else(|| panic!("{expr}: {prop:?}"));
        for value in [
            Value::Null,
            Value::Number(f64::NAN),
            Value::Number(-1.),
            Value::Number(1.999),
            Value::Number(2.),
            Value::Number(4.),
            Value::Number(5.),
            Value::from("a"),
            Value::from("b"),
            Value::from("c"),
            Value::from("2"),
        ] {
            let table = Arc::new(TagTable::new(vec!["x".into()], vec![value.clone()], vec![0, 0]));
            let mut f = Feature::new(Properties::tags(table, 0..2));
            f.id = Some(value);
            for feature in [&f, &Feature::default()] {
                let expected = prop.evaluate(&EvalContext::at_zoom(1.).with_feature(feature));
                assert_eq!(
                    classes.palette()[classes.classify(feature)].premultiplied_rgba(),
                    expected.as_color().unwrap().premultiplied_rgba(),
                    "{expr} {feature:?}"
                );
            }
        }
    }
}

#[test]
fn palette_changes_preserve_classes_but_new_rules_do_not() {
    let classify = |e| color(e).color_classification().unwrap();
    let a = classify(json!(["match", ["get", "x"], [1, 2], "red", 3, "red", "red"]));
    let b = classify(json!(["match", ["get", "x"], [2, 1], "blue", 3, "yellow", "black"]));
    assert!(a.same_classes(&b));
    assert_eq!(a.palette().len(), 3);
    for input in [json!(["id"]), json!(["get", "y"])] {
        assert!(!a.same_classes(&classify(json!(["match", input, [1, 2], "red", 3, "red", "red"]))));
    }
    assert!(!a.same_classes(&classify(json!(["match", ["get", "x"], 1, "red", [2, 3], "red", "red"]))));
    let step = |n, c: &str| classify(json!(["step", ["get", "x"], "red", n, c]));
    assert!(step(4, "red").same_classes(&step(4, "blue")));
    assert!(!step(4, "red").same_classes(&step(5, "red")));
    for e in [
        json!(["interpolate", ["linear"], ["get", "x"], 0, "red", 1, "blue"]),
        json!(["match", ["get", "x"], 1, ["get", "color"], "red"]),
        json!(["step", ["zoom"], ["match", ["get", "x"], 1, "red", "blue"], 10, "green"]),
        json!(["case", ["boolean", ["feature-state", "hover"], false], "red", "blue"]),
        json!(["case", ["boolean", ["global-state", "dark"], false], "red", "blue"]),
        json!(["match", ["global-state", "theme"], "dark", ["match", ["get", "x"], 1, "red", "blue"], "green"]),
        json!(["let", "s", ["feature-state", "hover"], ["match", ["get", "x"], 1, "red", "blue"]]),
        json!(["match", ["get", "x"], 1, ["case", ["==", ["feature-state", "a"], 1], "red", "blue"], "green"]),
        json!("red"),
    ] {
        assert!(color(e.clone()).color_classification().is_none(), "expected None for {e}");
    }
}

#[test]
fn theme_changes_reuse_indices_and_follow_the_evaluation_context() {
    use ml_style_vm::{GlobalState, style::LayerEditor};

    for rule in [
        json!(["match", ["id"], [1, 2], ["global-state", "low"], 3, "blue", ["global-state", "high"]]),
        json!(["step", ["id"], ["global-state", "low"], 3, ["global-state", "high"]]),
    ] {
        let mut editor = LayerEditor::new(&json!({"version":8,"state":{
            "low":{"default":"red"}, "high":{"default":"lime"}
        },"layers":[{"id":"p","type":"fill","source":"s","paint":{"fill-color":rule}}]}))
        .unwrap();
        let old = editor.layers()[0].paint(Paint::FillColor).color_classification().unwrap();
        editor.set_state_default("low", "purple").unwrap();
        let prop = editor.layers()[0].paint(Paint::FillColor);
        let next = prop.color_classification().unwrap();
        assert!(old.same_classes(&next));
        assert_ne!(old.palette()[0], next.palette()[0]);
        for raw in [
            json!({}),
            json!({"low":null,"high":"#0055ee"}),
            json!({"low":[1,2,3,0.5],"high":"bad"}),
            json!({"low":42}),
        ] {
            let state = GlobalState::from_values(&raw).unwrap();
            let themed = prop.color_classification_with_state(&state).unwrap();
            assert!(old.same_classes(&themed));
            for id in [Value::Number(2.), Value::Number(3.), Value::Number(4.), Value::Null, Value::from("2")] {
                let feature = Feature::default().with_id(id);
                let ctx = EvalContext::new(&feature).with_global_state(state.clone());
                let expected = prop.evaluate(&ctx);
                assert_eq!(
                    themed.palette()[old.classify(&feature)].premultiplied_rgba(),
                    expected.as_color().unwrap().premultiplied_rgba(),
                    "{raw} {feature:?}"
                );
            }
        }
    }
}

#[test]
fn palette_rejects_other_inputs_even_in_an_inactive_branch() {
    let prop = color(json!([
        "match",
        ["id"],
        1,
        ["case", ["boolean", ["global-state", "night"], false], ["get", "alt"], "red"],
        "blue"
    ]));
    assert!(prop.color_classification().is_none());
}

#[test]
fn bound_palette_ignores_runtime_overrides() {
    use ml_style_vm::{GlobalState, compile_property_expression};

    let bound = GlobalState::from_values(&json!({"ink":"red"})).unwrap();
    let runtime = GlobalState::from_values(&json!({"ink":"blue"})).unwrap();
    let expr = compile_property_expression(
        &json!(["match", ["id"], 1, ["global-state", "ink"], "lime"]),
        &json!({"type":"color","property-type":"data-driven","default":"black"}),
        Some(&bound),
    )
    .unwrap();
    let prop = PropertyValue::from(expr);
    let classes = prop.color_classification_with_state(&runtime).unwrap();
    let feature = Feature::default().with_id(Value::Number(1.));
    let ctx = EvalContext::new(&feature).with_global_state(runtime);
    let actual = classes.palette()[classes.classify(&feature)].premultiplied_rgba();
    assert_eq!(actual, [1., 0., 0., 1.]);
    assert_eq!(actual, prop.evaluate(&ctx).as_color().unwrap().premultiplied_rgba());
}

#[test]
fn nested_discrete_rules_match_effective_colors() {
    let rules = [
        // Nested match inside match (both matched and otherwise arms)
        json!([
            "match",
            ["get", "x"],
            "a",
            ["match", ["get", "y"], 1, "red", 2, "orange", "yellow"],
            "b",
            "green",
            ["match", ["id"], [1, 2], "blue", "purple"]
        ]),
        // Case with logical operators, membership, and fallible ordering comparison
        json!([
            "case",
            ["all", ["==", ["get", "x"], "a"], ["<", ["get", "y"], 2]],
            "red",
            ["any", ["==", ["get", "x"], "b"], ["in", ["get", "x"], ["literal", ["c", "d"]]]],
            "green",
            ["has", "y"],
            "blue",
            "black"
        ]),
        // Match inside case and case inside match
        json!([
            "case",
            ["==", ["geometry-type"], "LineString"],
            ["match", ["get", "x"], "a", "red", "b", "green", "blue"],
            ["match", ["get", "x"], "a", ["case", ["<", ["get", "y"], 0], "yellow", "orange"], "white"]
        ]),
        // Step with fallback assertion and nested match/step
        json!(["step", ["number", ["get", "y"], 3], "red", 2, "blue"]),
        json!([
            "match",
            ["get", "x"],
            "a",
            ["step", ["get", "y"], "red", 0, "green", 4, "blue"],
            ["step", ["number", ["get", "y"], 5], "yellow", 2, ["match", ["geometry-type"], "Polygon", "pink", "gray"]]
        ]),
        // Match on general feature expression and geometry-type
        json!(["match", ["coalesce", ["get", "x"], ["get", "y"]], "a", "red", "not-a-number", "green", "blue"]),
        json!(["match", ["geometry-type"], "Point", "red", "LineString", "green", "blue"]),
        // Let + var shared across branch tests and leaf colors
        json!([
            "let",
            "k",
            ["get", "x"],
            "hi",
            "purple",
            [
                "case",
                ["==", ["var", "k"], "a"],
                ["var", "hi"],
                ["==", ["var", "k"], "b"],
                "green",
                ["match", ["get", "y"], 2, ["var", "hi"], "black"]
            ]
        ]),
    ];

    let xs = [Value::Null, Value::from("a"), Value::from("b"), Value::from("c"), Value::Number(2.)];
    let ys = [
        Value::Null,
        Value::Number(f64::NAN),
        Value::Number(f64::NEG_INFINITY),
        Value::Number(-1.),
        Value::Number(-0.0),
        Value::Number(0.0),
        Value::Number(2.),
        Value::Number(4.),
        Value::Number(f64::INFINITY),
        Value::from("not-a-number"),
    ];
    let geoms = [GeometryType::Point, GeometryType::LineString, GeometryType::Polygon];

    for expr in rules {
        let prop = color(expr.clone());
        let classes = prop.color_classification().unwrap_or_else(|| panic!("expected Some for {expr}"));
        for x in &xs {
            for y in &ys {
                let table =
                    Arc::new(TagTable::new(vec!["x".into(), "y".into()], vec![x.clone(), y.clone()], vec![0, 0, 1, 1]));
                for &geom in &geoms {
                    let mut f = Feature::new(Properties::tags(table.clone(), 0..4)).with_geometry_type(geom);
                    f.id = Some(y.clone());
                    let expected = prop.evaluate(&EvalContext::at_zoom(5.).with_feature(&f));
                    let actual = classes.palette()[classes.classify(&f)];
                    assert_eq!(
                        actual.premultiplied_rgba(),
                        expected.as_color().unwrap().premultiplied_rgba(),
                        "expr={expr} x={x:?} y={y:?} geom={geom:?}"
                    );
                }
            }
        }
        // Missing properties altogether
        let empty = Feature::default();
        let expected = prop.evaluate(&EvalContext::at_zoom(5.).with_feature(&empty));
        assert_eq!(
            classes.palette()[classes.classify(&empty)].premultiplied_rgba(),
            expected.as_color().unwrap().premultiplied_rgba(),
            "empty feature for {expr}"
        );
    }
}

#[test]
fn nested_same_classes_tracks_structure_and_theme_edits() {
    use ml_style_vm::{GlobalState, style::LayerEditor};

    let classify = |e| color(e).color_classification().unwrap();

    // Leaf edits (including swapping literal <-> global-state case) preserve classes
    let base = classify(json!([
        "case",
        ["==", ["get", "x"], "a"],
        ["match", ["get", "y"], 1, "red", "blue"],
        ["step", ["number", ["get", "y"], 3], "green", 2, "yellow"]
    ]));
    let recolored = classify(json!([
        "case",
        ["==", ["get", "x"], "a"],
        ["match", ["get", "y"], 1, ["case", ["boolean", ["global-state", "dark"], false], "#111", "#eee"], "#222"],
        ["step", ["number", ["get", "y"], 3], "#333", 2, "#444"]
    ]));
    assert!(base.same_classes(&recolored));
    assert_eq!(base.palette().len(), recolored.palette().len());

    // Changing a let-bound leaf color preserves classes
    let let_a = classify(json!(["let", "c", "red", ["match", ["get", "x"], "a", ["var", "c"], "blue"]]));
    let let_b = classify(json!(["let", "c", "lime", ["match", ["get", "x"], "a", ["var", "c"], "black"]]));
    assert!(let_a.same_classes(&let_b));

    // Structural, predicate, threshold, label, or input edits invalidate classes
    for changed in [
        json!([
            "case",
            ["==", ["get", "x"], "b"],
            ["match", ["get", "y"], 1, "red", "blue"],
            ["step", ["number", ["get", "y"], 3], "green", 2, "yellow"]
        ]),
        json!([
            "case",
            ["!=", ["get", "x"], "a"],
            ["match", ["get", "y"], 1, "red", "blue"],
            ["step", ["number", ["get", "y"], 3], "green", 2, "yellow"]
        ]),
        json!([
            "case",
            ["==", ["get", "x"], "a"],
            ["match", ["get", "y"], 2, "red", "blue"],
            ["step", ["number", ["get", "y"], 3], "green", 2, "yellow"]
        ]),
        json!([
            "case",
            ["==", ["get", "x"], "a"],
            ["match", ["get", "y"], 1, "red", "blue"],
            ["step", ["number", ["get", "y"], 4], "green", 2, "yellow"]
        ]),
        json!([
            "case",
            ["==", ["get", "x"], "a"],
            ["match", ["get", "y"], 1, "red", "blue"],
            ["step", ["number", ["get", "y"], 3], "green", 5, "yellow"]
        ]),
        json!(["match", ["get", "x"], "a", "red", "blue"]),
    ] {
        assert!(!base.same_classes(&classify(changed.clone())), "expected same_classes=false for {changed}");
    }

    // Theme changes on nested rules with let + global-state reuse class indices
    let rule = json!([
        "let",
        "accent",
        ["global-state", "accent"],
        [
            "case",
            ["==", ["get", "x"], "a"],
            ["match", ["get", "y"], 1, ["var", "accent"], "blue"],
            ["step", ["get", "y"], ["global-state", "fallback"], 2, ["var", "accent"]]
        ]
    ]);
    let mut editor = LayerEditor::new(&json!({
        "version": 8,
        "state": {"accent": {"default": "red"}, "fallback": {"default": "green"}},
        "layers": [{"id": "p", "type": "fill", "source": "s", "paint": {"fill-color": rule}}]
    }))
    .unwrap();
    let old = editor.layers()[0].paint(Paint::FillColor).color_classification().unwrap();
    editor.set_state_default("accent", "purple").unwrap();
    let prop = editor.layers()[0].paint(Paint::FillColor);
    let next = prop.color_classification().unwrap();
    assert!(old.same_classes(&next));

    for raw in [json!({}), json!({"accent": null, "fallback": "#0055ee"}), json!({"accent": 42})] {
        let state = GlobalState::from_values(&raw).unwrap();
        let themed = prop.color_classification_with_state(&state).unwrap();
        assert!(old.same_classes(&themed));
        for (x, y) in [
            (Value::from("a"), Value::Number(1.)),
            (Value::from("b"), Value::Number(1.)),
            (Value::from("b"), Value::Null),
        ] {
            let table = Arc::new(TagTable::new(vec!["x".into(), "y".into()], vec![x, y], vec![0, 0, 1, 1]));
            let f = Feature::new(Properties::tags(table, 0..4));
            let ctx = EvalContext::new(&f).with_global_state(state.clone());
            let expected = prop.evaluate(&ctx);
            assert_eq!(
                themed.palette()[old.classify(&f)].premultiplied_rgba(),
                expected.as_color().unwrap().premultiplied_rgba(),
                "{raw} {f:?}"
            );
        }
    }
}

#[test]
fn null_default_properties_reject_fallible_trees_but_accept_infallible_nested_match() {
    for expr in [
        json!(["case", ["<", ["get", "x"], 2], "red", "blue"]),
        json!(["step", ["number", ["get", "x"], 3], "red", 2, "blue"]),
        json!(["match", ["coalesce", ["get", "x"], ["get", "y"]], "a", "red", "blue"]),
    ] {
        assert!(
            paint(Paint::FillOutlineColor, expr.clone()).color_classification().is_none(),
            "expected None for fallible fill-outline-color: {expr}"
        );
    }

    let infallible = paint(
        Paint::FillOutlineColor,
        json!(["match", ["get", "x"], "a", ["match", ["get", "y"], 1, "red", "blue"], "green"]),
    );
    let classes = infallible.color_classification().expect("infallible nested match has no default fallback");
    assert_eq!(classes.palette().len(), 3);
    for (x, y) in [(Value::from("a"), Value::Number(1.)), (Value::from("a"), Value::Null), (Value::Null, Value::Null)] {
        let table = Arc::new(TagTable::new(vec!["x".into(), "y".into()], vec![x, y], vec![0, 0, 1, 1]));
        let f = Feature::new(Properties::tags(table, 0..4));
        let expected = infallible.evaluate(&EvalContext::new(&f));
        assert_eq!(
            classes.palette()[classes.classify(&f)].premultiplied_rgba(),
            expected.as_color().unwrap().premultiplied_rgba()
        );
    }
}

#[test]
fn same_classes_covers_tree_node_and_predicate_shapes() {
    let classify = |e| color(e).color_classification().unwrap();

    // Reject non-feature nested step input and non-feature general match input.
    assert!(
        color(json!(["match", ["get", "x"], "a", ["step", ["feature-state", "n"], "red", 1, "blue"], "green"]))
            .color_classification()
            .is_none()
    );
    assert!(
        color(json!(["match", ["coalesce", ["get", "x"], ["feature-state", "y"]], "a", "red", "blue"]))
            .color_classification()
            .is_none()
    );

    // Same palette length, different default_index (infallible nested match vs fallible match on coalesce).
    let infallible = classify(json!(["match", ["get", "x"], "a", ["match", ["get", "y"], 1, "red", "blue"], "green"]));
    let fallible = classify(json!(["match", ["coalesce", ["get", "x"], "z"], "a", "red", "green"]));
    assert_eq!(infallible.palette().len(), fallible.palette().len());
    assert!(!infallible.same_classes(&fallible));

    // Tree vs Flat with same palette length.
    let flat_three = classify(json!(["match", ["get", "x"], "a", "red", "b", "blue", "green"]));
    assert_eq!(infallible.palette().len(), flat_three.palette().len());
    assert!(!infallible.same_classes(&flat_three));
    assert!(!flat_three.same_classes(&infallible));

    // Direct vs general match input and differing match arm/case shapes.
    let gen_match_a = classify(json!(["match", ["coalesce", ["get", "x"], ["get", "y"]], "a", "red", "blue"]));
    let gen_match_b = classify(json!(["match", ["coalesce", ["get", "x"], ["get", "y"]], "a", "lime", "black"]));
    let gen_match_c = classify(json!(["match", ["coalesce", ["get", "y"], ["get", "x"]], "a", "red", "blue"]));
    assert!(gen_match_a.same_classes(&gen_match_b));
    assert!(!gen_match_a.same_classes(&gen_match_c));
    let nested_direct = classify(json!(["case", ["has", "x"], ["match", ["get", "x"], "a", "red", "blue"], "green"]));
    let nested_direct_diff =
        classify(json!(["case", ["has", "x"], ["match", ["get", "y"], "a", "red", "blue"], "green"]));
    let nested_gen = classify(json!([
        "case",
        ["has", "x"],
        ["match", ["coalesce", ["get", "x"], "z"], "a", "red", "blue"],
        "green"
    ]));
    assert!(!nested_direct.same_classes(&nested_direct_diff));
    assert!(!nested_direct.same_classes(&nested_gen));

    // Direct vs general step input inside a tree.
    let direct_step = classify(json!(["case", ["has", "x"], ["step", ["get", "y"], "red", 1, "blue"], "green"]));
    let general_step =
        classify(json!(["case", ["has", "x"], ["step", ["number", ["get", "y"], 0], "red", 1, "blue"], "green"]));
    let direct_step_y = classify(json!(["case", ["has", "x"], ["step", ["get", "z"], "red", 1, "blue"], "green"]));
    assert!(!direct_step.same_classes(&general_step));
    assert!(!direct_step.same_classes(&direct_step_y));

    // Case branch count mismatch & mismatched tree node kinds.
    let case_one = classify(json!(["case", ["has", "x"], ["match", ["get", "y"], 1, "red", "blue"], "green"]));
    let case_two = classify(json!(["case", ["has", "x"], "red", ["has", "y"], "blue", "green"]));
    assert_eq!(case_one.palette().len(), case_two.palette().len());
    assert!(!case_one.same_classes(&case_two));

    // Complex pure-feature predicates covering at, in, index-of, slice, length, let/var, case/match/step, collator, coercion.
    let rich_pred = |c1: &str, c2: &str| {
        classify(json!([
            "case",
            [
                "all",
                ["==", ["at", 0, ["literal", ["a", "b"]]], ["slice", ["to-string", ["get", "x"]], 0, 1]],
                ["in", ["get", "x"], ["literal", ["a", "b"]]],
                [">=", ["index-of", "a", ["to-string", ["get", "x"]], 0], 0],
                [">", ["length", ["to-string", ["get", "x"]]], 0],
                ["==", ["get", "x"], "a", ["collator", {"case-sensitive": false}]],
                ["let", "k", ["get", "x"], ["all", ["==", ["var", "k"], "a"], ["!=", ["var", "k"], "z"]]],
                ["==", ["case", ["has", "y"], 1, 0], 1],
                ["==", ["match", ["get", "y"], 1, 1, 0], 1],
                ["==", ["step", ["number", ["get", "y"], 0], 0, 1, 1], 1]
            ],
            c1,
            c2
        ]))
    };
    let r1 = rich_pred("red", "blue");
    let r2 = rich_pred("lime", "black");
    assert!(r1.same_classes(&r2));

    // Differing optional sub-expressions (index-of with vs without `from`, comparison with vs without collator),
    // differing expression types, and differing node variants inside predicates.
    let with_from =
        classify(json!(["case", [">=", ["index-of", "a", ["to-string", ["get", "x"]], 0], 0], "red", "blue"]));
    let without_from =
        classify(json!(["case", [">=", ["index-of", "a", ["to-string", ["get", "x"]]], 0], "red", "blue"]));
    assert!(!with_from.same_classes(&without_from));
    let with_collator =
        classify(json!(["case", ["==", ["get", "x"], "a", ["collator", {"case-sensitive": false}]], "red", "blue"]));
    let without_collator = classify(json!(["case", ["==", ["get", "x"], "a"], "red", "blue"]));
    assert!(!with_collator.same_classes(&without_collator));
    let num_vs_str = classify(json!(["case", ["==", ["number", ["get", "x"], 0], 1], "red", "blue"]));
    let str_cmp = classify(json!(["case", ["==", ["string", ["get", "x"], ""], "1"], "red", "blue"]));
    assert!(!num_vs_str.same_classes(&str_cmp));
    let has_pred = classify(json!(["case", ["has", "x"], "red", "blue"]));
    assert!(!has_pred.same_classes(&without_collator));
}
