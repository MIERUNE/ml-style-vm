//! Compare every path to the original tree, including after a state-only edit.
#![cfg(feature = "internal-testing")]
use ml_style_vm::{
    Environment, EvalContext, Feature, Object, Properties, TagTable, Value,
    analysis::{Dependencies, ExecutionPath},
    plan::{LayerPlan, ScanError},
    style::{Paint, Style, optimize},
};
use proptest::prelude::*;
use serde_json::{Value as Json, json};
use std::sync::Arc;

// Only the root reads zoom so every generated expression is legal as a paint property.
fn number() -> impl Strategy<Value = Json> {
    let leaf = prop_oneof![
        Just(json!(["number", ["feature-state", "n"]])),
        Just(json!(["number", ["feature-state", "n"], -1])),
        Just(json!(["to-number", ["feature-state", "n"], 2])),
        Just(json!(["number", ["get", "x"], 0])),
        any::<i8>().prop_map(|n| json!(n)),
    ];
    leaf.prop_recursive(3, 12, 2, |inner| {
        (0..6u8, inner.clone(), inner).prop_map(|(op, a, b)| match op {
            0 => json!(["+", a, b]),
            1 => json!(["*", a, b]),
            2 => json!(["case", ["==", ["feature-state", "n"], null], a, b]),
            3 => json!(["case", ["has", "x"], a, b]),
            4 => json!(["case", ["to-boolean", ["feature-state", "n"]], a, b]),
            _ => json!(["-", ["+", a, b], a]),
        })
    })
}

fn state(value: Option<Json>) -> Object {
    let mut state = Object::new();
    if let Some(v) = value {
        state.insert("n".into(), Value::from_json(&v));
    }
    state
}

proptest! {
    #[test]
    fn state_edits_match_original_tree(
        a in number(), b in number(), stop in 1u8..20, linear in any::<bool>(),
        n in any::<i8>(), x in any::<i8>(),
    ) {
        let input = if linear {
            json!(["interpolate", ["linear"], ["zoom"], 0, a, stop, b])
        } else {
            json!(["step", ["zoom"], a, stop, b])
        };
        check(input, stop.into(), n, x)?;
    }
}

// Pin a compiled case as well. A generator that happened to use only
// interpreted expressions could agree with the tree without testing the VM.
#[test]
fn missing_state_takes_the_false_branch() {
    let input = json!([
        "case",
        ["to-boolean", ["feature-state", "n"]],
        ["number", ["feature-state", "n"], -1],
        ["number", ["feature-state", "n"]]
    ]);
    let expr = ml_style_vm::compile_expression(&input, &json!({"type":"number","default":0}), None).unwrap();
    assert_eq!(expr.explain().execution, ExecutionPath::Compiled);
    let ctx = EvalContext::default();
    let expected = expr.evaluate_tree(&ctx).unwrap_err();
    assert_eq!(expr.try_evaluate(&ctx).unwrap_err(), expected);
    check(input, 1., 0, 0).unwrap();
}

fn bits(value: &Value) -> u64 {
    value.as_f64().expect("line-offset is numeric").to_bits()
}

fn check(input: Json, stop: f64, n: i8, x: i8) -> Result<(), TestCaseError> {
    let mut doc = json!({"version":8,"sources":{"s":{"type":"vector","url":"local://tiles"}},
        "layers":[{"id":"l","type":"line","source":"s","source-layer":"l","paint":{"line-offset":input}}]});
    let original = Style::parse(doc.clone()).unwrap();
    optimize(&mut doc);
    let optimized = Style::parse(doc).unwrap();
    let key = Paint::LineOffset;
    let tree = original.layers()[0].paint(key).as_expression().unwrap();
    #[cfg(feature = "archive")]
    let restored = {
        use ml_style_vm::archive::Archive;
        let bytes = optimized.to_archive().unwrap().to_bytes().unwrap();
        Style::from_archive(Archive::from_bytes(&bytes).unwrap()).unwrap()
    };
    // Reuse the same tag indices with different dictionaries, then return to the first.
    let tagged = |v| {
        let table = Arc::new(TagTable::new(vec!["x".into()], vec![Value::Number(v)], vec![0, 0]));
        Feature::new(Properties::tags(table, 0..2))
    };
    let first = tagged(f64::from(x));
    let features = [first.clone(), tagged(f64::from(x) + 1.), Feature::default(), first];
    let states = [
        state(Some(json!(n))),
        state(None),
        state(Some(Json::Null)),
        state(Some(json!("bad"))),
        state(Some(json!("3"))),
        state(Some(json!(true))),
        state(Some(json!(-0.0))),
    ];
    for (path, style) in [
        ("original", &original),
        ("optimized", &optimized),
        #[cfg(feature = "archive")]
        ("restored", &restored),
    ] {
        let layer = &style.layers()[0];
        let paint = layer.paint(key);
        let plan = layer.try_property_plan([key]).unwrap();
        let layers = LayerPlan::new(style.layers(), [key]).unwrap();
        let mut scan = paint.scan();
        for z in [stop * 0.5, stop.next_down(), stop, stop.next_up(), stop.next_down()] {
            let env = Environment::at_zoom(z);
            let mut properties = plan.scan(&env);
            let mut rows = layers.scan(&env);
            // A stateful plan must reject bulk evaluation before the first callback.
            // Optimization may eliminate all state reads, so check the actual plan.
            let mut bulk = Vec::new();
            let result = rows.evaluate_many(&features, |i, l, v| bulk.push((i, l, bits(&v[0]))));
            if paint.dependencies().contains(Dependencies::FEATURE_STATE) {
                prop_assert_eq!(result, Err(ScanError::FeatureStateRequired));
                prop_assert!(bulk.is_empty());
            } else {
                result.unwrap();
                let expected: Vec<_> = features
                    .iter()
                    .enumerate()
                    .map(|(i, f)| {
                        let ctx = EvalContext::from(&env).with_feature(f);
                        (i, 0, tree.evaluate_tree(&ctx).map(|v| bits(&v)).unwrap_or(0))
                    })
                    .collect();
                prop_assert_eq!(bulk, expected, "bulk {} {} z={}", path, input, z);
            }
            for f in &features {
                for state in states.iter().chain(states.first()) {
                    let ctx = EvalContext::from(&env).with_feature_and_state(f, state);
                    let expected = tree.evaluate_tree(&ctx).map(|v| bits(&v));
                    // The style-spec default for line-offset on evaluation error is +0.
                    let value = expected.as_ref().copied().unwrap_or(0);
                    let info = || format!("{path} {input} z={z} state={state:?} props={:?}", f.properties);
                    prop_assert_eq!(paint.try_evaluate(&ctx).map(|v| bits(&v)), expected.clone(), "direct {}", info());
                    prop_assert_eq!(scan.try_evaluate(&ctx).map(|v| bits(&v)), expected, "scan {}", info());
                    prop_assert_eq!(
                        bits(&properties.evaluate_with_state(f, state).unwrap()[0]),
                        value,
                        "properties {}",
                        info()
                    );
                    let mut hits = Vec::new();
                    rows.evaluate_with_state(f, state, |i, v| hits.push((i, bits(&v[0])))).unwrap();
                    prop_assert_eq!(hits, [(0, value)], "layer {}", info());
                }
            }
        }
    }
    Ok(())
}
