//! Matcher internals behind `FilterGroup`. Public grouped behavior is in `filter_groups.rs`.
#![cfg(feature = "internal-testing")]
use ml_style_vm::{
    Environment, EvalContext, Feature, GeometryType, Properties, Value, internal_testing::Matcher, style::Style,
};
use serde_json::json;

#[test]
fn tagged_classes_follow_scalar_lookup_and_stop_at_dictionary_changes() {
    use ml_style_vm::{TagTable, style::CompiledLayers};
    use std::sync::Arc;

    let (layers, issues) = CompiledLayers::compile(&json!({"layers":[
        {"id":"exact","type":"circle","source":"s","filter":["==",["get","k"],"b"]},
        {"id":"null","type":"circle","source":"s","filter":["==",["get","k"],null]},
        {"id":"legacy-null","type":"circle","source":"s","filter":["==","k",null]},
        {"id":"present","type":"circle","source":"s","filter":["has","k"]},
        {"id":"in","type":"circle","source":"s","filter":["in",["get","k"],["literal",["a","b"]]]},
        {"id":"a","type":"circle","source":"s","filter":["all",["has","k"],["==",["get","k"],"a"]]}
    ]}));
    assert!(issues.is_empty());
    let matcher = Matcher::new(&layers).unwrap();
    let table = |v: &str| {
        Arc::new(TagTable::new(
            vec!["k".into(), "k".into()],
            vec![Value::from(v), Value::Null, Value::from("b")],
            vec![1, 0, 0, 2, 0, 999, 999, 0, 1, 1],
        ))
    };
    let (a, b) = (table("a"), table("z"));
    let mut scan = matcher.scan(&Environment::default());
    for n in [31, 32, 33, 2048] {
        for split in [n, n / 2, 0] {
            let data: Vec<_> = (0..n)
                .map(|i| {
                    let dict = if i < split { &a } else { &b };
                    let ranges = [0..2, 0..8, 6..10, 0..11, 4..8, 0..7];
                    Properties::tags(dict.clone(), ranges[i % ranges.len()].clone())
                })
                .collect();
            let hits = scan.evaluate_many(&data, |p| (p, GeometryType::Point));
            for (slot, layer) in layers.iter().enumerate() {
                let filter = layer.filter().unwrap();
                let expected: Vec<_> = data
                    .iter()
                    .enumerate()
                    .filter_map(|(i, p)| {
                        let f = Feature::new(p.clone()).with_geometry_type(GeometryType::Point);
                        filter.evaluate(&EvalContext::new(&f)).is_truthy().then_some(i)
                    })
                    .collect();
                assert_eq!(hits.features(slot), expected);
            }
        }
    }
}

#[test]
fn two_key_tag_hits_resume_at_dictionary_and_object_boundaries() {
    use ml_style_vm::TagTable;
    use std::sync::Arc;

    let style = Style::parse(json!({"version":8,"sources":{"s":{"type":"geojson","data":"x"}},
        "layers":[{"id":"a","type":"circle","source":"s","filter":["all",["has","class"],["has","rank"]]}]
    }))
    .unwrap();
    let matcher = Matcher::new(style.layers().iter()).unwrap();
    let mut input = Vec::new();
    for name in ["rank", "other"] {
        let table =
            Arc::new(TagTable::new(vec!["class".into(), name.into()], vec![Value::Number(1.)], vec![0, 0, 1, 0]));
        input.extend((0..64).map(|i| Properties::tags(table.clone(), 0..if i % 2 == 0 { 4 } else { 2 })));
    }
    input.push(Properties::default());
    input.push(input[0].clone());
    let env = Environment::at_zoom(14.);
    let mut scan = matcher.scan(&env);
    for _ in 0..2 {
        let hits = scan.evaluate_many(&input, |p| (p, GeometryType::Point));
        assert_eq!(hits.features(0), (0..64).step_by(2).chain([129]).collect::<Vec<_>>());
    }
}

#[test]
fn owned_matches_follow_scalar_rules() {
    let filters = [
        json!(["==", ["get", "k"], 0]),
        json!(["==", ["get", "k"], 0]),
        json!(["==", ["get", "k"], "0"]),
        json!(["==", ["get", "k"], false]),
        json!(["==", ["get", "k"], null]),
        json!(["all", ["has", "k"], ["==", ["get", "x"], "a"]]),
    ];
    let layers: Vec<_> = filters
        .into_iter()
        .enumerate()
        .map(|(i, f)| json!({"id":format!("l{i}"),"type":"circle","source":"s","filter":f}))
        .collect();
    let doc =
        Style::parse(json!({"version":8,"sources":{"s":{"type":"geojson","data":"points.json"}},"layers":layers}))
            .unwrap();
    let m = Matcher::new(doc.layers()).unwrap();
    let mut expected = vec![vec![]; doc.layers().len()];
    let matches = {
        let rows: Vec<_> = [
            json!({"k":0,"x":"a"}),
            json!({"k":-0.0}),
            json!({"k":"0"}),
            json!({"k":false}),
            json!({"k":null,"x":"a"}),
            json!({}),
        ]
        .iter()
        .map(|v| match Value::from_json(v) {
            Value::Object(o) => Properties::Object(o),
            _ => panic!(),
        })
        .collect();
        for (i, p) in rows.iter().enumerate() {
            let f = Feature::new(p.clone()).with_geometry_type(GeometryType::Point);
            for (s, l) in doc.layers().iter().enumerate() {
                if l.filter().unwrap().evaluate(&EvalContext::at_zoom(14.).with_feature(&f)).is_truthy() {
                    expected[s].push(i)
                }
            }
        }
        m.scan(&Environment::at_zoom(14.)).evaluate_many(&rows, |p| (p, GeometryType::Point))
    };
    drop(m);
    for (s, v) in expected.iter().enumerate() {
        assert_eq!(matches.features(s), v, "{s}");
    }
    assert_eq!(matches.union(), vec![0, 1, 2, 3, 4, 5]);
}

#[test]
fn repeated_and_unique_classes() {
    let layers:Vec<_>=(0..40).map(|n|json!({"id":format!("l{n}"),"type":"circle","source":"s","filter":["all",["==",["get","k"],n],["has","v"]]})).collect();
    let doc =
        Style::parse(json!({"version":8,"sources":{"s":{"type":"geojson","data":"points.json"}},"layers":layers}))
            .unwrap();
    let m = Matcher::new(doc.layers()).unwrap();
    for modulus in [4, 40, 65, 200] {
        let rows: Vec<_> = (0..200)
            .map(|i| {
                let obj = if i % 5 == 0 { json!({"k":i%modulus}) } else { json!({"k":i%modulus,"v":null}) };
                match Value::from_json(&obj) {
                    Value::Object(o) => Properties::Object(o),
                    _ => panic!(),
                }
            })
            .collect();
        let matches = m.scan(&Environment::at_zoom(14.)).evaluate_many(&rows, |p| (p, GeometryType::Point));
        for n in 0..40 {
            assert_eq!(matches.features(n), (0..200).filter(|i| i % modulus == n && i % 5 != 0).collect::<Vec<_>>());
        }
    }
}

#[test]
fn unfiltered_layers_empty_input_and_unsupported_filters() {
    use ml_style_vm::style::CompiledLayers;
    let layers = CompiledLayers::compile(&json!({"layers":[
        {"id":"some","type":"circle","filter":["has","x"]},
        {"id":"all","type":"circle"},
        {"id":"ids","type":"circle","filter":["==",["id"],3]}
    ]}))
    .0;
    let err = Matcher::new(&layers).err().unwrap();
    assert_eq!(err.layer, 2);
    assert!(err.dependencies.contains(ml_style_vm::analysis::Dependencies::FEATURE_ID));
    let plan = Matcher::new(&layers[..2]).unwrap();
    let mut scan = plan.scan(&Environment::at_zoom(0.));
    let rows = [Feature::default(), Feature::default()];
    for n in [0, 2, 1] {
        let result = scan.evaluate_many(&rows[..n], |f| (&f.properties, GeometryType::Point));
        assert!(result.features(0).is_empty());
        assert_eq!(result.features(1), (0..n).collect::<Vec<_>>());
        assert_eq!(result.union(), result.features(1));
    }
    let empty = Matcher::new([])
        .unwrap()
        .scan(&Environment::default())
        .evaluate_many(&rows, |f| (&f.properties, GeometryType::Point));
    assert!(empty.union().is_empty());
}

#[test]
fn classification_preserves_signed_zero_type_and_presence() {
    let filters =
        [json!(["has", "k"]), json!(["==", ["geometry-type"], "Point"]), json!(["<", ["/", 1, ["get", "k"]], 0])];
    let layers: Vec<_> = filters
        .into_iter()
        .enumerate()
        .map(|(i, f)| json!({"id":format!("l{i}"),"type":"circle","source":"s","filter":f}))
        .collect();
    let doc =
        Style::parse(json!({"version":8,"sources":{"s":{"type":"geojson","data":"points.json"}},"layers":layers}))
            .unwrap();
    let plan = Matcher::new(doc.layers()).unwrap();
    let mut rows = Vec::new();
    for v in [json!({"k":0.}), json!({"k":-0.0}), json!({}), json!({"k":null}), json!({"k":0.})] {
        let Value::Object(o) = Value::from_json(&v) else { unreachable!() };
        for ty in [GeometryType::Point, GeometryType::Polygon] {
            rows.push((Properties::Object(o.clone()), ty));
        }
    }
    let result = plan.scan(&Environment::at_zoom(3.)).evaluate_many(&rows, |(p, k)| (p, *k));
    assert_eq!(result.features(0), [0, 1, 2, 3, 6, 7, 8, 9]);
    assert_eq!(result.features(1), [0, 2, 4, 6, 8]);
    assert_eq!(result.features(2), [2, 3]);
}

#[test]
fn concurrent_scans_keep_dictionaries_and_filter_zooms_separate() {
    use ml_style_vm::TagTable;
    use std::sync::{Arc, Barrier};
    let layers:Vec<_>=(0..12).map(|i|json!({"id":format!("l{i}"),"type":"circle","source":"s","filter":["all",["has","k"],["<",["get","k"],i],["step",["zoom"],false,10,true,12,false]]})).collect();
    let doc =
        Style::parse(json!({"version":8,"sources":{"s":{"type":"geojson","data":"points.json"}},"layers":layers}))
            .unwrap();
    let plan = Matcher::new(doc.layers()).unwrap();
    let barrier = Barrier::new(4);
    std::thread::scope(|scope| {
        for w in 0..4 {
            let (plan, barrier) = (&plan, &barrier);
            scope.spawn(move || {
                let data: Vec<_> = (0..2)
                    .map(|j| {
                        let table = Arc::new(TagTable::new(
                            vec!["k".into()],
                            (0..4).map(|k| Value::Number((j * 6 + k) as f64)).collect(),
                            (0..64).flat_map(|i| [0, i % 4]).collect(),
                        ));
                        (0..64).map(|i| Properties::tags(table.clone(), i * 2..i * 2 + 2)).collect::<Vec<_>>()
                    })
                    .collect();
                barrier.wait();
                for i in 0..100 {
                    let j = (i + w) % 2;
                    let z = [9., 10., 11., 12., 14.][(i + w) % 5];
                    let env = Environment::at_zoom(14.5).with_filter_zoom(z);
                    let m = plan.scan(&env).evaluate_many(&data[j], |p| (p, GeometryType::Point));
                    for l in 0..12 {
                        let expected = (0..64).filter(|i| (10.0..12.0).contains(&z) && i % 4 + j * 6 < l);
                        assert!(m.features(l).iter().copied().eq(expected));
                    }
                }
            });
        }
    });
}

#[test]
fn mixed_storage_and_non_scalar_values_fall_back_without_losing_order() {
    use ml_style_vm::{TagTable, style::CompiledLayers};
    let layers = CompiledLayers::compile(&json!({"layers":[
        {"id":"has","type":"circle","filter":["has","k"]},
        {"id":"eq","type":"circle","filter":["==","k","a"]},
        {"id":"both","type":"circle","filter":["all",["==",["get","k"],"a"],["has","v"]]}
    ]}))
    .0;
    let plan = Matcher::new(&layers).unwrap();
    let table = std::sync::Arc::new(TagTable::new(vec!["k".into()], vec![Value::from("a")], vec![0, 0]));
    let object = |v| {
        let Value::Object(o) = Value::from_json(&v) else { unreachable!() };
        Properties::Object(o)
    };
    let rows =
        [object(json!({"k":"a","v":true})), Properties::tags(table, 0..2), object(json!({"k":[1]})), object(json!({}))];
    let mut scan = plan.scan(&Environment::default());
    for input in [&rows[..], &rows[2..]] {
        let matches = scan.evaluate_many(input, |p| (p, GeometryType::Point));
        for (i, l) in layers.iter().enumerate() {
            let expected = input.iter().enumerate().filter_map(|(n, p)| {
                let f = Feature::new(p.clone()).with_geometry_type(GeometryType::Point);
                l.filter().unwrap().evaluate(&EvalContext::at_zoom(0.).with_feature(&f)).is_truthy().then_some(n)
            });
            assert!(matches.features(i).iter().copied().eq(expected));
        }
    }
}

#[test]
fn classification_fallback_preserves_late_matches_and_input_order() {
    use ml_style_vm::{TagTable, style::CompiledLayers};
    use std::sync::Arc;

    let (layers, issues) = CompiledLayers::compile(&json!({"layers":[
        {"id":"exact","type":"circle","source":"s","filter":["==",["get","k"],0]},
        {"id":"multiple","type":"circle","source":"s","filter":["in",["get","k"],["literal",[0,1]]]}
    ]}));
    assert!(issues.is_empty());
    let matcher = Matcher::new(&layers).unwrap();
    let mut scan = matcher.scan(&Environment::default());
    // Cross both dictionary limits and the 75% unique cutoff in the first 32 rows.
    for (keys, values, distinct) in [(1, 8192, 24), (1, 8193, 24), (8193, 32, 24), (1, 32, 25), (1, 32, 24)] {
        let ids: Vec<u32> = (0..32).map(|i| i % distinct).chain([1, 0, 1, 0]).collect();
        let mut names = vec!["unused".into(); keys];
        names[keys - 1] = "k".into();
        let table = Arc::new(TagTable::new(
            names,
            (0..values).map(|n| Value::Number(n as f64)).collect(),
            ids.iter().flat_map(|&id| [keys as u32 - 1, id]).collect(),
        ));
        let data: Vec<_> = (0..ids.len() as u32).map(|i| Properties::tags(table.clone(), 2 * i..2 * i + 2)).collect();
        let hits = scan.evaluate_many(&data, |p| (p, GeometryType::Point));
        for slot in 0..2 {
            let expected: Vec<_> =
                ids.iter().enumerate().filter_map(|(i, &id)| (id <= slot as u32).then_some(i)).collect();
            assert_eq!(hits.features(slot), expected, "{keys} keys, {values} values, {distinct} distinct");
        }
    }
}

#[test]
fn tag_dispatch_matches_scalar_across_dictionary_and_storage_changes() {
    use ml_style_vm::TagTable;
    use std::sync::Arc;

    let filters = [
        json!(["==", ["get", "k"], 0]),
        json!(["==", ["get", "k"], "0"]),
        json!(["==", ["get", "k"], null]),
        json!(["==", ["get", "other"], true]),
        json!(["==", ["get", "other"], null]),
        json!(["==", ["get", "missing"], 1]),
    ];
    let layers: Vec<_> = filters
        .into_iter()
        .enumerate()
        .map(|(i, f)| json!({"id":format!("l{i}"), "type":"circle", "source":"s", "filter":f}))
        .collect();
    let style =
        Style::parse(json!({"version":8,"sources":{"s":{"type":"geojson","data":"points.json"}},"layers":layers}))
            .unwrap();
    let table = Arc::new(TagTable::new(
        vec!["k".into(), "other".into(), "k".into()],
        vec![Value::Number(-0.), Value::from("0"), Value::Bool(true), Value::Null],
        vec![0, 0, 1, 2, 2, 1, 0, 99, 99, 0, 0, 3, 0, 0, 1, 0],
    ));
    let other = Arc::new(TagTable::new(vec!["other".into()], vec![Value::Bool(true)], vec![0, 0]));
    for n in [8, 15, 16, 32, 65] {
        let prefix: Vec<_> = (0..n)
            .map(|i| {
                Properties::tags(
                    table.clone(),
                    match i % 6 {
                        0 => 0..10,
                        1 => 0..2,
                        2 => 10..12,
                        3 => 0..0,
                        4 => 12..16, // same value index under both keys
                        _ => 20..22,
                    },
                )
            })
            .collect();
        for next in [Properties::tags(other.clone(), 0..2), Properties::default()] {
            let mut rows = prefix.clone();
            rows.push(next);
            rows.extend_from_slice(&prefix);
            for width in [3, 5, 6] {
                let layers = &style.layers()[..width];
                let m = Matcher::new(layers).unwrap();
                let actual = m.scan(&Environment::at_zoom(14.)).evaluate_many(&rows, |p| (p, GeometryType::Point));
                for (slot, layer) in layers.iter().enumerate() {
                    let expected: Vec<_> = rows
                        .iter()
                        .enumerate()
                        .filter_map(|(i, p)| {
                            let f = Feature::new(p.clone());
                            layer
                                .filter()
                                .unwrap()
                                .evaluate(&EvalContext::at_zoom(14.).with_feature(&f))
                                .is_truthy()
                                .then_some(i)
                        })
                        .collect();
                    assert_eq!(actual.features(slot), expected);
                }
            }
        }
    }
}

#[test]
fn borrowed_matches_keep_indices_across_filter_matrix_chunks() {
    use ml_style_vm::{TagTable, style::CompiledLayers};
    use std::sync::Arc;

    let (layers, errors) = CompiledLayers::compile(&json!({"layers":[
        {"id":"points","type":"circle","source":"s",
         "filter":["all",["==",["geometry-type"],"Point"],["has","key"]]}
    ]}));
    assert!(errors.is_empty(), "{errors:?}");
    let table = Arc::new(TagTable::new(vec!["key".into()], vec![Value::Null], vec![0, 0]));
    let props = Properties::tags(table, 0..2);
    // With one filter the 32 KiB matrix holds exactly 32,768 rows.
    let boundary = 32 * 1024;
    let mut input = vec![(&props, GeometryType::LineString); boundary + 5];
    let expected = [0, boundary - 1, boundary, boundary + 4];
    for i in expected {
        input[i].1 = GeometryType::Point;
    }
    let matcher = Matcher::new(&layers).unwrap();
    let hits = matcher.scan(&Environment::default()).evaluate_many(&input, |&(props, kind)| (props, kind));
    assert_eq!(hits.features(0), expected);
}

#[test]
fn borrowed_inputs_preserve_presence_geometry_and_suffix_indices() {
    use ml_style_vm::TagTable;
    use std::sync::Arc;

    let mut filters = vec![json!(["has", "key"]), json!(["all", ["has", "key"], ["==", ["get", "key"], null]])];
    for i in 0..8 {
        filters.push(json!(["all", ["==", ["geometry-type"], "Point"], ["==", ["get", "key"], i]]));
    }
    let layers: Vec<_> = filters
        .into_iter()
        .enumerate()
        .map(|(i, f)| json!({"id":format!("l{i}"),"type":"circle","source":"s","filter":f}))
        .collect();
    let style =
        Style::parse(json!({"version":8,"sources":{"s":{"type":"geojson","data":"x"}},"layers":layers})).unwrap();
    let rows = |value: f64| {
        let table = Arc::new(TagTable::new(
            vec!["key".into()],
            vec![Value::Null, Value::Number(value)],
            vec![0, 0, 0, 1, 0, 99],
        ));
        (0..96)
            .map(|i| {
                let tags = match i % 3 {
                    0 => 0..0,
                    1 => 0..2,
                    _ => 0..6,
                };
                let kind = if i % 2 == 0 { GeometryType::Point } else { GeometryType::LineString };
                (Properties::tags(table.clone(), tags), kind)
            })
            .collect::<Vec<_>>()
    };
    let mut input = rows(1.);
    input.extend(rows(3.));
    input.push((Properties::default(), GeometryType::Point));
    for width in [2, 10] {
        let layers = &style.layers()[..width];
        let matcher = Matcher::new(layers).unwrap();
        let env = Environment::at_zoom(14.5).with_filter_zoom(12.);
        for n in [96, input.len(), 96] {
            let hits = matcher.scan(&env).evaluate_many(&input[..n], |(p, t)| (p, *t));
            for (slot, layer) in layers.iter().enumerate() {
                let expected: Vec<_> = input[..n]
                    .iter()
                    .enumerate()
                    .filter_map(|(i, (p, t))| {
                        let feature = Feature::new(p.clone()).with_geometry_type(*t);
                        layer
                            .filter()
                            .unwrap()
                            .evaluate(&EvalContext::at_zoom(12.).with_feature(&feature))
                            .is_truthy()
                            .then_some(i)
                    })
                    .collect();
                assert_eq!(hits.features(slot), expected);
            }
        }
    }
}

#[test]
fn depth_two_dispatch_matches_scalar_evaluation() {
    use ml_style_vm::{compile_filter, plan::FilterPlan};
    use std::sync::Arc;

    let classes = ["motorway", "primary", "secondary", "tertiary", "residential"];
    let brunnels = ["bridge", "tunnel", "ford", "none"];
    let mut filters = Vec::new();
    for class in classes {
        for brunnel in brunnels {
            for rank in 0..4 {
                filters.push(Arc::new(
                    compile_filter(
                        &json!([
                            "all",
                            ["==", ["get", "class"], class],
                            ["==", ["get", "brunnel"], brunnel],
                            [">=", ["get", "rank"], rank]
                        ]),
                        None,
                    )
                    .unwrap(),
                ));
            }
        }
        // A filter sharing only the outer key must stay in the parent group.
        filters.push(Arc::new(compile_filter(&json!(["==", ["get", "class"], class]), None).unwrap()));
    }
    // A filter matching no dispatch key stays in `common`.
    filters.push(Arc::new(compile_filter(&json!([">=", ["get", "rank"], 2]), None).unwrap()));

    let plan = FilterPlan::new(&filters);
    let mut scan = plan.scan(&Environment::at_zoom(14.));
    #[cfg(feature = "internal-testing")]
    assert_eq!(scan.dispatch_key(), Some("class"));

    let mut actual = vec![false; filters.len()];
    for class in [Some("motorway"), Some("primary"), Some("rail"), None] {
        for brunnel in [Some("bridge"), Some("tunnel"), Some("other"), None] {
            for rank in [None, Some(-1.), Some(1.), Some(3.)] {
                let mut props = ml_style_vm::Object::default();
                if let Some(c) = class {
                    props.insert("class".into(), Value::String(c.into()));
                }
                if let Some(b) = brunnel {
                    props.insert("brunnel".into(), Value::String(b.into()));
                }
                if let Some(r) = rank {
                    props.insert("rank".into(), Value::Number(r));
                }
                let feature = Feature::new(ml_style_vm::Properties::Object(Arc::new(props)))
                    .with_geometry_type(GeometryType::LineString);
                scan.evaluate(&feature, &mut actual).unwrap();
                let ctx = EvalContext::at_zoom(14.).with_feature(&feature);
                for (i, filter) in filters.iter().enumerate() {
                    let expected = matches!(filter.evaluate(&ctx), Value::Bool(true));
                    assert_eq!(actual[i], expected, "mismatch at filter {i} ({class:?}, {brunnel:?}, {rank:?})");
                }
            }
        }
    }
}
