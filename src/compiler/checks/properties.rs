use super::{EvalContext, Globals, Json, compile_expression, expressions, feature, json, object_feature, same_result};
use crate::{Feature, Properties, TagTable, Value};
use proptest::prelude::*;
use std::sync::Arc;

// Keep every subtree feature-dependent so shrinking still exercises the compiler.
fn numeric() -> impl Strategy<Value = Json> {
    let leaf = prop_oneof![
        Just(json!(["number", ["get", "x"]])),
        any::<i8>().prop_map(|n| json!(["number", ["get", "y"], n])),
        any::<i8>().prop_map(|n| json!(["+", ["number", ["get", "x"], 0], n])),
    ];
    leaf.prop_recursive(3, 16, 2, |inner| {
        (0..9u8, inner.clone(), inner).prop_map(|(op, a, b)| match op {
            0..=3 => json!([(["+", "-", "*", "/"][op as usize]), a, b]),
            4 => json!(["case", ["has", "x"], a, b]),
            5 => json!(["step", ["zoom"], a, 2, b]),
            6 => json!(["interpolate", ["linear"], ["zoom"], 1, a, 3, b]),
            7 => json!(["+", ["*", a, b], a]),
            _ => json!(["match", ["get", "class"], "road", a, b]),
        })
    })
}

fn scalar() -> impl Strategy<Value = Json> {
    prop_oneof![
        Just(Json::Null),
        any::<bool>().prop_map(Json::from),
        any::<i16>().prop_map(Json::from),
        any::<String>().prop_map(Json::from),
    ]
}

// Bias arrays toward actual operators, including malformed arities and argument types.
fn parser_input() -> impl Strategy<Value = Json> {
    scalar().prop_recursive(4, 48, 5, |inner| {
        let op = prop::sample::select(vec!["let", "var", "match", "case", "step", "interpolate", "array",
            "literal", "get", "in", "format", "number", "at", "==", "+", "all"]);
        prop_oneof![
            4 => (op, prop::collection::vec(inner.clone(), 0..8)).prop_map(|(name, mut args)| {
                args.insert(0, json!(name));
                Json::Array(args)
            }),
            1 => prop::collection::vec(inner.clone(), 0..5).prop_map(Json::Array),
            1 => (prop::sample::select(vec!["stops", "property", "type"]), inner).prop_map(|(key, v)| json!({(key): v})),
        ]
    })
}

proptest! {
    #[test]
    fn evaluators_agree(tree in numeric(), x in -64.0..64.0f64, y in any::<i8>(), other in scalar(),
                        zoom in 0.0..24.0f64, predicate in any::<bool>()) {
        let (input, ty) = if predicate {
            (json!(["all", ["has", "y"], [">", tree, 0]]), "boolean")
        } else {
            (tree, "number")
        };
        let programs = expressions(&input, ty);
        for props in [json!({"x": x, "y": y, "class": "road"}), json!({"x": other, "y": -0.0}), json!({})] {
            let object = object_feature(props.clone());
            let tags = feature(props.clone());
            for z in [zoom, 1.0_f64.next_down(), 2.0_f64.next_down(), 2.0, 2.0_f64.next_up(), 3.0_f64.next_up()] {
                let context = |f| EvalContext {
                    feature: Some(f),
                    environment: crate::Environment::new(Globals { zoom: z, ..Default::default() }),
                    ..Default::default()
                };
                let expected = programs[0].expr.evaluate(&context(&object));
                for f in [&object, &tags] {
                    for (backend, program) in ["AST", "IR", "VM"].into_iter().zip(&programs) {
                        let actual = program.try_evaluate(&context(f));
                        prop_assert!(
                            same_result(&expected, &actual),
                            "{} evaluating {} with {:?} at {}: {:?} vs {:?}", backend, input, f.properties, z, expected, actual
                        );
                    }
                }
            }
        }
    }

    // Both operands are finite and all fields have the expected type. Falling
    // back to the tree would hide a broken guard or an unavailable VM.
    #[test]
    fn compiled_arithmetic_reads_only_the_current_feature(
        values in prop::collection::vec(any::<i16>(), 2..10),
        constant in any::<i16>(),
        reverse_keys in any::<bool>(),
    ) {
        let input = json!(["case", ["has", "y"],
            ["-", constant, ["number", ["get", "x"]]],
            ["-", ["number", ["get", "x"]], constant]]);
        let programs = expressions(&input, "number");
        let x = u32::from(reverse_keys);
        let y = 1 - x;
        // Adjacent features share the dictionary. Only even rows carry y.
        let mut table = TagTable {
            keys: if reverse_keys { vec!["y".into(), "x".into()] } else { vec!["x".into(), "y".into()] },
            values: values.iter().map(|&n| crate::TagValue::Number(f64::from(n))).collect(),
            tags: vec![],
            ..Default::default()
        };
        let mut ranges = Vec::new();
        for i in 0..values.len() {
            let start = table.tags.len() as u32;
            if i % 2 == 0 {
                table.tags.extend([y, 0]);
            }
            table.tags.extend([x, i as u32]);
            ranges.push(start..table.tags.len() as u32);
        }
        let table = Arc::new(table);
        for (i, range) in ranges.into_iter().enumerate() {
            let feature = Feature {
                properties: Properties::tags(Arc::clone(&table), range.start..range.end),
                ..Default::default()
            };
            let ctx = EvalContext { feature: Some(&feature), ..Default::default() };
            let a = f64::from(constant);
            let b = f64::from(values[i]);
            let expected = if i % 2 == 0 { a - b } else { b - a };
            for program in &programs[1..] {
                let actual = crate::compiler::dispatch(program, &ctx);
                prop_assert!(
                    matches!(actual, Some(Value::Number(n)) if n.to_bits() == expected.to_bits()),
                    "feature {} expected {}, got {:?}", i, expected, actual
                );
            }
        }
        let vm = programs[2].compiled.as_ref().unwrap();
        prop_assert!(matches!(vm.function.code, crate::compiler::Code::Bytecode(_)));
    }

    // Start from a valid curve, then break just one ordering constraint.
    #[test]
    fn invalid_stop_reports_its_nested_index(
        stops in prop::collection::btree_set(any::<i16>(), 2..12),
        index in any::<prop::sample::Index>(),
        interpolate in any::<bool>(),
        depth in 1..5usize,
    ) {
        let mut curve = if interpolate {
            vec![json!("interpolate"), json!(["linear"]), json!(["zoom"])]
        } else {
            vec![json!("step"), json!(["zoom"]), json!(0)]
        };
        let bad = 3 + 2 * (1 + index.index(stops.len() - 1));
        for stop in stops {
            curve.extend([json!(stop), json!(stop)]);
        }
        let spec = json!({"type": "number"});
        let wrap = |mut tree| {
            for _ in 0..depth {
                tree = json!(["-", tree]);
            }
            tree
        };
        prop_assert!(compile_expression(&wrap(Json::Array(curve.clone())), &spec, None).is_ok());
        curve[bad] = curve[bad - 2].clone();
        let result = compile_expression(&wrap(Json::Array(curve)), &spec, None);
        prop_assert!(result.is_err(), "accepted duplicate stop at {}", bad);
        let errors = result.err().unwrap();
        prop_assert_eq!(errors.len(), 1);
        prop_assert_eq!(&errors[0].path, &format!("{}[{bad}]", "[1]".repeat(depth)));
    }

    #[test]
    fn parser_handles_generated_json(input in parser_input()) {
        let _ = compile_expression(&input, &json!({"type":"number"}), None);
    }
}

// All stops share the selector, but the middle stop can omit the last arm.
fn color_stop(colors: [u32; 3], short: bool) -> Json {
    let [a, b, other] = colors.map(|c| format!("#{c:08x}"));
    if short {
        json!(["match", ["get", "class"], "a", a, other])
    } else {
        json!(["match", ["get", "class"], "a", a, "b", b, other])
    }
}

proptest! {
    #[test]
    fn matched_color_caches_follow_arm_and_zoom(
        colors in any::<[[u32; 3]; 3]>(),
        short in any::<bool>(),
        z in 1u8..32,
    ) {
        use super::super::{Palette, ScanColors, dispatch_local};
        let input = json!(["interpolate", ["linear"], ["zoom"],
            0, color_stop(colors[0], false), 8, color_stop(colors[1], short), 16, color_stop(colors[2], false)]);
        let [tree, _, vm] = expressions(&input, "color");
        let mut scan = vm.scan();
        let mut cache = ScanColors::default();
        let rows = [feature(json!({"class":"a"})), object_feature(json!({"class":"b"})), Feature::default()];
        let z = f64::from(z) / 2.;
        for zoom in [z, 8., 16., 0., z] {
            for i in [0, 1, 2, 1, 0] {
                let ctx = EvalContext::at_zoom(zoom).with_feature(&rows[i]);
                let expected = tree.expr.evaluate(&ctx);
                let actual = scan.try_evaluate(&ctx);
                prop_assert!(same_result(&actual, &expected), "scan at zoom {}, row {}", zoom, i);
                // Composite scans may prepare a complete palette. Exercise lazy lookup too.
                let lazy = dispatch_local(&vm, &ctx, None, Palette::Scan(&mut cache)).unwrap();
                prop_assert!(same_result(&Ok(lazy), &expected), "lazy at zoom {}, row {}", zoom, i);
            }
        }
    }
}

fn predicate(legacy: bool) -> impl Strategy<Value = Json> {
    let key = prop::sample::select(vec!["x", "y"]);
    let op = prop::sample::select(vec!["<", "<=", ">", ">=", "==", "!="]);
    (key, op, -1i8..=1, 0..6u8)
        .prop_map(move |(key, op, n, kind)| {
            if legacy {
                return match kind {
                    0 => json!(["in", key, null, 0, "1"]),
                    1 => json!(["!has", key]),
                    2 => json!(["==", key, null]),
                    _ => json!([op, key, n]),
                };
            }
            match kind {
                0 => json!(["in", ["get", key], ["literal", [null, 0, "1"]]]),
                1 => json!(["has", key]),
                2 => json!([op, ["zoom"], 8]),
                3 => json!(["step", ["zoom"], ["has", key], 8, ["==", ["get", key], n]]),
                4 => json!(["==", ["get", "x"], ["get", "y"]]),
                _ => json!([op, ["get", key], n]),
            }
        })
        .prop_recursive(4, 24, 2, move |inner| {
            prop_oneof![
                inner.clone().prop_map(move |a| json!([if legacy { "none" } else { "!" }, a])),
                (any::<bool>(), inner.clone(), inner).prop_map(|(all, a, b)| json!([
                    if all { "all" } else { "any" },
                    a,
                    b
                ])),
            ]
        })
}

proptest! {
    #[test]
    fn pruning_keeps_every_tree_match(
        input in prop_oneof![predicate(true), predicate(false)],
        start in 0u8..=8,
        end in 9u8..=24,
    ) {
        let filter = crate::compile_filter(&input, None).unwrap();
        let range = f64::from(start)..f64::from(end);
        let constraints = filter.filter_constraints(range.clone());
        for props in [
            json!({}), json!({"x":null}), json!({"y":null,"x":false}), json!({"x":-1,"y":1}),
            json!({"x":0,"y":-0.0}), json!({"x":"1","y":0}), json!({"x":1}),
        ] {
            let object = object_feature(props.clone());
            let tags = feature(props.clone());
            for z in [range.start, 8f64.next_down(), 8., 8f64.next_up(), range.end.next_down()] {
                if !range.contains(&z) {
                    continue;
                }
                let ctx = EvalContext::at_zoom(z).with_feature(&object);
                // Constraints can overestimate the set of matches, but never drop a real hit.
                if matches!(filter.eval_tree(&ctx), Ok(Value::Bool(true))) {
                    for f in [&object, &tags] {
                        prop_assert!(constraints.may_match(z, &f.properties),
                            "pruned {} at {} with {:?}", props, z, constraints);
                    }
                }
            }
        }
    }
}
