//! Compare scalar and planned evaluation with MapLibre Style Spec's featureFilter.
use ml_style_vm::{EvalContext, Feature, GeometryType, Properties, Value, compile_filter, plan::FilterPlan};
use serde_json::{Value as Json, json};
use std::sync::Arc;

fn feature(props: &Json) -> Feature {
    let Value::Object(values) = Value::from_json(props) else { unreachable!() };
    Feature::new(Properties::Object(values)).with_geometry_type(GeometryType::Point)
}

#[test]
fn javascript_filter_results() {
    let data: Json = serde_json::from_str(include_str!("compatibility/filter-results.json")).unwrap();
    let cases = data["cases"].as_array().unwrap();
    let filters: Vec<_> = cases.iter().map(|case| Arc::new(compile_filter(&case["input"], None).unwrap())).collect();
    let plan = FilterPlan::new(&filters);
    let mut results = vec![false; filters.len()];
    for (z, zoom) in data["zooms"].as_array().unwrap().iter().enumerate() {
        for (p, props) in data["properties"].as_array().unwrap().iter().enumerate() {
            let feature = feature(props);
            let ctx = EvalContext::at_zoom(zoom.as_f64().unwrap()).with_feature(&feature);
            plan.evaluate(&ctx, &mut results).unwrap();
            for (i, case) in cases.iter().enumerate() {
                let expected = case["expected"][z].as_str().unwrap().as_bytes()[p] == b'1';
                let Value::Bool(scalar) = filters[i].evaluate(&ctx) else { panic!("expected a boolean") };
                assert_eq!((scalar, results[i]), (expected, expected), "{} at {zoom} on {props}", case["input"]);
            }
        }
    }
}

// Style Spec src/feature_filter/feature_filter.test.ts (large_multiple).
// These inputs exceed the fuzzer's 4096-byte limit.
#[test]
fn large_legacy_membership() {
    for op in ["in", "!in"] {
        for mixed in [false, true] {
            let mut input = vec![json!(op), json!("foo")];
            if mixed {
                input.push(json!("b"));
                input.extend((0..2000).map(Json::from));
                input.push(json!("a"));
            } else {
                input.extend((0..2000).rev().map(Json::from));
            }
            let filter = compile_filter(&Json::Array(input), None).unwrap();
            for (value, member) in [
                (json!(0), true),
                (json!(1), true),
                (json!(1999), true),
                (json!(2000), false),
                (json!("1"), false),
                (json!("a"), mixed),
                (json!("b"), mixed),
            ] {
                let f = feature(&json!({"foo": value}));
                let ctx = EvalContext::at_zoom(0.).with_feature(&f);
                let Value::Bool(actual) = filter.try_evaluate(&ctx).unwrap() else { panic!("expected a boolean") };
                assert_eq!(actual, member == (op == "in"), "{op} {value} mixed={mixed}");
            }
        }
    }
}
