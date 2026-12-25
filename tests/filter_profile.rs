#![cfg(feature = "internal-filter-profile")]

use ml_style_vm::{
    EvalContext, Feature, Properties, TagTable, Value, compile_expression, compile_filter,
    filter_profile::{Fallback, inspect, take},
    internal_testing::{Backend, counts},
};
use serde_json::{Value as Json, json};
use std::sync::Arc;

#[test]
fn reports_the_rejected_operation_and_distinct_compiler_limits() {
    fn rejection(input: Json, ty: &str) -> Fallback {
        let e = compile_expression(&input, &json!({"type": ty}), None).unwrap();
        let path = inspect(&e, 14.);
        assert_eq!(path.original, Backend::Ast);
        assert_eq!(path.original_fallback, path.zoom_fallback);
        path.original_fallback.unwrap()
    }
    let nested = json!(["+", 1, ["length", ["concat", ["get", "name"], "!"]]]);
    assert_eq!(rejection(nested, "number"), Fallback::Unsupported("length"));
    let all = |n, keys| {
        let mut expr = vec![json!("all")];
        expr.extend((0..n).map(|i| json!(["has", format!("k{}", i % keys)])));
        Json::Array(expr)
    };
    assert_eq!(rejection(all(17, 17), "boolean"), Fallback::InputLimit);
    assert_eq!(rejection(all(257, 1), "boolean"), Fallback::NodeLimit);
    assert_eq!(rejection(all(230, 1), "boolean"), Fallback::OperationLimit);
    let deep = (0..17).fold(json!(["get", "n"]), |r, _| json!(["+", ["get", "n"], r]));
    assert_eq!(rejection(deep, "number"), Fallback::TemporaryLimit);
    assert_eq!(rejection(json!(["+", ["zoom"], 1]), "number"), Fallback::CameraOnly);
}

#[test]
fn inspection_does_not_count_or_warm_a_scan() {
    let label = compile_expression(&json!(["get", "name"]), &json!({"type":"formatted"}), None).unwrap();
    let scalar = compile_expression(
        &json!(["step", ["zoom"], ["number", ["get", "n"], 0], 10, ["length", ["concat", ["get", "name"], "!"]]]),
        &json!({"type":"number"}),
        None,
    )
    .unwrap();
    counts();
    take();
    assert_eq!(inspect(&label, 9.).at_zoom, Backend::Label);
    let path = inspect(&scalar, 9.);
    assert_eq!(path.original_fallback, Some(Fallback::Unsupported("length")));
    assert_eq!(path.zoom_fallback, None);
    assert_eq!(inspect(&scalar, 10.).zoom_fallback, path.original_fallback);
    assert_eq!(inspect(&scalar, f64::NAN).at_zoom, Backend::Ast);
    assert!(matches!(inspect(&scalar, 9.).at_zoom, Backend::Vm { .. }));
    assert_eq!(counts(), [0; 5]);
    assert_eq!(take().vm_calls, 0);

    let feature = Feature::default();
    let ctx = EvalContext::at_zoom(9.).with_feature(&feature);
    label.scan().evaluate(&ctx);
    scalar.scan().evaluate(&ctx);
    assert!(counts()[0] > 0);
    let p = take();
    assert_eq!((p.specialized_scalar, p.label_calls), (1, 1));
}

#[test]
fn counts_actual_instructions_guards_and_string_cache_hits() {
    let n = compile_expression(&json!(["number", ["get", "n"]]), &json!({"type":"number"}), None).unwrap();
    let filter = compile_filter(&json!(["==", ["get", "kind"], "park"]), None).unwrap();
    let table = TagTable::new(vec!["kind".into()], vec![Value::from("park")], vec![0, 0]);
    let f = Feature::new(Properties::tags(Arc::new(table), 0..2));
    let ctx = EvalContext::at_zoom(8.).with_feature(&f);
    take();
    assert!(n.try_evaluate(&ctx).is_err());
    let mut scan = filter.scan();
    for _ in 0..3 {
        assert!(matches!(scan.evaluate(&ctx), Value::Bool(true)));
    }
    let p = take();
    assert_eq!((p.vm_calls, p.vm_bails), (2, 1));
    assert_eq!((p.string_lookups, p.string_hits), (3, 2));
    assert_eq!(p.opcodes.values().sum::<usize>(), p.instructions);
    assert_eq!(p.opcodes["CheckedLoad"], 1);
    assert_eq!(p.opcodes["Return"], 1);
    assert!(take().opcodes.is_empty());
}

#[test]
fn counts_property_scans_tree_evals_and_row_cache_reasons() {
    use ml_style_vm::{Environment, PropertyValue, plan::PropertyPlan};

    let num = |expr: Json| PropertyValue::from(compile_expression(&expr, &json!({"type": "number"}), None).unwrap());
    let fmt = |expr: Json| PropertyValue::from(compile_expression(&expr, &json!({"type": "formatted"}), None).unwrap());

    let fixed_cam = num(json!(["+", ["zoom"], 1]));
    let single_key = num(json!(["number", ["get", "a"], 0]));
    let two_keys = num(json!(["+", ["number", ["get", "a"], 0], ["number", ["get", "b"], 0]]));
    let tree_expr = num(json!(["+", 1, ["length", ["concat", ["get", "name"], ["get", "b"]]]]));
    let label = fmt(json!(["concat", ["get", "a"], " ", ["get", "b"]]));
    let lit = PropertyValue::from(Value::from(2.0));

    take();
    let fixed_plan = PropertyPlan::new([&lit, &fixed_cam]);
    let all_memo_plan = PropertyPlan::new([&single_key, &fixed_cam]);
    let single_prog_plan = PropertyPlan::new([&two_keys]);
    let enabled_plan = PropertyPlan::new([&single_key, &two_keys]);
    let label_plan = PropertyPlan::new([&label]);
    let tree_plan = PropertyPlan::new([&tree_expr, &single_key]);
    let plan_profile = take();

    assert_eq!(plan_profile.row_cache_enabled, 3);
    assert_eq!(plan_profile.row_cache_disabled.get("single_program"), Some(&2));
    assert_eq!(plan_profile.row_cache_disabled.get("all_memoized"), Some(&1));
    assert_eq!(plan_profile.property_memo.get("direct"), Some(&1));
    assert_eq!(plan_profile.property_memo.get("camera"), Some(&2));
    assert_eq!(plan_profile.property_memo.get("tag"), Some(&3));
    assert_eq!(plan_profile.property_memo.get("none"), Some(&4));

    let env = Environment::at_zoom(14.);
    let mut fixed_scan = fixed_plan.scan(&env);
    let _ = fixed_scan.evaluate(None).unwrap();
    let mut tree_scan = tree_plan.scan(&env);
    let table = TagTable::new(
        vec!["name".into(), "a".into(), "b".into()],
        vec![Value::from("road"), Value::from(3.0), Value::from("!")],
        vec![0, 0, 1, 1, 2, 2],
    );
    let feature = Feature::new(Properties::tags(Arc::new(table), 0..6));
    let values = tree_scan.evaluate(&feature).unwrap();
    assert_eq!(values[0].as_f64(), Some(6.0));
    assert_eq!(values[1].as_f64(), Some(3.0));
    let _ = all_memo_plan.scan(&env);
    let _ = single_prog_plan.scan(&env);
    let _ = enabled_plan.scan(&env);
    let _ = label_plan.scan(&env);
    // An empty plan (such as a filter-only layer plan) does not count as a property scan.
    let empty_plan = PropertyPlan::new(core::iter::empty::<&PropertyValue>());
    let _ = empty_plan.scan(&env);

    let run_profile = take();
    assert_eq!(run_profile.property_scans, 6);
    assert_eq!(run_profile.property_fixed_scans, 1);
    assert_eq!(run_profile.property_zoom_prepares, 9);
    // fixed_cam (CameraOnly -> tree) + tree_expr (Unsupported("length") -> tree)
    assert_eq!(run_profile.tree_evals, 2);
}
