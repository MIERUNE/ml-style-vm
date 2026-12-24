use ml_style_vm::{
    EvalContext, Feature, Properties, TagTable, Value, analysis::FilterConstraints, analysis::PropertyKeys,
    compile_expression, compile_filter, style::Style,
};
use serde_json::{Value as J, json};
use std::sync::Arc;

fn analyze(input: J) -> FilterConstraints {
    compile_filter(&input, None).unwrap().filter_constraints(0.0..24.0)
}

#[test]
fn required_property_and_mvt_lookup() {
    let a = analyze(json!(["all", [">=", ["zoom"], 12], ["==", ["get", "class"], "motorway"]]));
    assert!(!a.property_allows("class", None));
    assert!(!a.property_allows("class", Some(&Value::from("track"))));
    let table = TagTable::new(vec!["class".into()], vec![Value::from("motorway")], vec![0, 0]);
    let properties = Properties::tags(Arc::new(table), 0..2);
    assert!(!a.may_match(12.0_f64.next_down(), &properties));
    assert!(a.may_match(12., &properties));
    assert!(!a.may_match(12., &Properties::default()));
}

#[test]
fn missing_and_present_null_are_distinct() {
    let null = analyze(json!(["==", ["get", "x"], null]));
    let present_null = analyze(json!(["all", ["has", "x"], ["==", ["get", "x"], null]]));
    let absent = analyze(json!(["!", ["has", "x"]]));
    for (v, get_null, has_null, missing) in [
        (None, true, false, true),
        (Some(Value::Null), true, true, false),
        (Some(Value::Bool(false)), false, false, false),
    ] {
        assert_eq!(null.property_allows("x", v.as_ref()), get_null);
        assert_eq!(present_null.property_allows("x", v.as_ref()), has_null);
        assert_eq!(absent.property_allows("x", v.as_ref()), missing);
    }
}

#[test]
fn intersect_numeric_bounds_membership_and_exclusions() {
    let a =
        analyze(json!(["all", ["<=", 2, ["get", "x"]], ["<", ["number", ["get", "x"]], 5], ["!=", ["get", "x"], 3]]));
    assert_eq!(a.property_number_range("x"), Some(&(2.0..=5.0_f64.next_down())));
    assert!(!a.property_allows("x", None));
    assert!(a.property_allows("x", Some(&Value::Number(2.))));
    assert!(!a.property_allows("x", Some(&Value::Number(3.))));
    assert!(!a.property_allows("x", Some(&Value::Number(5.))));
    assert!(!a.property_allows("x", Some(&Value::from("2"))));
    let legacy = analyze(json!(["all", ["in", "x", 1, 2, 3, "2"], ["!in", "x", 3], [">", "x", 1]]));
    let values = legacy.property_values("x").unwrap();
    assert_eq!(values.len(), 1);
    assert_eq!(values[0].as_f64(), Some(2.));
    let c = analyze(json!([
        "any",
        ["all", [">", ["get", "x"], 0], ["<", ["get", "x"], 3]],
        ["all", [">=", ["get", "x"], 4], ["<=", ["get", "x"], 5]]
    ]));
    assert_eq!(c.property_number_range("x"), Some(&(0.0_f64.next_up()..=5.)));
}

#[test]
fn contradictory_conditions_rule_out_the_layer() {
    for input in [
        json!(["all", ["has", "x"], ["!has", "x"]]),
        json!(["all", ["!", ["has", "x"]], ["!=", ["get", "x"], null]]),
        json!(["all", [">", ["get", "x"], 3], ["<=", ["get", "x"], 3]]),
        json!(["all", ["==", ["get", "x"], 3], [">", ["get", "x"], 3]]),
        json!(["all", [">=", ["get", "x"], 3], ["<=", ["get", "x"], 3], ["!=", ["get", "x"], 3]]),
        json!(["!", ["any", ["has", "x"], ["!", ["has", "x"]]]]),
        json!(["all", ["in", "x", "a", "b"], ["!in", "x", "b", "a"]]),
    ] {
        assert!(analyze(input.clone()).is_impossible(), "{input}");
    }
}

#[test]
fn steps_cases_matches_let_and_bound_state() {
    let a = analyze(json!(["step", ["zoom"], false, 8, ["has", "x"], 12, false, 15, true]));
    assert_eq!(a.zoom_ranges(), &[8.0..12., 15.0..24.]);
    let e = json!([
        "let",
        "z",
        ["zoom"],
        [
            "case",
            ["<", ["var", "z"], ["number", ["global-state", "min"]]],
            false,
            ["match", ["get", "kind"], ["a", "b"], true, "c", ["has", "other"], false]
        ]
    ]);
    let filter = compile_filter(&e, Some(&ml_style_vm::GlobalState::from_values(&json!({"min":8})).unwrap())).unwrap();
    assert!(filter.filter_constraints(0.0..8.0).is_impossible());
    let a = filter.filter_constraints(8.0..10.0);
    assert!(a.property_allows("kind", Some(&Value::from("b"))));
    assert!(!a.property_allows("kind", Some(&Value::from("d"))));
    assert_eq!(analyze(e).zoom_ranges().first(), Some(&(0.0..24.0)));
    let numeric = analyze(json!(["match", ["get", "x"], [1, 2], false, true]));
    assert!(!numeric.property_allows("x", Some(&Value::Number(1.))));
    assert!(numeric.property_allows("x", Some(&Value::from("1"))));
}

#[test]
fn preserve_fallbacks_and_unknown_inputs() {
    for input in [
        json!(["==", ["number", ["get", "x"], 4], 4]),
        json!(["!", ["all", [">", ["pitch"], 30], [">=", ["zoom"], 12]]]),
        json!(["any", [">", ["zoom"], 12], ["==", ["feature-state", "selected"], true]]),
        json!(["!", [">", ["get", "x"], 0]]),
        json!(["has", "x", ["literal", {"x":false}]]),
    ] {
        assert!(analyze(input.clone()).may_match(14., &Properties::default()), "{input}");
    }
    let custom = compile_expression(
        &json!(["all", [">", ["get", "n"], 0], false]),
        &json!({"type":"boolean","default":true}),
        None,
    )
    .unwrap();
    assert!(custom.evaluate(&EvalContext::default()).is_truthy());
    assert!(!custom.filter_constraints(0.0..24.).is_impossible());
}

#[test]
fn document_pruning_is_opt_in_and_can_use_distinct_zoom_inputs() {
    let doc = Style::parse_lenient(json!({"layers":[
        {"type":"line","source":"v","source-layer":"roads","minzoom":8,"maxzoom":16,
         "filter":["all",[">=",["zoom"],12],["==",["get","class"],"motorway"]],
         "paint":{"line-width":["get","width"]}},
        {"type":"line","source":"v","source-layer":"roads","filter":["all",["has","never"],["!has","never"]]},
        {"type":"line","source":"v","source-layer":"roads","maxzoom":9,
         "filter":["all",[">=",["zoom"],10],["has",["string",["get","dynamic"]]]]},
        {"type":"line","source":"v","source-layer":"roads","minzoom":16,"filter":["has","other"]},
        {"type":"line","source":"v","source-layer":"invalid","filter":false,"paint":{"unknown":["get","x"]}}
    ]}));
    let roads = Some("roads");
    let keys = |display, tile| doc.filtered_property_keys("v", roads, display, tile);
    let empty = PropertyKeys::Known(Default::default());
    let highway = PropertyKeys::Known(["class".into(), "width".into()].into());
    assert_eq!(doc.property_keys("v", roads, 0.0..12.), PropertyKeys::All);
    assert_eq!(keys(0.0..12., None), empty);
    assert_eq!(keys(8.0..13., None), highway);
    assert_eq!(keys(10.0..11., Some(12.0..13.)), highway);
    assert_eq!(keys(12.0..13., Some(10.0..11.)), empty);
    assert_eq!(keys(8.0..9., Some(10.0..11.)), PropertyKeys::All);
    assert_eq!(doc.filtered_property_keys("v", Some("invalid"), 0.0..12., None), PropertyKeys::All);
}

#[test]
fn successful_evaluations_are_never_pruned() {
    let atoms = [
        json!(["has", "x"]),
        json!(["==", ["get", "x"], null]),
        json!(["!=", ["get", "x"], 1]),
        json!([">=", ["get", "x"], 1]),
        json!(["<", ["get", "x"], 2]),
        json!(["in", ["get", "x"], ["literal", [null, 1, 2]]]),
        json!(["match", ["get", "x"], [1, 2], true, false]),
        json!(["step", ["zoom"], false, 8, ["has", "x"], 12, true]),
        json!(["case", ["has", "x"], [">", ["zoom"], 8], true]),
    ];
    for a in &atoms {
        for b in &atoms {
            for op in ["all", "any"] {
                let pair = json!([op, a, b]);
                for input in [&pair, &json!(["!", pair])] {
                    let filter = compile_filter(input, None).unwrap();
                    let c = filter.filter_constraints(0.0..24.);
                    for x in [
                        None,
                        Some(Value::Null),
                        Some(Value::Bool(true)),
                        Some(Value::from("1")),
                        Some(Value::Number(1.)),
                        Some(Value::Number(2.)),
                        Some(Value::Number(f64::NAN)),
                    ] {
                        let entries = x.clone().map(|v| (Arc::from("x"), v)).into_iter().collect();
                        let feature = Feature::new(Properties::Object(Arc::new(entries)));
                        for zoom in [0., 8f64.next_down(), 8., 8f64.next_up(), 12.] {
                            let ctx = EvalContext::at_zoom(zoom).with_feature(&feature);
                            if filter.evaluate(&ctx).is_truthy() {
                                assert!(c.may_match(zoom, &feature.properties), "{input} on {x:?} at {zoom}");
                            }
                        }
                    }
                }
            }
        }
    }
}

#[test]
fn a_true_error_default_cannot_use_reject_on_error_shortcuts() {
    #[cfg(feature = "internal-testing")]
    use ml_style_vm::plan::FilterBatch;
    use ml_style_vm::plan::FilterPlan;
    let predicate = Arc::new(
        compile_expression(
            &json!(["all", [">", ["number", ["get", "n"]], 0], ["==", ["get", "k"], 1]]),
            &json!({"type":"boolean","default":true}),
            None,
        )
        .unwrap(),
    );
    let feature = Feature::default();
    let ctx = EvalContext::new(&feature);
    assert!(predicate.try_evaluate(&ctx).is_err());
    assert!(predicate.evaluate(&ctx).is_truthy());
    #[cfg(feature = "internal-testing")]
    assert!(!FilterBatch::supports(&predicate));
    #[cfg(feature = "internal-testing")]
    assert!(FilterBatch::compile(&[&predicate, &predicate]).is_empty());
    assert!(predicate.filter_equality().is_none());
    let plan = FilterPlan::new(&[predicate.clone(), predicate]);
    let mut matches = [false; 2];
    plan.evaluate(&ctx, &mut matches).unwrap();
    assert_eq!(matches, [true, true]);
}
