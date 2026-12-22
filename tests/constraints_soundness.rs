//! Exhaustive and property-based soundness verification of `FilterConstraints`
//! abstract interpretation:
//!
//!   forall z in domain, props: eval(filter, z, props) == true => constraints.may_match(z, props)
//!
//! Covers every operator handled by `src/constraints/`, IEEE-754 boundary floats
//! (`NaN`, `-0.0`, `+0.0`, subnormals, `next_up`/`next_down`, `±f64::MAX`, `±Inf`),
//! missing vs present `null`, legacy filters, `global-state`, `let`/`var` DAG
//! visit budgets, widening limits, and `Layer`/`Style` property-key pruning.

use core::ops::Range;
use ml_style_vm::{
    EvalContext, Expression, Feature, GeometryType, GlobalState, Object, Properties, Value,
    analysis::{FilterConstraints, PropertyKeys},
    compile_filter,
    style::Style,
};
use serde_json::{Value as J, json};
use std::sync::Arc;

fn representative_values() -> Vec<Option<Value>> {
    vec![
        None,
        Some(Value::Null),
        Some(Value::Bool(false)),
        Some(Value::Bool(true)),
        Some(Value::Number(f64::NAN)),
        Some(Value::Number(f64::NEG_INFINITY)),
        Some(Value::Number(-f64::MAX)),
        Some(Value::Number(-1.0)),
        Some(Value::Number(-5e-324)),
        Some(Value::Number(-0.0)),
        Some(Value::Number(0.0)),
        Some(Value::Number(5e-324)),
        Some(Value::Number(1.0_f64.next_down())),
        Some(Value::Number(1.0)),
        Some(Value::Number(1.0_f64.next_up())),
        Some(Value::Number(2.0)),
        Some(Value::Number(f64::MAX)),
        Some(Value::Number(f64::INFINITY)),
        Some(Value::from("")),
        Some(Value::from("0")),
        Some(Value::from("1")),
        Some(Value::from("a")),
        Some(Value::from("b")),
        Some(Value::Array(Arc::from([Value::Number(1.0)]))),
        Some(Value::Object(Arc::new(Object::default()))),
    ]
}

fn compact_values() -> Vec<Option<Value>> {
    vec![
        None,
        Some(Value::Null),
        Some(Value::Bool(false)),
        Some(Value::Bool(true)),
        Some(Value::Number(f64::NAN)),
        Some(Value::Number(f64::NEG_INFINITY)),
        Some(Value::Number(-0.0)),
        Some(Value::Number(0.0)),
        Some(Value::Number(5e-324)),
        Some(Value::Number(1.0_f64.next_down())),
        Some(Value::Number(1.0)),
        Some(Value::Number(1.0_f64.next_up())),
        Some(Value::Number(f64::MAX)),
        Some(Value::Number(f64::INFINITY)),
        Some(Value::from("a")),
        Some(Value::from("1")),
    ]
}

const REPRESENTATIVE_ZOOMS: &[f64] = &[
    f64::NEG_INFINITY,
    -1.0,
    -5e-324,
    -0.0,
    0.0,
    5e-324,
    4.0_f64.next_down(),
    4.0,
    4.0_f64.next_up(),
    8.0_f64.next_down(),
    8.0,
    8.0_f64.next_up(),
    12.0_f64.next_down(),
    12.0,
    12.0_f64.next_up(),
    24.0_f64.next_down(),
    24.0,
    f64::MAX.next_down(),
    f64::MAX,
    f64::INFINITY,
    f64::NAN,
];

fn make_feature(x: &Option<Value>, y: &Option<Value>, id: Option<Value>, geom: GeometryType) -> Feature {
    let mut map = Object::default();
    if let Some(v) = x {
        map.insert(Arc::from("x"), v.clone());
    }
    if let Some(v) = y {
        map.insert(Arc::from("y"), v.clone());
    }
    let mut feature = Feature::new(Properties::Object(Arc::new(map)));
    feature.id = id;
    feature.geometry_type = Some(geom);
    feature
}

fn assert_structural_invariants(c: &FilterConstraints, domain: &Range<f64>, label: &str) {
    let ranges = c.zoom_ranges();
    assert!(ranges.len() <= 64, "{label}: zoom_ranges len {} > 64", ranges.len());
    for (i, r) in ranges.iter().enumerate() {
        assert!(r.start < r.end, "{label}: invalid range {r:?}");
        if domain.start < domain.end {
            assert!(r.start >= domain.start && r.end <= domain.end, "{label}: range {r:?} outside domain {domain:?}");
        }
        if let Some(prev) = i.checked_sub(1).map(|j| &ranges[j]) {
            assert!(prev.end <= r.start, "{label}: unsorted/overlapping ranges {prev:?} and {r:?}");
        }
    }
    for (key, values) in c.finite_properties() {
        assert!(values.len() <= 256, "{label}: property {key:?} values len {} > 256", values.len());
        for (i, a) in values.iter().enumerate() {
            for b in &values[i + 1..] {
                assert!(!a.strict_eq(b), "{label}: duplicate value {a:?} in property_values({key:?})");
            }
        }
    }
}

fn assert_sound_over(
    filter: &Expression,
    domain: Range<f64>,
    zooms: &[f64],
    features: &[(Feature, Option<Value>, Option<Value>)],
    label: &str,
) {
    let c = filter.filter_constraints(domain.clone());
    assert_structural_invariants(&c, &domain, label);

    for (feature, x, y) in features {
        let mut ctx = EvalContext::default().with_feature(feature);
        for &z in zooms {
            ctx.set_zoom(z);
            if !filter.evaluate(&ctx).is_truthy() {
                continue;
            }
            if !z.is_finite() {
                assert!(c.may_match(z, &feature.properties), "{label}: non-finite zoom {z} rejected");
                continue;
            }
            if !domain.contains(&z) {
                continue;
            }
            assert!(!c.is_impossible(), "{label}: falsely impossible at z={z}, x={x:?}, y={y:?}");
            assert!(c.may_match(z, &feature.properties), "{label}: may_match=false at z={z}, x={x:?}, y={y:?}");
            assert!(
                c.zoom_ranges().iter().any(|r| r.contains(&z)),
                "{label}: z={z} missing from zoom_ranges {:?} (x={x:?}, y={y:?})",
                c.zoom_ranges()
            );
            for (key, val) in [("x", x), ("y", y)] {
                assert!(
                    c.property_allows(key, val.as_ref()),
                    "{label}: property_allows({key:?}, {val:?})=false at z={z}"
                );
                if let Some(allowed) = c.property_values(key) {
                    let needle = val.as_ref().unwrap_or(&Value::Null);
                    assert!(
                        allowed.iter().any(|v| v.strict_eq(needle)),
                        "{label}: {val:?} missing from property_values({key:?})={allowed:?} at z={z}"
                    );
                }
                if let Some(range) = c.property_number_range(key) {
                    assert!(
                        val.as_ref().and_then(Value::as_f64).is_some_and(|n| range.contains(&n)),
                        "{label}: {val:?} outside property_number_range({key:?})={range:?} at z={z}"
                    );
                }
            }
        }
    }
}

fn single_key_features() -> Vec<(Feature, Option<Value>, Option<Value>)> {
    representative_values()
        .into_iter()
        .map(|x| {
            let f = make_feature(&x, &None, None, GeometryType::Point);
            (f, x, None)
        })
        .collect()
}

fn state_with_special_values() -> GlobalState {
    let mut map = Object::default();
    map.insert(Arc::from("nan"), Value::Number(f64::NAN));
    map.insert(Arc::from("pos_inf"), Value::Number(f64::INFINITY));
    map.insert(Arc::from("neg_inf"), Value::Number(f64::NEG_INFINITY));
    map.insert(Arc::from("neg_zero"), Value::Number(-0.0));
    map.insert(Arc::from("pos_zero"), Value::Number(0.0));
    map.insert(Arc::from("one"), Value::Number(1.0));
    map.insert(Arc::from("max_num"), Value::Number(f64::MAX));
    map.insert(Arc::from("min_num"), Value::Number(-f64::MAX));
    map.insert(Arc::from("null_v"), Value::Null);
    map.insert(Arc::from("true_v"), Value::Bool(true));
    map.insert(Arc::from("false_v"), Value::Bool(false));
    map.insert(Arc::from("str_v"), Value::from("a"));
    map.insert(Arc::from("arr_v"), Value::Array(Arc::from([Value::Number(1.0)])));
    map.insert(
        Arc::from("arr_special"),
        Value::Array(Arc::from([
            Value::Null,
            Value::Number(f64::NAN),
            Value::Number(-0.0),
            Value::Number(f64::INFINITY),
            Value::from("a"),
        ])),
    );
    map.insert(Arc::from("obj_v"), Value::Object(Arc::new(Object::default())));
    GlobalState::from_object(Arc::new(map))
}

#[test]
fn exhaustive_property_comparisons_and_negations_are_sound() {
    let features = single_key_features();
    let state = state_with_special_values();
    let zoom_sample = &[0.0, 8.0];
    let literals = [
        json!(null),
        json!(false),
        json!(true),
        json!(-0.0),
        json!(0.0),
        json!(1.0),
        json!(1.0_f64.next_down()),
        json!(1.0_f64.next_up()),
        json!(f64::MAX),
        json!(-f64::MAX),
        json!(""),
        json!("1"),
        json!("a"),
        json!(["literal", [1]]),
        json!(["literal", {}]),
        json!(["global-state", "nan"]),
        json!(["global-state", "pos_inf"]),
        json!(["global-state", "neg_inf"]),
        json!(["global-state", "neg_zero"]),
        json!(["global-state", "max_num"]),
        json!(["global-state", "min_num"]),
        json!(["global-state", "null_v"]),
        json!(["global-state", "arr_v"]),
        json!(["global-state", "obj_v"]),
        json!(["global-state", "missing_state"]),
    ];

    for op in ["==", "!=", "<", "<=", ">", ">="] {
        for lit in &literals {
            for expr in [
                json!([op, ["get", "x"], lit]),
                json!([op, lit, ["get", "x"]]),
                json!(["!", [op, ["get", "x"], lit]]),
                json!(["!", [op, lit, ["get", "x"]]]),
                // Single-argument assertions around the operand and literal
                json!([op, ["number", ["get", "x"]], lit]),
                json!(["!", [op, ["number", ["get", "x"]], lit]]),
                json!([op, ["get", "x"], ["number", lit]]),
                json!(["!", [op, ["get", "x"], ["number", lit]]]),
            ] {
                let Ok(compiled) = compile_filter(&expr, Some(&state)) else { continue };
                assert_sound_over(&compiled, 0.0..24.0, zoom_sample, &features, &expr.to_string());
            }
        }
    }
}

#[test]
fn exhaustive_zoom_comparisons_steps_and_domains_are_sound() {
    let features = vec![(make_feature(&None, &None, None, GeometryType::Point), None, None)];
    let state = state_with_special_values();
    let domains = [
        0.0..24.0,
        -10.0..10.0,
        0.0..f64::INFINITY,
        f64::NEG_INFINITY..f64::INFINITY,
        8.0..8.0,
        8.0..8.0_f64.next_up(),
        -0.0..5e-324,
        f64::MAX.next_down()..f64::INFINITY,
        f64::NAN..24.0,
        0.0..f64::NAN,
    ];
    let rhs_values = [
        json!(-1.0),
        json!(-0.0),
        json!(0.0),
        json!(5e-324),
        json!(8.0),
        json!(f64::MAX),
        json!(["global-state", "nan"]),
        json!(["global-state", "pos_inf"]),
        json!(["global-state", "neg_inf"]),
        json!(["global-state", "neg_zero"]),
        json!(["global-state", "max_num"]),
    ];

    for op in ["==", "!=", "<", "<=", ">", ">="] {
        for rhs in &rhs_values {
            for expr in [
                json!([op, ["zoom"], rhs]),
                json!([op, rhs, ["zoom"]]),
                json!(["!", [op, ["zoom"], rhs]]),
                json!(["!", rhs_flipped(op, rhs)]),
            ] {
                let Ok(compiled) = compile_filter(&expr, Some(&state)) else { continue };
                for domain in &domains {
                    assert_sound_over(
                        &compiled,
                        domain.clone(),
                        REPRESENTATIVE_ZOOMS,
                        &features,
                        &format!("{expr} in {domain:?}"),
                    );
                }
            }
        }
    }

    // Step expressions on zoom (positive and negated, including negative and boundary stops).
    for expr in [
        json!(["step", ["zoom"], false, 0, true, 8, false, 12, true]),
        json!(["!", ["step", ["zoom"], false, 0, true, 8, false, 12, true]]),
        json!(["step", ["number", ["zoom"]], true, -1, false, 0, true, 8, false]),
        json!(["!", ["step", ["number", ["zoom"]], true, -1, false, 0, true, 8, false]]),
    ] {
        let compiled = compile_filter(&expr, None).unwrap();
        for domain in &domains {
            assert_sound_over(
                &compiled,
                domain.clone(),
                REPRESENTATIVE_ZOOMS,
                &features,
                &format!("{expr} in {domain:?}"),
            );
        }
    }
}

fn rhs_flipped(op: &str, rhs: &J) -> J {
    json!([op, rhs, ["zoom"]])
}

#[test]
fn exhaustive_legacy_filters_including_null_id_type_and_large_lists_are_sound() {
    let mut features = Vec::new();
    for x in representative_values() {
        for id in [None, Some(Value::Null), Some(Value::Number(1.0)), Some(Value::from("id"))] {
            for geom in [GeometryType::Point, GeometryType::LineString, GeometryType::Polygon] {
                features.push((make_feature(&x, &None, id.clone(), geom), x.clone(), None));
            }
        }
    }

    let mut filters = vec![
        json!(["has", "x"]),
        json!(["!has", "x"]),
        json!(["has", "$id"]),
        json!(["!has", "$id"]),
        json!(["has", "$type"]),
        json!(["!has", "$type"]),
        json!(["in", "x"]),
        json!(["!in", "x"]),
        json!(["in", "x", null]),
        json!(["!in", "x", null]),
        json!(["in", "x", null, 0, 1, "a"]),
        json!(["!in", "x", null, 0, 1, "a"]),
        json!(["in", "$type", "Point", "Polygon"]),
        json!(["!in", "$type", "Point"]),
        json!(["in", "$id", 1, "id"]),
        json!(["!in", "$id", 1]),
    ];

    for op in ["==", "!=", "<", "<=", ">", ">="] {
        for lit in [json!(null), json!(false), json!(true), json!(0), json!(1), json!("1"), json!("a")] {
            filters.push(json!([op, "x", lit]));
            filters.push(json!(["none", [op, "x", lit]]));
            filters.push(json!([op, "$id", lit]));
        }
    }
    filters.push(json!(["==", "$type", "Point"]));
    filters.push(json!(["!=", "$type", "Point"]));
    filters.push(json!(["none", ["==", "$type", "Point"]]));

    // Exercise filter-in-large (>200 sorted uniform items) and MAX_VALUES (>256) widening.
    let mut large_in = vec![json!("in"), json!("x")];
    let mut large_not_in = vec![json!("!in"), json!("x")];
    for i in 0..270 {
        large_in.push(json!(i));
        large_not_in.push(json!(i));
    }
    filters.push(J::Array(large_in));
    filters.push(J::Array(large_not_in));

    for raw in &filters {
        let compiled = compile_filter(raw, None).unwrap();
        assert_sound_over(&compiled, 0.0..24.0, &[0.0, 8.0], &features, &raw.to_string());
    }
}

#[test]
fn in_match_case_let_assertions_and_visit_budget_are_sound() {
    let features = single_key_features();
    let state = state_with_special_values();

    let mut cases = vec![
        // `in` with literal and global-state arrays (including NaN, -0.0, null, nested array, empty)
        json!(["in", ["get", "x"], ["literal", []]]),
        json!(["!", ["in", ["get", "x"], ["literal", []]]]),
        json!(["in", ["get", "x"], ["literal", [null, 0, 1, "a", [1]]]]),
        json!(["!", ["in", ["get", "x"], ["literal", [null, 0, 1, "a", [1]]]]]),
        json!(["in", ["get", "x"], ["global-state", "arr_special"]]),
        json!(["!", ["in", ["get", "x"], ["global-state", "arr_special"]]]),
        // `match` with numeric (including 0) and string labels, positive & negated
        json!(["match", ["get", "x"], [0, 1], true, 2, false, true]),
        json!(["!", ["match", ["get", "x"], [0, 1], true, 2, false, true]]),
        json!(["match", ["get", "x"], ["a", "1"], [">", ["zoom"], 8], false]),
        json!(["!", ["match", ["get", "x"], ["a", "1"], [">", ["zoom"], 8], false]]),
        // `case` with runtime-erroring test branch, early-impossible pending, and negation
        json!(["case", ["<", ["get", "x"], 1], true, ["==", ["get", "x"], "a"], true, false]),
        json!(["!", ["case", ["<", ["get", "x"], 1], true, ["==", ["get", "x"], "a"], true, false]]),
        json!(["case", ["has", "x"], ["==", ["get", "x"], 1], ["!", ["has", "x"]], true, false]),
        json!(["!", ["case", ["has", "x"], ["==", ["get", "x"], 1], ["!", ["has", "x"]], true, false]]),
        // Multi-argument assertions with fallbacks must NOT be stripped as single-arg assertions
        json!(["==", ["number", ["get", "x"], 1], 1]),
        json!(["!", ["==", ["number", ["get", "x"], 1], 1]]),
        json!(["==", ["string", ["get", "x"], "a"], "a"]),
        json!(["!", ["==", ["string", ["get", "x"], "a"], "a"]]),
        // Direct global-state booleans (positive and negated)
        json!(["boolean", ["global-state", "true_v"]]),
        json!(["!", ["boolean", ["global-state", "true_v"]]]),
        json!(["boolean", ["global-state", "false_v"]]),
        json!(["!", ["boolean", ["global-state", "false_v"]]]),
        json!(["boolean", ["global-state", "str_v"]]),
        json!(["!", ["boolean", ["global-state", "str_v"]]]),
    ];

    // Deep `let` chain (> 64 steps, exceeding `operand`'s loop bound).
    let mut deep_let = json!(["==", ["var", "v0"], 1]);
    for i in (1..70).rev() {
        deep_let = json!(["let", format!("v{i}"), ["var", format!("v{}", i - 1)], deep_let]);
    }
    deep_let = json!(["let", "v0", ["get", "x"], deep_let]);
    cases.push(deep_let.clone());
    cases.push(json!(["!", deep_let]));

    // Exponentially-shared `let` DAG (2^13 = 8192 paths > MAX_VISITS = 4096) in `Analyzer`.
    let mut dag = json!(["var", "n13"]);
    for i in (0..14).rev() {
        let prev = if i == 0 {
            json!(["==", ["get", "x"], 1])
        } else {
            json!(["any", ["var", format!("n{}", i - 1)], ["var", format!("n{}", i - 1)]])
        };
        dag = json!(["let", format!("n{i}"), prev, dag]);
    }
    cases.push(dag.clone());
    cases.push(json!(["!", dag]));

    // Exceed MAX_VALUES (256) on `case` branches, `match` labels, and `all` exclusions.
    let mut big_case = vec![json!("case")];
    for i in 0..270 {
        big_case.push(json!(["==", ["get", "x"], i]));
        big_case.push(json!(i % 2 == 0));
    }
    big_case.push(json!(true));
    let big_case = J::Array(big_case);
    cases.push(big_case.clone());
    cases.push(json!(["!", big_case]));

    let mut big_match = vec![json!("match"), json!(["get", "x"])];
    for i in 0..270 {
        big_match.push(json!(i));
        big_match.push(json!(i % 2 == 0));
    }
    big_match.push(json!(true));
    let big_match = J::Array(big_match);
    cases.push(big_match.clone());
    cases.push(json!(["!", big_match]));

    let mut big_all_ne = vec![json!("all")];
    for i in 10..280 {
        big_all_ne.push(json!(["!=", ["get", "x"], i]));
    }
    cases.push(J::Array(big_all_ne));

    // Exceed MAX_RANGES (64) on zoom disjunctions and conjunctions.
    let mut big_zoom_any = vec![json!("any")];
    for i in 0..80 {
        big_zoom_any.push(json!(["==", ["zoom"], (i as f64) * 0.25]));
    }
    let big_zoom_any = J::Array(big_zoom_any);
    cases.push(big_zoom_any.clone());
    cases.push(json!(["!", big_zoom_any]));

    for raw in &cases {
        let compiled = compile_filter(raw, Some(&state)).unwrap();
        assert_sound_over(
            &compiled,
            0.0..24.0,
            &[0.0, 8.0_f64.next_down(), 8.0, 8.0_f64.next_up(), 12.0],
            &features,
            &raw.to_string(),
        );
    }
}

#[cfg(not(target_arch = "wasm32"))]
mod proptest_soundness {
    use super::*;
    use proptest::prelude::*;

    fn key_strat() -> impl Strategy<Value = &'static str> {
        prop_oneof![Just("x"), Just("y")]
    }

    fn num_lit_strat() -> impl Strategy<Value = f64> {
        prop_oneof![
            Just(-1.0),
            Just(-0.0),
            Just(0.0),
            Just(5e-324),
            Just(1.0_f64.next_down()),
            Just(1.0),
            Just(1.0_f64.next_up()),
            Just(4.0),
            Just(8.0),
            Just(12.0),
            Just(f64::MAX),
        ]
    }

    fn scalar_json_strat() -> impl Strategy<Value = J> {
        prop_oneof![
            Just(json!(null)),
            Just(json!(false)),
            Just(json!(true)),
            num_lit_strat().prop_map(|n| json!(n)),
            Just(json!("a")),
            Just(json!("1")),
            Just(json!("")),
            Just(json!(["global-state", "nan"])),
            Just(json!(["global-state", "pos_inf"])),
            Just(json!(["global-state", "neg_inf"])),
            Just(json!(["global-state", "neg_zero"])),
            Just(json!(["global-state", "one"])),
            Just(json!(["global-state", "null_v"])),
            Just(json!(["global-state", "str_v"])),
        ]
    }

    fn cmp_op_strat() -> impl Strategy<Value = &'static str> {
        prop_oneof![Just("=="), Just("!="), Just("<"), Just("<="), Just(">"), Just(">=")]
    }

    fn get_or_asserted(k: &'static str, wrap: u8) -> J {
        match wrap {
            0 => json!(["get", k]),
            1 => json!(["number", ["get", k]]),
            2 => json!(["string", ["get", k]]),
            3 => json!(["number", ["get", k], 1.0]),
            _ => json!(["let", "t", ["get", k], ["var", "t"]]),
        }
    }

    fn arb_expr_filter() -> impl Strategy<Value = J> {
        let leaf = prop_oneof![
            Just(json!(true)),
            Just(json!(false)),
            Just(json!(["boolean", ["global-state", "true_v"]])),
            Just(json!(["boolean", ["global-state", "false_v"]])),
            key_strat().prop_map(|k| json!(["has", k])),
            (cmp_op_strat(), key_strat(), 0u8..5, scalar_json_strat(), any::<bool>()).prop_map(
                |(op, k, wrap, lit, flip)| {
                    let operand = get_or_asserted(k, wrap);
                    if flip { json!([op, lit, operand]) } else { json!([op, operand, lit]) }
                }
            ),
            (cmp_op_strat(), num_lit_strat(), any::<bool>())
                .prop_map(|(op, n, flip)| { if flip { json!([op, n, ["zoom"]]) } else { json!([op, ["zoom"], n]) } }),
            (
                key_strat(),
                prop::collection::vec(
                    prop_oneof![
                        Just(json!(null)),
                        Just(json!(0.0)),
                        Just(json!(1.0)),
                        Just(json!("a")),
                        Just(json!("1")),
                        Just(json!(true))
                    ],
                    0..5
                )
            )
                .prop_map(|(k, items)| json!(["in", ["get", k], ["literal", items]])),
            key_strat().prop_map(|k| json!(["in", ["get", k], ["global-state", "arr_special"]])),
            // Unknown subtrees that must remain conservatively unconstrained.
            Just(json!(["==", ["geometry-type"], "Point"])),
            Just(json!(["==", ["feature-state", "hover"], true])),
            Just(json!(["==", ["get", "x"], "a", ["collator", {}]])),
        ];

        leaf.prop_recursive(4, 24, 4, |inner| {
            prop_oneof![
                inner.clone().prop_map(|a| json!(["!", a])),
                prop::collection::vec(inner.clone(), 1..4).prop_map(|mut xs| {
                    let mut out = vec![json!("all")];
                    out.append(&mut xs);
                    J::Array(out)
                }),
                prop::collection::vec(inner.clone(), 1..4).prop_map(|mut xs| {
                    let mut out = vec![json!("any")];
                    out.append(&mut xs);
                    J::Array(out)
                }),
                (inner.clone(), inner.clone(), inner.clone()).prop_map(|(t, a, b)| json!(["case", t, a, b])),
                (key_strat(), inner.clone(), inner.clone(), inner.clone()).prop_map(|(k, a, b, o)| json!([
                    "match",
                    ["get", k],
                    [0, 1],
                    a,
                    2,
                    b,
                    o
                ])),
                (key_strat(), inner.clone(), inner.clone()).prop_map(|(k, a, o)| json!([
                    "match",
                    ["get", k],
                    ["a", "1"],
                    a,
                    o
                ])),
                (inner.clone(), inner.clone(), inner.clone()).prop_map(|(a, b, c)| json!([
                    "step",
                    ["zoom"],
                    a,
                    4,
                    b,
                    12,
                    c
                ])),
                (inner.clone(), inner.clone()).prop_map(|(v, body)| json!([
                    "let",
                    "b",
                    v,
                    ["all", ["var", "b"], body]
                ])),
            ]
        })
    }

    fn arb_legacy_filter() -> impl Strategy<Value = J> {
        let legacy_lit = prop_oneof![
            Just(json!(null)),
            Just(json!(false)),
            Just(json!(true)),
            Just(json!(0.0)),
            Just(json!(1.0)),
            Just(json!("a")),
            Just(json!("1")),
        ];
        let leaf = prop_oneof![
            key_strat().prop_map(|k| json!(["has", k])),
            key_strat().prop_map(|k| json!(["!has", k])),
            (cmp_op_strat(), key_strat(), legacy_lit.clone()).prop_map(|(op, k, lit)| json!([op, k, lit])),
            (key_strat(), prop::collection::vec(legacy_lit, 0..4), any::<bool>()).prop_map(|(k, mut items, neg)| {
                let mut out = vec![json!(if neg { "!in" } else { "in" }), json!(k)];
                out.append(&mut items);
                J::Array(out)
            }),
            Just(json!(["==", "$type", "Point"])),
            Just(json!(["!=", "$id", 1])),
        ];

        leaf.prop_recursive(3, 16, 4, |inner| {
            prop_oneof![
                prop::collection::vec(inner.clone(), 0..4).prop_map(|mut xs| {
                    let mut out = vec![json!("all")];
                    out.append(&mut xs);
                    J::Array(out)
                }),
                prop::collection::vec(inner.clone(), 0..4).prop_map(|mut xs| {
                    let mut out = vec![json!("any")];
                    out.append(&mut xs);
                    J::Array(out)
                }),
                prop::collection::vec(inner, 0..4).prop_map(|mut xs| {
                    let mut out = vec![json!("none")];
                    out.append(&mut xs);
                    J::Array(out)
                }),
            ]
        })
    }

    fn arb_domain() -> impl Strategy<Value = Range<f64>> {
        prop_oneof![
            Just(0.0..24.0),
            Just(-2.0..12.0),
            Just(4.0..12.0),
            Just(8.0..8.0_f64.next_up()),
            Just(8.0..8.0),
            Just(0.0..f64::INFINITY),
        ]
    }

    fn two_key_features() -> Vec<(Feature, Option<Value>, Option<Value>)> {
        let vals = compact_values();
        let mut out = Vec::with_capacity(vals.len() * 4);
        let y_vals =
            [None, Some(Value::Null), Some(Value::Number(0.0)), Some(Value::Number(1.0)), Some(Value::from("a"))];
        for x in &vals {
            for y in &y_vals {
                out.push((make_feature(x, y, Some(Value::Number(1.0)), GeometryType::Point), x.clone(), y.clone()));
            }
        }
        out
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(512))]

        #[test]
        fn generated_expression_filters_are_sound(raw in arb_expr_filter(), domain in arb_domain()) {
            let state = state_with_special_values();
            let Ok(compiled) = compile_filter(&raw, Some(&state)) else { return Ok(()) };
            let features = two_key_features();
            let zooms = [-1.0, -0.0, 0.0, 5e-324, 4.0_f64.next_down(), 4.0, 4.0_f64.next_up(), 8.0_f64.next_down(), 8.0, 8.0_f64.next_up(), 12.0, 23.0, f64::MAX];
            assert_sound_over(&compiled, domain, &zooms, &features, &raw.to_string());
        }

        #[test]
        fn generated_legacy_filters_are_sound(raw in arb_legacy_filter(), domain in arb_domain()) {
            let Ok(compiled) = compile_filter(&raw, None) else { return Ok(()) };
            let features = two_key_features();
            let zooms = [0.0, 8.0, 12.0];
            assert_sound_over(&compiled, domain, &zooms, &features, &raw.to_string());
        }

        #[test]
        fn style_layer_constraints_and_filtered_property_keys_are_sound(
            f1 in arb_expr_filter(),
            f2 in arb_legacy_filter(),
            min1 in 0u8..16,
            span1 in 1u8..12,
            min2 in 0u8..16,
            span2 in 1u8..12,
            domain in arb_domain(),
        ) {
            let max1 = (min1 + span1).min(24);
            let max2 = (min2 + span2).min(24);
            let doc = Style::parse_lenient(json!({
                "version": 8,
                "sources": { "v": { "type": "vector" } },
                "layers": [
                    {
                        "id": "l1",
                        "type": "line",
                        "source": "v",
                        "source-layer": "roads",
                        "minzoom": min1,
                        "maxzoom": max1,
                        "filter": f1,
                        "paint": { "line-width": ["coalesce", ["number", ["get", "w1"], 1], 1] }
                    },
                    {
                        "id": "l2",
                        "type": "line",
                        "source": "v",
                        "source-layer": "roads",
                        "minzoom": min2,
                        "maxzoom": max2,
                        "filter": f2,
                        "paint": { "line-width": ["coalesce", ["number", ["get", "w2"], 1], 1] }
                    }
                ]
            }));
            let keys = doc.filtered_property_keys("v", Some("roads"), domain.clone(), None);
            let features = two_key_features();
            let zooms = [0.0, 4.0, 8.0_f64.next_down(), 8.0, 8.0_f64.next_up(), 12.0, 16.0, 23.0];

            for (idx, paint_key) in [(0usize, "w1"), (1usize, "w2")] {
                let layer = &doc.layers()[idx];
                let lc = layer.filter_constraints(domain.clone());
                assert_structural_invariants(&lc, &domain, layer.id());
                let Some(filter) = layer.filter() else { continue };
                let min_z = layer.min_zoom();
                let max_z = layer.max_zoom();
                for (feature, _, _) in &features {
                    let mut ctx = EvalContext::default().with_feature(feature);
                    for &z in &zooms {
                        if !domain.contains(&z) || z < min_z || z >= max_z {
                            continue;
                        }
                        ctx.set_zoom(z);
                        if filter.evaluate(&ctx).is_truthy() {
                            prop_assert!(
                                lc.may_match(z, &feature.properties),
                                "layer {} rejected matching feature at z={z}",
                                layer.id()
                            );
                            if let PropertyKeys::Known(ref known) = keys {
                                prop_assert!(
                                    known.contains(paint_key),
                                    "filtered_property_keys dropped paint key {paint_key:?} for matching layer {} at z={z}",
                                    layer.id()
                                );
                            }
                        }
                    }
                }
            }
        }
    }
}
