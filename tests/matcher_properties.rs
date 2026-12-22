//! A scan must observe the same logical features across different encodings and dictionaries.
#![cfg(feature = "internal-testing")]
use ml_style_vm::{
    Environment, EvalContext, Feature, GeometryType, Properties, TagTable, Value, internal_testing::Matcher,
    style::CompiledLayers,
};
use proptest::prelude::*;
use serde_json::{Value as J, json};
use std::sync::Arc;

fn scalar() -> impl Strategy<Value = J> {
    prop_oneof![
        Just(J::Null),
        any::<bool>().prop_map(J::Bool),
        (-1..3i32).prop_map(J::from),
        Just(json!(-0.0)),
        Just(json!("0")),
        Just(json!("road"))
    ]
}

fn rule() -> impl Strategy<Value = J> {
    prop_oneof![
        Just(J::Null), // no filter
        Just(json!(["has", "x"])),
        scalar().prop_map(|v| json!(["==", ["get", "x"], v])),
        scalar().prop_map(|v| json!(["!=", "x", v])),
        scalar().prop_map(|v| json!(["all", ["has", "x"], ["==", ["get", "y"], v]])),
        Just(json!(["in", ["get", "x"], ["literal", ["0", "road"]]])),
        Just(json!(["==", ["geometry-type"], "Point"])),
        Just(json!(["step", ["zoom"], ["has", "x"], 8, ["has", "y"]])),
    ]
}

type Row = (Properties, GeometryType);

// Assign the same tag numbers to different values on the second pass.
fn tagged(rows: &[Row], reverse: bool) -> Vec<Row> {
    let mut values = Vec::new();
    let mut tags = Vec::new();
    let mut ranges = Vec::new();
    for (props, _) in rows {
        let start = tags.len() as u32;
        for (key, name) in ["x", "y"].iter().enumerate() {
            if let Some(v) = props.get(name) {
                tags.extend([key as u32, values.len() as u32]);
                values.push(v.to_value());
            }
        }
        ranges.push(start..tags.len() as u32);
    }
    if reverse {
        values.reverse();
        for id in tags.iter_mut().skip(1).step_by(2) {
            *id = values.len() as u32 - 1 - *id;
        }
    }
    let table = Arc::new(TagTable::new(vec!["x".into(), "y".into()], values, tags));
    rows.iter().zip(ranges).map(|((_, kind), range)| (Properties::tags(table.clone(), range), *kind)).collect()
}

// Keep Node and the upstream package optional for Rust-only test runs.
fn reference(input: J) -> Option<Vec<Vec<Vec<bool>>>> {
    let package = std::env::var_os("ML_STYLE_SPEC")?;
    let output = std::process::Command::new("node")
        .arg("scripts/matcher-oracle.mjs")
        .arg(package)
        .arg(input.to_string())
        .output()
        .unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    Some(serde_json::from_slice(&output.stdout).unwrap())
}

proptest! {
    #[test]
    fn matches_survive_dictionary_and_zoom_changes(
        rules in prop::collection::vec(rule(),1..13),
        inputs in prop::collection::vec((prop::option::of(scalar()),prop::option::of(scalar()),any::<bool>()),1..13),
        count in prop::sample::select(vec![0usize,1,31,32,33,63,64,65,128]),
        split in 0..=128usize,
    ) {
        check(&rules, &inputs, count, split)?;
    }
}

type Input = (Option<J>, Option<J>, bool);

fn check(rules: &[J], inputs: &[Input], count: usize, split: usize) -> Result<(), TestCaseError> {
    let specs: Vec<_> = rules
        .iter()
        .enumerate()
        .map(|(i, r)| {
            let mut layer = json!({"id":i.to_string(),"type":"circle","source":"s"});
            if !r.is_null() {
                layer["filter"] = r.clone();
            }
            layer
        })
        .collect();
    let (layers, issues) = CompiledLayers::compile(&json!({"layers":specs}));
    prop_assert!(issues.is_empty(), "{:?}", issues);
    let matcher = Matcher::new(&layers).unwrap();
    let features: Vec<_> = inputs
        .iter()
        .map(|(x, y, point)| {
            let mut props = json!({});
            if let Some(x) = x {
                props["x"] = x.clone();
            }
            if let Some(y) = y {
                props["y"] = y.clone();
            }
            json!({"properties":props,"type":if *point {1} else {3}})
        })
        .collect();
    let zooms = [7., 8., 7.];
    let upstream = reference(json!({"features":features,"rules":rules,"zooms":zooms}));
    let objects: Vec<Row> = features
        .iter()
        .map(|f| {
            let Value::Object(obj) = Value::from_json(&f["properties"]) else { unreachable!() };
            (Properties::Object(obj), GeometryType::from_mvt(f["type"].as_u64().unwrap() as u32).unwrap())
        })
        .collect();
    let a = tagged(&objects, false);
    let b = tagged(&objects, true);
    let repeat = |rows: &[Row]| rows.iter().cycle().take(count).cloned().collect::<Vec<_>>();
    let mut mixed = repeat(&a);
    for (i, row) in mixed.iter_mut().enumerate().skip(split % (count + 1)) {
        *row = b[i % b.len()].clone();
    }
    let batches = [repeat(&a), repeat(&objects), mixed, repeat(&b), repeat(&a)];
    for (step, z) in zooms.into_iter().enumerate() {
        let env = Environment::at_zoom(17.).with_filter_zoom(z);
        let mut scan = matcher.scan(&env);
        let masks: Vec<Vec<_>> = layers
            .iter()
            .map(|layer| {
                objects
                    .iter()
                    .map(|(p, kind)| {
                        let f = Feature::new(p.clone()).with_geometry_type(*kind);
                        let ctx = EvalContext::at_zoom(z).with_feature(&f);
                        layer.filter().is_none_or(|filter| {
                            #[cfg(feature = "internal-testing")]
                            {
                                matches!(filter.evaluate_tree(&ctx), Ok(Value::Bool(true)))
                            }
                            #[cfg(not(feature = "internal-testing"))]
                            {
                                filter.evaluate(&ctx).is_truthy()
                            }
                        })
                    })
                    .collect()
            })
            .collect();
        // Required equalities can only reject a mismatch. An exact one
        // must also suffice on its own, across dictionary encodings.
        for (layer, mask) in layers.iter().zip(&masks) {
            let Some(filter) = layer.filter() else { continue };
            let bounds = filter.filter_constraints(z..z.next_up());
            let equality = filter.filter_equality();
            for rows in [&objects, &a, &b] {
                for ((props, _), &hit) in rows.iter().zip(mask) {
                    prop_assert!(!hit || bounds.may_match(z, props));
                    if let Some(eq) = equality {
                        let value = props.get(eq.key).map_or(Value::Null, |v| v.to_value());
                        let equal = value.strict_eq(eq.value);
                        prop_assert!(!hit || equal);
                        prop_assert!(!eq.exact || equal == hit);
                    }
                }
            }
        }
        if let Some(rows) = &upstream {
            prop_assert_eq!(&masks, &rows[step], "zoom {}", z);
        }
        let expected: Vec<Vec<_>> =
            masks.iter().map(|mask| (0..count).filter(|i| mask[i % mask.len()]).collect()).collect();
        let union: Vec<_> = (0..count).filter(|i| expected.iter().any(|v| v.contains(i))).collect();
        for (pass, batch) in batches.iter().enumerate() {
            let hits = scan.evaluate_many(batch, |(p, k)| (p, *k));
            for (slot, want) in expected.iter().enumerate() {
                prop_assert_eq!(hits.features(slot), want, "zoom {}, pass {}, slot {}", z, pass, slot);
            }
            prop_assert_eq!(hits.union(), &union[..]);
        }
    }
    Ok(())
}
