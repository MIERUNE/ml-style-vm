use super::*;
use crate::GeometryType;
use crate::{Expression, Feature, Properties, compile_expression};
use serde_json::{Value as Json, json};

#[test]
fn verifier_compares_nan_color_channels_without_masking_differences() {
    let color = |r| Value::color(crate::color::Color::premultiplied(r, f64::NAN, f64::NAN, f64::NAN));
    assert!(same_value(&color(f64::NAN), &color(f64::NAN)));
    assert!(!same_value(&color(f64::NAN), &color(0.0)));
    assert!(!same_value(&color(0.0), &color(1.0)));
}

/// Bytecode instruction count when the expression compiled to the VM.
fn vm_instructions(e: &Expression) -> Option<usize> {
    match backend(e) {
        Backend::Vm { instructions } => Some(instructions),
        _ => None,
    }
}

#[test]
fn explain_reports_compiled_bytecode_with_instructions() {
    let e = compile_expression(&json!(["+", ["get", "n"], 1]), &json!({"type":"number"}), None).unwrap();
    assert_eq!(e.explain().execution, ExecutionPath::Compiled);
    assert!(vm_instructions(&e).is_some_and(|n| n > 0));
}

pub(super) fn feature(v: Json) -> Feature {
    let Value::Object(o) = Value::from_json(&v) else { unreachable!() };
    let (keys, values): (Vec<_>, Vec<_>) = o.iter().map(|(k, v)| (k.clone(), v.clone())).unzip();
    let tags: Vec<_> = (0..keys.len() as u32).flat_map(|i| [i, i]).collect();
    let end = tags.len() as u32;
    let table = Arc::new(crate::TagTable::new(keys, values, tags));
    Feature { properties: Properties::tags(table, 0..end), ..Default::default() }
}
fn object_feature(v: Json) -> Feature {
    let Value::Object(o) = Value::from_json(&v) else { unreachable!() };
    Feature { properties: Properties::Object(o), ..Default::default() }
}

fn expressions(s: &Json, ty: &str) -> [Expression; 3] {
    std::array::from_fn(|mode| {
        MODE.set(u8::from(mode != 0));
        VM_ENABLED.set(mode == 2);
        let e = compile_expression(s, &json!({"type":ty}), None).unwrap();
        assert_eq!(e.compiled.is_some(), mode != 0, "{s}: {:?}", e.expr);
        e
    })
}
fn same_result(a: &crate::expr::EvalResult, b: &crate::expr::EvalResult) -> bool {
    match (a, b) {
        (Ok(a), Ok(b)) => same_value(a, b),
        (Err(a), Err(b)) => a == b,
        _ => false,
    }
}

#[test]
fn truthy_load_is_one_instruction_and_branches_in_compound_filters() {
    let input = json!(["to-boolean", ["get", "v"]]);
    let single = expressions(&input, "boolean");
    assert_eq!(vm_instructions(&single[2]), Some(1));
    let both = expressions(&json!(["all", input, ["==", ["get", "class"], "shop"]]), "boolean");
    assert!(vm_instructions(&both[2]).is_some());
    for data in [
        json!({}),
        json!({"class":"shop"}),
        json!({"class":"shop","v":null}),
        json!({"class":"shop","v":""}),
        json!({"class":"shop","v":"unlisted"}),
        json!({"class":"shop","v":false}),
        json!({"class":"shop","v":true}),
        json!({"class":"shop","v":-0.0}),
        json!({"class":"shop","v":-2}),
        json!({"class":"shop","v":[]}),
        json!({"class":"shop","v":{}}),
        json!({"class":"road","v":"shop"}),
    ] {
        for f in [object_feature(data.clone()), feature(data.clone())] {
            let ctx = EvalContext::new(&f);
            for [tree, ir, vm] in [&single, &both] {
                let expected = tree.try_evaluate(&ctx).unwrap();
                for e in [ir, vm] {
                    let actual = e.compiled.as_ref().unwrap().eval(&ctx).unwrap();
                    assert!(same_value(&actual, &expected), "{data}: {actual:?} vs {expected:?}");
                }
            }
        }
    }
    for n in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        let props = [("v".into(), Value::Number(n))].into_iter().collect();
        let f = Feature::new(Properties::Object(Arc::new(props)));
        let ctx = EvalContext::new(&f);
        let actual = single[2].compiled.as_ref().unwrap().eval(&ctx).unwrap();
        assert!(same_value(&actual, &single[0].try_evaluate(&ctx).unwrap()));
    }
}

#[test]
fn unary_math_runs_in_bytecode_and_matches_the_tree() {
    use crate::math;
    type Reference = fn(f64) -> f64;
    let cases: [(&str, Reference); 9] = [
        ("sin", math::sin),
        ("cos", math::cos),
        ("tan", math::tan),
        ("asin", math::asin),
        ("acos", math::acos),
        ("atan", math::atan),
        ("ln", math::ln),
        ("log2", |x| math::ln(x) / std::f64::consts::LN_2),
        ("log10", |x| math::ln(x) / std::f64::consts::LN_10),
    ];
    for (name, reference) in cases {
        let input = json!([name, ["number", ["get", "x"]]]);
        let [tree, ir, vm] = expressions(&input, "number");
        assert!(vm_instructions(&vm).is_some(), "{name}");
        for x in [-2.0, -1.0, -0.0, 0.0, 0.5, 1.0, 2.0, 10.0] {
            let f = object_feature(json!({"x":x}));
            let ctx = EvalContext::new(&f);
            let expected = tree.try_evaluate(&ctx).unwrap();
            let number = expected.as_f64().unwrap();
            let want = reference(x);
            assert!(number.to_bits() == want.to_bits() || (number.is_nan() && want.is_nan()), "{name}({x})");
            for expr in [&ir, &vm] {
                let compiled = expr.compiled.as_ref().unwrap().eval(&ctx);
                // Non-finite results deliberately fall back to the tree.
                assert_eq!(compiled.is_some(), want.is_finite(), "{name}({x})");
                let actual = expr.try_evaluate(&ctx).unwrap();
                assert!(same_value(&actual, &expected), "{name}({x}): {actual:?} vs {expected:?}");
            }
        }
        let missing = Feature::default();
        let ctx = EvalContext::new(&missing);
        assert_eq!(vm.try_evaluate(&ctx).unwrap_err(), tree.try_evaluate(&ctx).unwrap_err());
    }
}

#[test]
fn image_choices_resolve_only_explicit_images_and_check_availability_on_each_call() {
    let input = json!([
        "match",
        ["get", "kind"],
        "explicit",
        ["image", "marker"],
        "implicit",
        "marker",
        "empty",
        ["image", ""],
        ""
    ]);
    let names = vec![String::from("marker")];
    for expr in expressions(&input, "resolvedImage").iter().skip(1) {
        for kind in ["explicit", "implicit", "empty", "unknown"] {
            for f in [feature(json!({"kind":kind})), object_feature(json!({"kind":kind}))] {
                for available_images in [None, Some(names.as_slice()), None] {
                    let ctx = crate::Environment { available_images, ..Default::default() }.context().with_feature(&f);
                    let expected = expr.eval_tree(&ctx).unwrap();
                    let actual = expr.compiled.as_ref().unwrap().eval(&ctx).unwrap();
                    assert!(same_value(&actual, &expected), "{kind}: {actual:?} vs {expected:?}");
                    let lookup = |name: &str| available_images.is_some_and(|items| items.iter().any(|n| n == name));
                    let indexed = ctx.with_available_images(&names).with_image_lookup(&lookup);
                    assert!(same_value(&expr.eval_tree(&indexed).unwrap(), &expected));
                    assert!(same_value(&expr.compiled.as_ref().unwrap().eval(&indexed).unwrap(), &expected));
                }
            }
        }
    }
    let coalesce = json!(["coalesce", ["image", ["get", "name"]], ["image", "fallback"]]);
    let expr = compile_expression(&coalesce, &json!({"type":"resolvedImage"}), None).unwrap();
    assert!(expr.compiled.is_none());
    let single = json!(["coalesce", ["image", ["match", ["get", "kind"], "a", "a", "b"]]]);
    let expr = compile_expression(&single, &json!({"type":"resolvedImage"}), None).unwrap();
    assert!(expr.compiled.is_none());
}

#[test]
fn constant_array_choices_preserve_literal_identity() {
    for (spec, a, b) in [
        (json!({"type":"array","value":"string"}), json!(["A", "B"]), json!(["C"])),
        (json!({"type":"array","value":"number","length":2}), json!([0, 1]), json!([-1, 2])),
        (json!({"type":"numberArray"}), json!([1, 2]), json!([3, 4])),
    ] {
        let input = json!(["match", ["get", "kind"], "a", ["literal", a], ["literal", b]]);
        let expr = compile_expression(&input, &spec, None).unwrap();
        let program = expr.compiled.as_ref().expect("constant arrays should compile");
        for props in [json!({"kind":"a"}), json!({"kind":1}), json!({})] {
            let f = feature(props);
            let ctx = EvalContext::new(&f);
            assert!(same_value(&program.eval(&ctx).unwrap(), &expr.eval_tree(&ctx).unwrap()));
        }
    }
}

#[test]
fn coalesced_match_and_color_positions_agree_with_the_tree() {
    let cases = [
        ("number", json!(["match", ["coalesce", ["get", "x"], 0], 1, 8, 3])),
        ("number", json!(["match", ["coalesce", ["get", "x"], 0], 0, 8, 1, 10, 3])),
        ("number", json!(["match", ["coalesce", ["get", "x"], ["get", "y"], "a"], ["a", "b"], 8, 3])),
        ("number", json!(["match", ["coalesce", ["get", "x"], ["get", "y"]], 1, 10, 3])),
        ("color", json!(["match", ["coalesce", ["get", "x"], "a"], "a", "red", "green"])),
        ("color", json!(["interpolate-lab", ["linear"], ["number", ["get", "x"]], 0, "#ff000000", 2, "#1234"])),
        ("color", json!(["interpolate", ["exponential", 2], ["number", ["get", "x"]], 0, "red", 2, "#0000ff80"])),
    ];
    for (ty, input) in cases {
        let programs = expressions(&input, ty);
        for props in [
            json!({}),
            json!({"x":null,"y":"b"}),
            json!({"x":"c","y":"b"}),
            json!({"x":"a"}),
            json!({"x":true,"y":1}),
            json!({"x":0}),
            json!({"x":1}),
            json!({"x":2}),
            json!({"x":3}),
        ] {
            for f in [feature(props.clone()), object_feature(props)] {
                let ctx = EvalContext::new(&f);
                let expected = programs[0].expr.evaluate(&ctx);
                for e in &programs[1..] {
                    if let Ok(value) = &expected {
                        assert!(
                            e.compiled.as_ref().unwrap().eval(&ctx).is_some_and(|v| same_value(&v, value)),
                            "{input} {f:?}"
                        );
                    }
                    assert!(same_result(&e.try_evaluate(&ctx), &expected), "{input} {f:?}");
                }
            }
        }
    }
}

#[test]
fn differential() {
    let cases = [
        (
            "boolean",
            json!([
                "any",
                ["!", ["has", "x"]],
                ["all", ["==", ["get", "class"], "road"], [">", ["number", ["get", "x"]], 2]]
            ]),
        ),
        ("boolean", json!(["==", ["get", "x"], null])),
        ("boolean", json!(["in", ["get", "x"], ["literal", [null, false, 2, "2"]]])),
        ("boolean", json!(["in", ["get", "class"], ["literal", ["road", "道"]]])),
        ("number", json!(["to-number", ["get", "x"], 7])),
        ("number", json!(["round", ["number", ["get", "x"]]])),
        ("number", json!(["case", ["has", "x"], ["number", ["get", "x"]], 8])),
        ("number", json!(["coalesce", ["get", "x"], 12])),
        ("number", json!(["number", ["get", "x"], -8])),
        ("number", json!(["match", ["get", "x"], [1, 2], 4, 3, 8, -10])),
        ("color", json!(["match", ["get", "class"], ["road", "道"], "#f0a4", "water", "#00f", "#000"])),
        ("string", json!(["case", ["has", "x"], "yes", "no"])),
        ("number", json!(["let", "v", ["number", ["get", "x"]], ["+", ["var", "v"], ["*", ["var", "v"], 3]]])),
        (
            "number",
            json!(["let", "v", ["-", ["number", ["get", "x"]], 1], ["/", ["var", "v"], ["+", 2, ["var", "v"]]]]),
        ),
        (
            "number",
            json!([
                "interpolate",
                ["linear"],
                ["+", 1, ["number", ["get", "x"]]],
                0,
                4,
                2,
                ["number", ["get", "x"]],
                3,
                1,
                4,
                5
            ]),
        ),
        ("number", json!(["step", ["number", ["get", "x"]], 0, 2, ["step", ["number", ["get", "x"]], 1, 3, 2], 4, 5])),
        ("number", json!(["step", ["number", ["get", "x"]], 1, 2, 3, 4, 5])),
        ("number", json!(["interpolate", ["linear"], ["zoom"], 0, 4, 2, ["number", ["get", "x"]], 4, 5])),
        ("number", json!(["interpolate", ["linear"], ["/", ["number", ["get", "x"]], 0], 0, 1, 2, 5])),
        ("number", json!(["max", ["floor", ["number", ["get", "x"]]], ["ceil", ["zoom"]], -2])),
        ("number", json!(["min", ["sqrt", ["abs", ["number", ["get", "x"]]]], ["^", ["zoom"], 2]])),
        ("number", json!(["min", ["number", ["get", "x"]], 0])),
        ("number", json!(["max", 0, ["number", ["get", "x"]]])),
        ("number", json!(["interpolate", ["exponential", 1.4], ["zoom"], 0, 2, 2, ["number", ["get", "x"]], 4, 8])),
        ("boolean", json!(["==", ["typeof", ["get", "x"]], "number"])),
        ("boolean", json!(["!=", "null", ["typeof", ["get", "x"]]])),
        ("boolean", json!(["in", ["typeof", ["get", "x"]], ["literal", ["string", "number", "boolean"]]])),
        ("boolean", json!(["in", ["typeof", ["get", "x"]], ["literal", ["null", "boolean", 1]]])),
        ("boolean", json!(["in", ["typeof", ["get", "x"]], ["literal", ["null", "string", "number", "boolean"]]])),
        ("boolean", json!(["in", ["typeof", ["get", "x"]], ["literal", []]])),
        (
            "boolean",
            json!([
                "case",
                ["in", ["typeof", ["get", "x"]], ["literal", ["string", "number", "boolean"]]],
                ["in", ["get", "x"], ["literal", ["2", 1, false]]],
                false
            ]),
        ),
        (
            "boolean",
            json!(["any", ["==", ["typeof", ["get", "class"]], "string"], ["==", ["typeof", ["get", "x"]], "boolean"]]),
        ),
        ("boolean", json!(["match", ["geometry-type"], ["LineString", "MultiLineString"], true, false])),
    ];
    for (ty, s) in cases {
        let exprs = expressions(&s, ty);
        for f in [
            json!({}),
            json!({"class":"road","x":null}),
            json!({"class":"road","x":false}),
            json!({"class":"道","x":-0.0}),
            json!({"class":"road","x":"2"}),
            json!({"class":"water","x":1}),
            json!({"class":"unknown","x":[]}),
            json!({"x":{"n":1}}),
            json!({"x":-1.25}),
            json!({"x":2.0_f64.next_down()}),
            json!({"x":2}),
            json!({"x":2.0_f64.next_up()}),
            json!({"class":"road","x":3}),
            json!({"x":4}),
        ] {
            for (mut f, geometry_type) in
                [feature(f.clone()), object_feature(f)].into_iter().zip([Some(GeometryType::LineString), None])
            {
                f.geometry_type = geometry_type;
                for zoom in [0., 1., 2.0_f64.next_down(), 2., 2.0_f64.next_up(), 4., f64::NAN] {
                    let ctx = EvalContext::at_zoom(zoom).with_feature(&f);
                    let reference = exprs[0].try_evaluate(&ctx);
                    for e in &exprs[1..] {
                        let actual = e.try_evaluate(&ctx);
                        assert!(same_result(&reference, &actual), "{s}, {f:?}, {zoom}: {reference:?} vs {actual:?}");
                    }
                }
            }
        }
    }
    MODE.set(1);
}
#[test]
fn global_inputs_follow_the_context_and_do_not_cache_previous_results() {
    let cases = [
        ("boolean", json!(["==", ["get", "class"], ["global-state", "class"]])),
        ("boolean", json!(["!=", ["global-state", "class"], ["get", "class"]])),
        (
            "boolean",
            json!(["all", ["global-state", "enabled"], [">", ["number", ["get", "rank"]], ["global-state", "limit"]]]),
        ),
        ("number", json!(["case", ["==", ["get", "class"], "road"], ["global-state", "limit"], 42])),
        ("number", json!(["coalesce", ["get", "rank"], ["global-state", "limit"], 7])),
        ("number", json!(["match", ["global-state", "class"], "road", ["number", ["get", "rank"], -1], 9])),
        ("number", json!(["let", "n", ["global-state", "limit"], ["*", ["var", "n"], ["number", ["get", "rank"], 1]]])),
    ];
    for (ty, input) in cases {
        let programs = expressions(&input, ty);
        for props in [json!({"class":"road", "rank":3}), json!({}), json!({"class":"x", "rank":"bad"})] {
            for f in [feature(props.clone()), object_feature(props)] {
                for state in [
                    json!({"class":"road", "enabled":true, "limit":2}),
                    json!({"class":"x", "enabled":false, "limit":-0.0}),
                    json!({"class":"y", "enabled":true, "limit":"bad"}),
                    json!({"class":null, "limit":null}),
                    json!({}),
                    Json::Null,
                ] {
                    let mut ctx = EvalContext::new(&f);
                    if let Value::Object(o) = Value::from_json(&state) {
                        ctx.environment.globals.global_state = Some(crate::GlobalState(o));
                    }
                    let expected = programs[0].expr.evaluate(&ctx);
                    for e in &programs[1..] {
                        let program = e.compiled.as_ref().unwrap();
                        if let Ok(value) = &expected {
                            assert!(program.eval(&ctx).is_some_and(|v| same_value(&v, value)), "{input}, {state}");
                        }
                        let actual = e.try_evaluate(&ctx);
                        assert!(same_result(&actual, &expected), "{input}, {state}: {actual:?} vs {expected:?}");
                    }
                }
            }
        }
        assert!(matches!(programs[2].compiled.as_ref().unwrap().function.code, Code::Bytecode(_)));
        assert!(!fused::FilterBatch::supports(&programs[2]));
    }
}

#[test]
fn global_and_feature_slots_share_the_frame_budget() {
    let spec = json!({"type":"number"});
    let mut args = vec![json!("+"), json!(["get", "rank"])];
    let mut state = Json::Object(Default::default());
    for i in 1..CAP {
        let key = format!("g{i}");
        state[&key] = json!(i);
        args.push(json!(["global-state", key]));
    }
    // Repeated keys should still fit once the frame is full.
    args.push(json!(["global-state", "g1"]));
    let f = feature(json!({"rank": 10}));
    let mut ctx = EvalContext::new(&f);
    let Value::Object(o) = Value::from_json(&state) else { unreachable!() };
    ctx.environment.globals.global_state = Some(crate::GlobalState(o));
    let e = compile_expression(&Json::Array(args.clone()), &spec, None).unwrap();
    let vm = e.compiled.unwrap();
    assert_eq!(vm.eval(&ctx).unwrap().as_f64(), Some((11 + CAP * (CAP - 1) / 2) as f64));
    assert!(matches!(vm.function.code, Code::Bytecode(_)));
    for extra in [json!(["global-state", "extra"]), json!(["get", "other"])] {
        let mut over = args.clone();
        over.push(extra);
        let input = Json::Array(over);
        assert!(compile_expression(&input, &spec, None).unwrap().compiled.is_none());
        assert!(
            compile_expression(&input, &spec, Some(&crate::GlobalState::from_values(&state).unwrap()))
                .unwrap()
                .compiled
                .is_some()
        );
    }
}

#[test]
fn bound_globals_are_local_to_each_filter_in_a_batch() {
    let filter = json!(["==", ["get", "class"], ["global-state", "class"]]);
    let filters = [json!({"class":"road"}), json!({"class":"water"}), json!({})]
        .map(|state| crate::compile_filter(&filter, Some(&crate::GlobalState::from_values(&state).unwrap())).unwrap());
    let batches = fused::FilterBatch::compile(&filters.each_ref());
    let [(_, batch)] = &batches[..] else { panic!() };
    for (props, hit) in [(json!({"class":"road"}), 0), (json!({"class":"water"}), 1), (json!({}), 2)] {
        let f = feature(props);
        let mask = batch.evaluate(9., GeometryType::Point, &f.properties);
        for (i, slot) in batch.slots().enumerate() {
            assert_eq!(mask.get(slot), Some(i == hit));
            let ctx = EvalContext::new(&f);
            let e = &filters[i];
            assert!(matches!(e.evaluate(&ctx), Value::Bool(v) if v == (i == hit)));
            assert!(matches!(e.compiled.as_ref().unwrap().function.code, Code::Bytecode(_)));
        }
    }
}

#[test]
fn style_globals_work_in_property_scans_and_without_a_feature() {
    use crate::style::{Paint, Style};
    let doc = Style::parse_lenient(json!({
        "state": {"scale": {"default": 2.5}, "color": {"default": "cyan"}},
        "layers": [{"type":"line", "paint": {
            "line-width": ["*", ["number", ["get", "rank"]], ["global-state", "scale"]],
            "line-color": ["global-state", "color"],
            "line-offset": ["coalesce", ["global-state", "absent"], 4]
        }}]
    }));
    let layer = &doc.layers[0];
    let plan = layer.try_property_plan([Paint::LineWidth, Paint::LineOffset, Paint::LineColor]).unwrap();
    let input = feature(json!({"rank":3}));
    let mut scan = plan.scan(&crate::Environment::default());
    let values = scan.evaluate(&input).unwrap();
    assert_eq!((values[0].as_f64(), values[1].as_f64()), (Some(7.5), Some(4.)));
    let color = layer.paint(Paint::LineColor).as_expression().unwrap();
    let ctx = EvalContext::default();
    let actual = color.try_evaluate(&ctx).unwrap();
    let mut reference = EvalContext::default();
    reference.environment.globals.global_state = Some(doc.global_state.clone());
    assert!(same_value(&actual, &values[2]) && same_value(&actual, &color.expr.evaluate(&reference).unwrap()));
    assert!(color.dependencies().contains(crate::Dependencies::GLOBAL_STATE));
}

#[test]
fn bound_global_errors_are_lazy_and_keep_their_original_paths() {
    let input = json!(["case", ["has", "x"], ["number", ["global-state", "key"]], 7]);
    let e = compile_expression(
        &input,
        &json!({"type":"number", "default":-1}),
        Some(&crate::GlobalState::from_values(&json!({"key":"bad"})).unwrap()),
    )
    .unwrap();
    let mut ctx = EvalContext::default();
    assert_eq!(e.evaluate(&ctx).as_f64(), Some(7.));
    let program = e.compiled.as_ref().unwrap();
    assert!(matches!(program.function.code, Code::Bytecode(_)));
    let f = feature(json!({"x":1}));
    ctx.set_feature(&f);
    assert!(program.eval(&ctx).is_none());
    let mut reference = EvalContext::new(&f);
    reference.environment.globals.global_state = e.global_state.clone().map(crate::GlobalState);
    assert_eq!(e.try_evaluate(&ctx).unwrap_err(), e.expr.evaluate(&reference).unwrap_err());
    assert_eq!(e.evaluate(&ctx).as_f64(), Some(-1.));
}

#[test]
fn match_labels_compare_as_values() {
    // Number labels take -0 as 0 and match no string; string labels match no number.
    let numbers = json!(["match", ["get", "x"], [0, 9007199254740991_i64], "a", -5, "b", "z"]);
    let strings = json!(["match", ["get", "x"], ["0", "-5"], "a", "z"]);
    // Only the tree evaluates a computed input: 0 / 0 is NaN, which no label matches, and 0 / -1 is -0.
    let ratio = json!(["match", ["/", 0, ["number", ["get", "x"]]], [0], "a", "z"]);
    let cases = [
        (&numbers, json!(-0.0), "a"),
        (&numbers, json!(9007199254740991.0), "a"),
        (&numbers, json!(9007199254740990.0), "z"),
        (&numbers, json!(-5), "b"),
        (&numbers, json!(-4.5), "z"),
        (&numbers, json!("0"), "z"),
        (&strings, json!(0), "z"),
        (&strings, json!("-5"), "a"),
        (&ratio, json!(0), "z"),
        (&ratio, json!(-1), "a"),
    ];
    for (s, x, expected) in cases {
        let exprs = match *s == ratio {
            true => vec![compile_expression(s, &json!({"type": "string"}), None).unwrap()],
            false => expressions(s, "string").into(),
        };
        let f = object_feature(json!({ "x": x }));
        for e in exprs {
            let ctx = EvalContext::new(&f);
            let actual = e.try_evaluate(&ctx).unwrap();
            assert!(actual.strict_eq(&Value::from(expected)), "{s}, {x}: {actual:?}");
        }
    }
    MODE.set(1);
}

#[test]
fn filter_batches_reject_type_errors_that_end_the_predicate() {
    // (filter, whether every type error ends it with a known value)
    let cases = [
        (json!([">", ["number", ["get", "x"]], 1]), true),
        (json!(["<", 1, ["number", ["get", "x"]]]), true),
        (json!(["!", ["<=", ["number", ["get", "x"]], 1]]), true),
        (json!(["all", [">", ["number", ["get", "x"]], 1], ["has", "class"]]), true),
        (json!(["any", ["has", "class"], ["==", ["number", ["get", "x"]], 2]]), true),
        (json!(["!", ["any", ["!=", ["number", ["get", "x"]], 2], ["has", "class"]]]), true),
        (json!(["!", ["all", ["has", "class"], [">=", ["number", ["get", "x"]], 2]]]), true),
        // An error in these operands would let the predicate go on to later operands.
        (json!(["any", [">", ["number", ["get", "x"]], 1], ["has", "class"]]), false),
        (json!(["!", ["all", [">", ["number", ["get", "x"]], 1], ["has", "class"]]]), false),
        (json!(["all", ["has", "class"], ["any", [">", ["number", ["get", "x"]], 1], ["has", "y"]]]), false),
    ];
    MODE.set(1);
    for vm in [false, true] {
        VM_ENABLED.set(vm);
        // A batch needs a second filter. This one cannot fail.
        let other = compile_expression(&json!(["has", "class"]), &json!({"type":"boolean"}), None).unwrap();
        for (s, resolved) in &cases {
            let e = compile_expression(s, &json!({"type":"boolean"}), None).unwrap();
            let [(range, batch)] = &fused::FilterBatch::compile(&[&e, &other])[..] else { panic!("{s}") };
            assert_eq!(range, &(0..2));
            let slot = batch.slots().next().unwrap();
            for f in [
                json!({}),
                json!({"x":null}),
                json!({"class":"road","x":"2"}),
                json!({"x":[]}),
                json!({"class":"road","x":false}),
                json!({"x":1}),
                json!({"class":"road","x":2}),
            ] {
                for f in [feature(f.clone()), object_feature(f)] {
                    let ctx = EvalContext::new(&f);
                    let reference = e.try_evaluate(&ctx);
                    let actual = batch.evaluate(0., GeometryType::Point, &f.properties).get(slot);
                    match reference {
                        Err(_) if !resolved => assert_eq!(actual, None, "{s}, {f:?}"),
                        _ => assert_eq!(actual, Some(reference.is_ok_and(|v| v.is_truthy())), "{s}, {f:?}"),
                    }
                }
            }
        }
    }
    VM_ENABLED.set(true);
}
#[test]
fn interpolation_keeps_guards_in_the_selected_interval() {
    let exprs = expressions(
        &json!(["interpolate", ["linear"], ["zoom"], 0, ["number", ["get", "x"]], 2, ["number", ["get", "y"]], 4, 8]),
        "number",
    );
    for make in [feature as fn(Json) -> Feature, object_feature] {
        for (props, zoom, fast) in [
            (json!({"x": -0.0}), 0., true),
            (json!({"x": 1}), 1., false),
            (json!({"y": 3}), 2.0_f64.next_down(), false),
            (json!({"y": 3}), 2., true),
            (json!({"y": 3}), 2.0_f64.next_up(), true),
            (json!({"x": 1, "y": -0.0}), 0.375, true),
            (json!({}), 4., true),
            (json!({"x": 1, "y": 2}), f64::NAN, false),
        ] {
            let f = make(props);
            let ctx = EvalContext::at_zoom(zoom).with_feature(&f);
            let expected = exprs[0].try_evaluate(&ctx);
            for e in &exprs[1..] {
                assert_eq!(e.compiled.as_ref().unwrap().eval(&ctx).is_some(), fast);
                let actual = e.try_evaluate(&ctx);
                match (&actual, &expected) {
                    (Ok(a), Ok(b)) => assert!(same_value(a, b)),
                    (Err(a), Err(b)) => assert_eq!(a, b),
                    _ => panic!("{actual:?} vs {expected:?} at {zoom}"),
                }
            }
        }
    }
}

#[test]
fn lazy_guards_and_fallback() {
    let exprs = expressions(&json!(["case", ["has", "x"], ["number", ["get", "x"]], 7]), "number");
    let empty = feature(json!({}));
    let invalid = feature(json!({"x":"seven"}));
    for e in &exprs[1..] {
        let code = e.compiled.as_ref().unwrap();
        let mut ctx = EvalContext::new(&empty);
        assert!(matches!(code.eval(&ctx), Some(Value::Number(7.))));
        ctx.set_feature(&invalid);
        assert!(code.eval(&ctx).is_none());
        assert!(e.try_evaluate(&ctx).is_err());
    }
    let fallback = compile_expression(&json!(["to-number", ["get", "x"]]), &json!({"type":"number"}), None).unwrap();
    let f = feature(json!({"x":"17"}));
    let program = fallback.compiled.as_ref().unwrap();
    assert!(program.eval(&EvalContext::new(&f)).is_none());
    assert!(matches!(fallback.evaluate(&EvalContext::new(&f)), Value::Number(17.)));
    let mut expr = vec![json!("+")];
    for i in 0..=CAP {
        expr.push(json!(["number", ["get", format!("x{i}")]]))
    }
    assert!(compile_expression(&Json::Array(expr), &json!({"type":"number"}), None).unwrap().compiled.is_none());
}
#[test]
fn a_whole_expression_is_the_unit_of_compilation() {
    MODE.set(1);
    counts();
    let spec = json!({"type":"number"});
    let mut tree = json!(["case", ["has", "x"], ["+", 1, ["number", ["get", "x"]]], 7]);
    let e = compile_expression(&tree, &spec, None).unwrap();
    let compiled = e.compiled.as_ref().unwrap();
    assert!(matches!(compiled.function.code, Code::Bytecode(_)));
    for (f, expected) in [(object_feature(json!({})), 7.), (feature(json!({"x":3})), 4.)] {
        let ctx = EvalContext::new(&f);
        assert!(matches!(e.evaluate(&ctx), Value::Number(n) if n == expected));
    }
    assert!(matches!(compiled.function.code, Code::Bytecode(_)));
    assert_eq!(counts(), [1, 1, 2, 2, 0]);

    tree[2][2] = json!(["ln", ["number", ["get", "x"]]]);
    let e = compile_expression(&tree, &spec, None).unwrap();
    assert!(vm_instructions(&e).is_some());
    let f = feature(json!({"x":1}));
    assert_eq!(e.evaluate(&EvalContext::new(&f)).as_f64(), Some(1.0));
    assert_eq!(counts(), [1, 1, 1, 1, 0]);

    // An unsupported arm forces tree evaluation even when other branches could be lowered.
    tree[2][2] = json!(["length", ["string", ["get", "x"]]]);
    let e = compile_expression(&tree, &spec, None).unwrap();
    assert!(e.compiled.is_none());
    assert_eq!(counts(), [1, 0, 0, 0, 0]);
}

#[cfg(not(target_arch = "wasm32"))]
mod properties;

#[test]
fn string_array_lookups_preserve_positions_types_and_errors() {
    for count in [7, 8, 9, 15, 16, 23, 24, 64] {
        let mut labels: Vec<_> = (0..count).map(|i| format!("key-{i}")).collect();
        labels[count - 1] = labels[1].clone();
        for (op, ty, threshold) in [("in", "boolean", 8), ("index-of", "number", 16)] {
            let input = json!([op, ["get", "x"], ["literal", labels]]);
            let [tree, ir, vm] = expressions(&input, ty);
            let Code::Tree(ops, ..) = &ir.compiled.as_ref().unwrap().function.code else { unreachable!() };
            assert_eq!(ops.iter().any(|op| matches!(op, Op::Lookup(..))), count >= threshold, "{op} {count}");
            if count >= threshold {
                assert!(vm_instructions(&vm).is_some_and(|n| n < count));
            }
            for props in [
                json!({"x":"key-0"}),
                json!({"x":"key-1"}),
                json!({"x":format!("key-{}", count-2)}),
                json!({"x":"other"}),
                json!({"x":0}),
                json!({"x":false}),
                json!({"x":null}),
                json!({"x":[]}),
                json!({"x":{}}),
                json!({}),
            ] {
                for f in [object_feature(props.clone()), feature(props)] {
                    let ctx = EvalContext::new(&f);
                    let expected = tree.try_evaluate(&ctx);
                    for expr in [&ir, &vm] {
                        assert!(same_result(&expr.try_evaluate(&ctx), &expected), "{op} {count}");
                    }
                }
            }
        }
    }
}

#[test]
fn string_match_uses_program_local_ids() {
    for count in [8, 24, 64, 65, 256] {
        let labels: Vec<_> = (1..count).map(|i| format!("key-{i}")).collect();
        let input = json!(["match", ["coalesce", ["get", "x"], "z"], labels, "shared", "z", "last", "unknown"]);
        let [tree, ir, vm] = expressions(&input, "string");
        assert!(vm_instructions(&vm).is_some());
        for props in [
            json!({"x":"key-1"}),
            json!({"x":format!("key-{}", count-1)}),
            json!({"x":"z"}),
            json!({"x":"missing"}),
            json!({"x":0}),
            json!({"x":false}),
            json!({}),
        ] {
            for f in [object_feature(props.clone()), feature(props)] {
                let ctx = EvalContext::new(&f);
                let expected = tree.try_evaluate(&ctx);
                for expr in [&ir, &vm] {
                    assert!(same_result(&expr.try_evaluate(&ctx), &expected));
                }
            }
        }
    }
}

#[test]
fn large_string_matches_share_ids_but_have_distinct_fallbacks() {
    let labels: Vec<_> = (0..70).map(|i| format!("key-{i}")).collect();
    let input =
        json!(["+", ["match", ["get", "x"], labels, 1, "a", 2, 3], ["match", ["get", "x"], labels, 10, "b", 20, 30]]);
    let [tree, ir, vm] = expressions(&input, "number");
    for x in ["a", "b", "key-3", "unknown"] {
        let f = object_feature(json!({"x":x}));
        let ctx = EvalContext::new(&f);
        let expected = tree.try_evaluate(&ctx);
        for expr in [&ir, &vm] {
            assert!(same_result(&expr.try_evaluate(&ctx), &expected));
        }
    }
}

#[test]
fn large_match_lookup_returns_typed_constants() {
    let labels: Vec<_> = (10..100).collect();
    for (ty, selected, other, fallback) in [
        ("color", json!("#e3b24580"), json!("#3478f100"), json!("#abc")),
        ("string", json!("station"), json!("terminal"), json!("unknown")),
        ("boolean", json!(true), json!(false), json!(true)),
    ] {
        let input = json!(["match", ["get", "x"], labels, selected, 1, other, fallback]);
        let [tree, ir, vm] = expressions(&input, ty);
        assert!(matches!(vm.compiled.as_ref().unwrap().function.code, Code::Bytecode(_)));
        for props in [json!({"x":10}), json!({"x":99}), json!({"x":1}), json!({"x":100}), json!({"x":"10"}), json!({})]
        {
            for f in [object_feature(props.clone()), feature(props)] {
                let ctx = EvalContext::new(&f);
                let expected = tree.try_evaluate(&ctx);
                for expr in [&ir, &vm] {
                    let actual = expr.try_evaluate(&ctx);
                    assert!(same_result(&actual, &expected), "{ty}: {actual:?} vs {expected:?}");
                }
            }
        }
    }
}

#[test]
fn numeric_match_uses_lookup_from_eight_constant_labels() {
    for (count, dynamic) in [(7, false), (8, false), (64, false), (8, true)] {
        let labels: Vec<_> = (1..count).rev().map(|i| i * 100).collect();
        let hit = if dynamic { json!(["number", ["get", "y"]]) } else { json!(2) };
        let input = json!(["match", ["get", "x"], labels, hit, 0, -0.0, -1]);
        let [tree, ir, vm] = expressions(&input, "number");
        let Code::Tree(ops, ..) = &ir.compiled.as_ref().unwrap().function.code else { unreachable!() };
        assert_eq!(ops.iter().any(|op| matches!(op, Op::Lookup(..))), count >= 8 && !dynamic);
        assert!(vm_instructions(&vm).is_some());
        for x in [json!(-0.0), json!(100), json!((count - 1) * 100), json!(100.5), json!("100"), json!(null)] {
            let f = feature(json!({"x":x, "y":42}));
            let ctx = EvalContext::new(&f);
            let expected = tree.try_evaluate(&ctx);
            for expr in [&ir, &vm] {
                assert!(same_result(&expr.try_evaluate(&ctx), &expected));
            }
        }
    }
}

#[test]
fn large_numeric_match_uses_lookup_in_a_zoom_curve() {
    let mut lookup = json!(["match", ["get", "x"], 0, -0.0, -1, 4.0]);
    lookup.as_array_mut().unwrap().extend([json!((1..=112).collect::<Vec<_>>()), json!(8.0), json!(3.0)]);
    let input = json!([
        "let",
        "n",
        lookup,
        ["interpolate", ["linear"], ["zoom"], 13, ["var", "n"], 17, ["*", 2, ["var", "n"]]]
    ]);
    let [tree, ir, vm] = expressions(&input, "number");
    assert!(matches!(vm.compiled.as_ref().unwrap().function.code, Code::Bytecode(_)));
    let negative_zero = object_feature(json!({"x": -0.0}));
    let mut nan = Object::default();
    nan.insert("x".into(), Value::Number(f64::NAN));
    for f in [
        negative_zero,
        object_feature(json!({"x":0})),
        feature(json!({"x":-1})),
        feature(json!({"x":112})),
        feature(json!({"x":113})),
        feature(json!({"x":1.5})),
        feature(json!({"x":"5"})),
        feature(json!({"x":null})),
        feature(json!({})),
        Feature { properties: Properties::Object(Arc::new(nan)), ..Default::default() },
    ] {
        for zoom in [12.0, 13.0, 15.25, 17.0, 18.0] {
            let prepared = vm.prepare_zoom(zoom);
            assert!(prepared.program.is_some());
            let ctx = EvalContext::at_zoom(zoom).with_feature(&f);
            let expected = tree.evaluate(&ctx).as_f64().unwrap().to_bits();
            assert_eq!(ir.evaluate(&ctx).as_f64().unwrap().to_bits(), expected);
            assert_eq!(vm.evaluate(&ctx).as_f64().unwrap().to_bits(), expected);
            assert_eq!(prepared.evaluate(&ctx).as_f64().unwrap().to_bits(), expected);
        }
    }
}

#[test]
fn scaled_interpolation_stops_share_work_without_reordering_arithmetic() {
    let labels: Vec<_> = (0..32).collect();
    let base = json!(["match", ["get", "kind"], labels, ["number", ["get", "width"]], -0.0]);
    for middle in [base.clone(), json!(["*", base, 1.25])] {
        check_scaled_stops(&base, &middle);
    }
}

fn check_scaled_stops(base: &Json, middle: &Json) {
    let input = json!([
        "interpolate",
        ["exponential", 1.2],
        ["zoom"],
        4,
        ["*", 0.5, base],
        9,
        middle,
        12,
        ["*", 3.2, base],
        16,
        ["*", 9, base],
        20,
        ["*", 72, base]
    ]);
    let [tree, ir, vm] = expressions(&input, "number");
    assert!(matches!(vm.compiled.as_ref().unwrap().function.code, Code::Bytecode(_)));
    for zoom in [3., 4., 7.25, 9., 11.5, 12., 14., 16., 19.9, 20., 21.] {
        let prepared = vm.prepare_zoom(zoom);
        for props in [
            json!({"kind":2,"width":0.1}),
            json!({"kind":31,"width":-0.0}),
            json!({"kind":1,"width":"bad"}),
            json!({"kind":32}),
            json!({}),
        ] {
            let f = feature(props);
            let ctx = EvalContext::at_zoom(zoom).with_feature(&f);
            let expected = tree.try_evaluate(&ctx);
            for actual in [ir.try_evaluate(&ctx), vm.try_evaluate(&ctx), prepared.try_evaluate(&ctx)] {
                assert!(same_result(&expected, &actual), "{zoom}: {expected:?} vs {actual:?}");
            }
        }
    }
}

#[test]
fn independent_curves_do_not_share_locals_or_hoist_conditional_guards() {
    let curve = |key: &str| {
        let term = json!(["number", ["get", key]]);
        json!(["interpolate", ["linear"], ["zoom"], 0, term, 10, ["*", 2, term]])
    };
    let lazy = json!(["case", ["has", "missing"], ["number", ["get", "missing"]], ["+", curve("x"), curve("y")]]);
    let [tree, ir, vm] = expressions(&lazy, "number");
    let f = feature(json!({"x":2,"y":7}));
    let ctx = EvalContext::at_zoom(5.).with_feature(&f);
    for expr in [&tree, &ir, &vm] {
        assert_eq!(expr.try_evaluate(&ctx).unwrap().as_f64(), Some(13.5));
    }
}

#[test]
fn scalar_conversions_and_sequences_match_the_tree_including_errors() {
    for input in [
        json!(["match", ["to-string", ["get", "v"]], "", 1, "2", 2, "true", 3, "other", 4, 5]),
        json!(["match", ["string", ["get", "v"]], "", 1, "2", 2, "true", 3, 5]),
        json!(["to-number", ["get", "v"], -7]),
        json!(["length", ["get", "v"]]),
        json!(["index-of", ["get", "v"], ["literal", ["2", 2, true, null, "2", 0]]]),
        json!(["case", ["has", "skip"], 7, ["length", ["get", "v"]]]),
    ] {
        let [tree, ir, vm] = expressions(&input, "number");
        assert!(vm_instructions(&vm).is_some());
        for data in [
            json!({}),
            json!({"v":null}),
            json!({"v":true}),
            json!({"v":-0.0}),
            json!({"v":2}),
            json!({"v":""}),
            json!({"v":"2"}),
            json!({"v":"🚊東京"}),
            json!({"v":"other"}),
            json!({"v":" 0x10 "}),
            json!({"v":[2]}),
            json!({"v":{}}),
            json!({"skip":true}),
        ] {
            for f in [feature(data.clone()), object_feature(data.clone())] {
                let ctx = EvalContext::new(&f);
                let expected = tree.try_evaluate(&ctx);
                for e in [&ir, &vm] {
                    assert!(same_result(&expected, &e.try_evaluate(&ctx)), "{input} {data}");
                }
            }
        }
    }
}

#[test]
fn changing_ids_never_reuse_a_dictionary_only_result() {
    use crate::plan::{FilterBatch, FilterPlan};
    let base = feature(json!({"k":"x"}));
    for input in [
        json!(["==", "$id", 2]),
        json!([">=", "$id", 2]),
        json!(["has", "$id"]),
        json!(["in", "$id", "a", "b"]),
        json!(["to-boolean", ["id"]]),
        json!(["all", ["==", ["get", "k"], "x"], ["==", ["id"], 2]]),
    ] {
        let expr = Arc::new(crate::compile_filter(&input, None).unwrap());
        assert!(vm_instructions(&expr).is_some(), "{input}");
        assert!(!FilterBatch::supports(&expr));
        assert!(expr.filter_inputs().is_none());
        let plan = FilterPlan::new(std::slice::from_ref(&expr));
        let mut scan = expr.scan();
        for id in [
            None,
            Some(Value::Number(2.)),
            Some(Value::from("a")),
            Some(Value::Null),
            Some(Value::Number(1.)),
            Some(Value::Number(2.)),
        ] {
            let f = Feature { id, properties: base.properties.clone(), ..Default::default() };
            let ctx = EvalContext::at_zoom(12.).with_feature(&f);
            let expected = expr.eval_tree(&ctx).unwrap();
            assert!(same_value(&expected, &scan.evaluate(&ctx)), "{input}");
            let mut result = [false];
            plan.evaluate(&ctx, &mut result).unwrap();
            assert_eq!(result[0], expected.is_truthy(), "{input}");
        }
    }
}

#[test]
fn primitive_type_tests_agree_with_the_tree_for_every_subset() {
    let names = ["null", "number", "boolean", "string"];
    let ty = json!(["typeof", ["get", "x"]]);
    let check = |input: Json| {
        let [tree, ir, vm] = expressions(&input, "boolean");
        let instructions = vm_instructions(&vm).expect("primitive type test must compile");
        for data in [
            json!({}),
            json!({"x":null}),
            json!({"x":0}),
            json!({"x":false}),
            json!({"x":""}),
            json!({"x":[]}),
            json!({"x":{}}),
        ] {
            for f in [object_feature(data.clone()), feature(data.clone())] {
                let ctx = EvalContext::new(&f);
                let expected = tree.try_evaluate(&ctx).unwrap();
                for e in [&ir, &vm] {
                    // Evaluate the program directly so a fallback cannot hide a failed guard.
                    let actual = e.compiled.as_ref().unwrap().eval(&ctx).unwrap();
                    assert!(same_value(&actual, &expected), "{input} on {data}: {actual:?} vs {expected:?}");
                }
            }
        }
        instructions
    };
    let mut sizes = Vec::new();
    for mask in 0..1 << names.len() {
        let selected: Vec<_> = names.iter().enumerate().filter(|(i, _)| mask & (1 << i) != 0).map(|(_, n)| n).collect();
        sizes.push(check(json!(["in", ty, ["literal", selected]])));
    }
    check(json!(["in", ty, ["literal", ["boolean", 1, "null", "boolean"]]]));
    for (i, name) in names.into_iter().enumerate() {
        // A singleton membership test needs no branch around the comparison.
        let size = sizes[1 << i];
        assert_eq!(check(json!(["==", ty, name])), size, "{name}");
        assert_eq!(check(json!(["==", name, ty])), size, "{name}");
        check(json!(["!=", ty, name]));
        check(json!(["!=", name, ty]));
    }
}

#[test]
fn typeof_prefix_membership_uses_one_upper_bound() {
    let names = ["null", "number", "boolean", "string"];
    let mut size = None;
    for end in 2..=names.len() {
        let input = json!(["in", ["typeof", ["get", "x"]], ["literal", &names[..end]]]);
        let [tree, ir, vm] = expressions(&input, "boolean");
        let instructions = vm_instructions(&vm).unwrap();
        // The full set already compiles to a single comparison.
        assert_eq!(*size.get_or_insert(instructions), instructions, "{input}");
        for data in [
            json!({}),
            json!({"x": null}),
            json!({"x": 0}),
            json!({"x": false}),
            json!({"x": ""}),
            json!({"x": []}),
            json!({"x": {}}),
        ] {
            for f in [object_feature(data.clone()), feature(data.clone())] {
                let ctx = EvalContext::new(&f);
                let expected = tree.try_evaluate(&ctx).unwrap();
                for e in [&ir, &vm] {
                    let actual = e.compiled.as_ref().unwrap().eval(&ctx).unwrap();
                    assert!(same_value(&actual, &expected), "{input} {data}");
                }
            }
        }
    }
}

#[test]
fn typeof_in_rejects_non_primitive_names_and_compiles_migrated_filters() {
    let other = compile_expression(
        &json!(["in", ["typeof", ["get", "x"]], ["literal", ["object", "string"]]]),
        &json!({"type":"boolean"}),
        None,
    )
    .unwrap();
    assert_eq!(other.explain().execution, ExecutionPath::Interpreted);
    for (data, expected) in [(json!({"x":{}}), true), (json!({"x":[]}), false), (json!({"x":"a"}), true)] {
        let f = object_feature(data);
        assert!(same_value(&other.evaluate(&EvalContext::new(&f)), &Value::Bool(expected)));
    }

    let mut style = json!({
        "version": 8,
        "sources": {},
        "layers": [
            {"id": "a", "type": "line", "filter": ["in", "class", "stream", "canal"]},
            {"id": "b", "type": "line", "filter": ["!in", "class", "stream", "canal"]}
        ]
    });
    crate::style::migrate(&mut style);
    let doc = crate::style::Style::parse_lenient(style);
    for layer in doc.layers() {
        let filter = layer.filter().unwrap();
        assert_eq!(filter.explain().execution, ExecutionPath::Compiled, "{}", layer.id());
        assert!(crate::plan::FilterBatch::supports(filter), "{}", layer.id());
        for data in
            [json!({}), json!({"class": null}), json!({"class": "stream"}), json!({"class": []}), json!({"class": {}})]
        {
            let f = object_feature(data);
            let ctx = EvalContext::new(&f);
            assert!(same_value(&filter.evaluate(&ctx), &filter.eval_tree(&ctx).unwrap()));
        }
    }
}

#[test]
fn filter_batch_factors_shared_prefix_before_tight_budget_and_caps_order_strings() {
    use crate::plan::FilterBatch;

    // Each filter shares a heavy outer condition; together unfactored IR exceeds MAX_OPS,
    // but after `factor()` all 12 fit comfortably in one batch.
    let classes = ["motorway", "trunk", "primary", "secondary", "tertiary", "minor", "service", "track", "path"];
    let filters: Vec<_> = (0..12)
        .map(|i| {
            crate::compile_filter(
                &json!([
                    "all",
                    ["in", ["get", "class"], ["literal", classes]],
                    ["!=", ["get", "brunnel"], "tunnel"],
                    ["==", ["get", "ramp"], 0],
                    ["==", ["get", "rank"], i]
                ]),
                None,
            )
            .unwrap()
        })
        .collect();
    let refs: Vec<_> = filters.iter().collect();
    let batches = FilterBatch::compile(&refs);
    assert_eq!(batches.len(), 1);
    assert_eq!(batches[0].0, 0..12);
    for data in [
        json!({"class": "primary", "brunnel": "bridge", "ramp": 0, "rank": 7}),
        json!({"class": "primary", "brunnel": "tunnel", "ramp": 0, "rank": 7}),
        json!({"class": "other", "brunnel": "bridge", "ramp": 0, "rank": 7}),
    ] {
        let f = feature(data);
        let ctx = EvalContext::new(&f);
        let mask = batches[0].1.evaluate(12., GeometryType::LineString, &f.properties);
        for (slot, filter) in batches[0].1.slots().zip(&filters) {
            assert_eq!(mask.get(slot), Some(filter.eval_tree(&ctx).unwrap().is_truthy()));
        }
    }

    // More than 256 distinct string-ordering literals across a batch must split cleanly instead of panicking.
    let ordered: Vec<_> = (0..20)
        .map(|i| {
            let mut clauses = vec![json!("any")];
            for j in 0..16 {
                clauses.push(json!([">", ["string", ["get", "name"]], format!("k{:03}_{:02}", i, j)]));
            }
            crate::compile_filter(&json!(clauses), None).unwrap()
        })
        .collect();
    let refs: Vec<_> = ordered.iter().collect();
    let batches = FilterBatch::compile(&refs);
    assert!(!batches.is_empty());
    let f = feature(json!({"name": "k010_05"}));
    let ctx = EvalContext::new(&f);
    for (range, batch) in &batches {
        let mask = batch.evaluate(12., GeometryType::LineString, &f.properties);
        for (slot, filter) in batch.slots().zip(&ordered[range.clone()]) {
            assert_eq!(mask.get(slot), Some(filter.eval_tree(&ctx).unwrap().is_truthy()));
        }
    }
}

#[test]
fn multi_arm_select_match_deduplicates_shared_arms_and_fallback() {
    let nested = |a: f64, b: f64| json!(["match", ["get", "service"], ["siding", "spur", "yard"], a, b]);
    let stop = |k: f64| {
        json!([
            "match",
            ["get", "subclass"],
            ["rail", "preserved", "narrow_gauge", "subway"],
            nested(0.375 * k, 0.75 * k),
            "monorail",
            nested(0.3 * k, 0.6 * k),
            nested(0.25 * k, 0.5 * k)
        ])
    };
    let expr = compile_expression(
        &json!(["interpolate", ["exponential", 1.2], ["zoom"], 8, stop(1.), 12, stop(4.), 20, stop(16.)]),
        &json!({"type": "number"}),
        None,
    )
    .unwrap();
    // Deduplicating shared multi-label arms and non-constant fallback keeps the
    // full 3-stop composite expression under MAX_OPS even before zoom specialization.
    assert_eq!(expr.explain().execution, ExecutionPath::Compiled);
    for data in [
        json!({}),
        json!({"subclass": null, "service": "yard"}),
        json!({"subclass": 42, "service": "siding"}),
        json!({"subclass": "rail", "service": "siding"}),
        json!({"subclass": "subway", "service": "main"}),
        json!({"subclass": "monorail", "service": "spur"}),
        json!({"subclass": "monorail"}),
        json!({"subclass": "tram", "service": "yard"}),
        json!({"subclass": "tram", "service": "other"}),
    ] {
        for f in [feature(data.clone()), object_feature(data.clone())] {
            for zoom in [6., 8., 10., 12., 14., 20., 22.] {
                let ctx = EvalContext::at_zoom(zoom).with_feature(&f);
                assert!(same_value(&expr.evaluate(&ctx), &expr.eval_tree(&ctx).unwrap()), "{data} z={zoom}");
            }
        }
    }
}

#[test]
#[cfg(feature = "internal-testing")]
fn supported_script_paint_verification_queries_the_host_once_per_sample() {
    let expr = compile_expression(
        &json!(["case", ["is-supported-script", ["get", "name"]], 20, 10]),
        &json!({"type": "number"}),
        None,
    )
    .unwrap();
    let prepared = expr.prepare_zoom(3.);
    let f = feature(json!({"name":"label"}));
    let calls = core::sync::atomic::AtomicUsize::new(0);
    let check = |s: &str| {
        assert_eq!(s, "label");
        calls.fetch_add(1, core::sync::atomic::Ordering::Relaxed) == 0
    };
    let env = crate::Environment::at_zoom(3.).with_supported_script(&check);
    let ctx = env.context().with_feature(&f);
    let mut bindings = crate::scan::PreparedBindings::default();
    for expected in [20., 10.] {
        let Some(PaintSample::Number(value)) = prepared.paint_sample(&ctx, &mut bindings) else {
            panic!("expected a compiled paint sample");
        };
        assert_eq!(value, expected);
    }
    assert_eq!(calls.load(core::sync::atomic::Ordering::Relaxed), 2);
}

#[test]
fn supported_script_repeated_inputs_keep_occurrences_in_order() {
    let f = feature(json!({"name": "same"}));
    let calls = core::sync::atomic::AtomicUsize::new(0);
    let check = |s: &str| {
        assert_eq!(s, "same");
        calls.fetch_add(1, core::sync::atomic::Ordering::Relaxed) == 0
    };
    let env = crate::Environment::default().with_supported_script(&check);
    let input = json!(["==", ["is-supported-script", ["get", "name"]], ["is-supported-script", ["get", "name"]]]);
    let expr = compile_expression(&input, &json!({"type":"boolean"}), None).unwrap();
    let result = expr.try_evaluate(&env.context().with_feature(&f)).unwrap();
    assert_eq!(calls.load(core::sync::atomic::Ordering::Relaxed), 2);
    assert_eq!(result.as_bool(), Some(false));
}

#[test]
fn supported_script_does_not_run_after_an_earlier_error() {
    let f = feature(json!({}));
    let calls = core::sync::atomic::AtomicUsize::new(0);
    let check = |_: &str| {
        calls.fetch_add(1, core::sync::atomic::Ordering::Relaxed);
        true
    };
    let env = crate::Environment::default().with_supported_script(&check);
    let input = json!(["==", ["boolean", ["get", "missing"]], ["is-supported-script", "never"]]);
    let expr = compile_expression(&input, &json!({"type":"boolean"}), None).unwrap();
    assert!(expr.try_evaluate(&env.context().with_feature(&f)).is_err());
    assert_eq!(calls.load(core::sync::atomic::Ordering::Relaxed), 0);
}

#[test]
fn supported_script_does_not_repeat_on_a_failed_guard() {
    let f = feature(json!({}));
    let calls = core::sync::atomic::AtomicUsize::new(0);
    let check = |_: &str| calls.fetch_add(1, core::sync::atomic::Ordering::Relaxed) == 0;
    let env = crate::Environment::default().with_supported_script(&check);
    let input = json!(["case", ["is-supported-script", "once"], ["number", ["get", "missing"]], 10]);
    let expr = compile_expression(&input, &json!({"type":"number"}), None).unwrap();
    let result = expr.try_evaluate(&env.context().with_feature(&f));
    assert_eq!(calls.load(core::sync::atomic::Ordering::Relaxed), 1);
    assert!(result.is_err());
}

#[test]
fn supported_script_compiles_unconditional_checks_and_keeps_conditional_callbacks_lazy() {
    let compiled_cases = [
        ("boolean", json!(["is-supported-script", ["get", "name"]]), None),
        ("boolean", json!(["!", ["is-supported-script", ["get", "name"]]]), None),
        ("boolean", json!(["is-supported-script", ["to-string", ["get", "name"]]]), None),
        ("boolean", json!(["is-supported-script", "東京"]), None),
        ("boolean", json!(["is-supported-script", ["global-state", "label"]]), None),
        (
            "boolean",
            json!(["is-supported-script", ["global-state", "label"]]),
            Some(crate::GlobalState::from_values(&json!({"label": "東京"})).unwrap()),
        ),
        ("number", json!(["case", ["is-supported-script", ["get", "name"]], 20, 10]), None),
        ("color", json!(["case", ["is-supported-script", ["get", "name"]], "#ff0000", "#0000ff"]), None),
        ("boolean", json!(["all", ["is-supported-script", ["get", "name"]], ["==", ["get", "kind"], "city"]]), None),
    ];
    let allow_cjk = |s: &str| !s.contains('अ');
    let reject_all = |_: &str| false;
    let globals_ok = crate::GlobalState::from_values(&json!({"label": "東京"})).unwrap();
    let globals_bad = crate::GlobalState::from_values(&json!({"label": "अ"})).unwrap();
    let globals_num = crate::GlobalState::from_values(&json!({"label": 42})).unwrap();

    for (ty, input, bound) in &compiled_cases {
        let expr = compile_expression(input, &json!({"type": ty}), bound.as_ref()).unwrap();
        assert_eq!(expr.explain().execution, ExecutionPath::Compiled, "{input}");
        for data in [
            json!({}),
            json!({"name": null, "kind": "city"}),
            json!({"name": 123, "kind": "city"}),
            json!({"name": true, "kind": "city"}),
            json!({"name": ["a"], "kind": "city"}),
            json!({"name": "東京", "kind": "city"}),
            json!({"name": "अ", "kind": "city"}),
            json!({"name": "東京", "kind": "town"}),
        ] {
            for f in [feature(data.clone()), object_feature(data.clone())] {
                for gs in [None, Some(&globals_ok), Some(&globals_bad), Some(&globals_num)] {
                    for check in [
                        None,
                        Some(&allow_cjk as &(dyn Fn(&str) -> bool + Sync)),
                        Some(&reject_all as &(dyn Fn(&str) -> bool + Sync)),
                    ] {
                        let mut env = crate::Environment::default();
                        if let Some(g) = gs {
                            env = env.with_global_state(g.clone());
                        }
                        if let Some(c) = check {
                            env = env.with_supported_script(c);
                        }
                        let ctx = env.context().with_feature(&f);
                        let actual = expr.try_evaluate(&ctx);
                        let expected = expr.eval_tree(&ctx);
                        match (&actual, &expected) {
                            (Ok(a), Ok(b)) => assert!(same_value(a, b), "{input} {data}: {a:?} vs {b:?}"),
                            (Err(a), Err(b)) => assert_eq!(a, b, "{input} {data}"),
                            _ => panic!("{input} {data}: {actual:?} vs {expected:?}"),
                        }
                    }
                }
            }
        }
        // Literal and global-state checks also work without a feature.
        if input == &json!(["is-supported-script", "東京"]) {
            let env_false = crate::Environment::default().with_supported_script(&reject_all);
            assert_eq!(expr.evaluate(&crate::Environment::default().context()).as_bool(), Some(true));
            assert_eq!(expr.evaluate(&env_false.context()).as_bool(), Some(false));
        }
    }

    // Conditionally reached `is-supported-script` stays on the tree so host callbacks
    // are never invoked on untaken branches.
    let calls = core::sync::atomic::AtomicUsize::new(0);
    let strict = |s: &str| {
        calls.fetch_add(1, core::sync::atomic::Ordering::Relaxed);
        assert_ne!(s, "never");
        true
    };
    for input in [
        json!(["all", ["==", ["get", "ok"], true], ["is-supported-script", ["get", "name"]]]),
        json!(["case", ["==", ["get", "ok"], true], ["is-supported-script", "never"], false]),
    ] {
        let expr = compile_expression(&input, &json!({"type": "boolean"}), None).unwrap();
        assert_eq!(expr.explain().execution, ExecutionPath::Interpreted, "{input}");
        let f = feature(json!({"ok": false, "name": "never"}));
        let env = crate::Environment::default().with_supported_script(&strict);
        let ctx = env.context().with_feature(&f);
        assert_eq!(expr.evaluate(&ctx).as_bool(), Some(false));
        assert_eq!(
            calls.load(core::sync::atomic::Ordering::Relaxed),
            0,
            "callback must not run on skipped branch for {input}"
        );
    }

    #[cfg(feature = "archive")]
    {
        let style = crate::style::Style::parse(json!({
            "version": 8,
            "sources": {"s": {"type": "geojson", "data": "p.json"}},
            "layers": [{
                "id": "labels",
                "type": "symbol",
                "source": "s",
                "filter": ["is-supported-script", ["get", "name"]],
                "layout": {"text-size": ["case", ["is-supported-script", ["to-string", ["get", "name"]]], 20, 10]}
            }]
        }))
        .unwrap();
        let bytes = style.to_archive().unwrap().to_bytes().unwrap();
        let restored = crate::style::Style::from_archive(crate::archive::Archive::from_bytes(&bytes).unwrap()).unwrap();
        let layer = &restored.layers()[0];
        assert_eq!(layer.filter().unwrap().explain().execution, ExecutionPath::Compiled);
        let f_ok = feature(json!({"name": "東京"}));
        let f_bad = feature(json!({"name": "अ"}));
        let env = crate::Environment::default().with_supported_script(&allow_cjk);
        assert!(layer.filter().unwrap().evaluate(&env.context().with_feature(&f_ok)).is_truthy());
        assert!(!layer.filter().unwrap().evaluate(&env.context().with_feature(&f_bad)).is_truthy());
    }
}

#[test]
fn equality_over_case_match_coalesce_and_asserted_string() {
    let inputs = [
        // Case mixing literal and get produces Node::Assertion(Type::String) on the get arm.
        json!(["==", ["case", ["has", "a"], "x", ["has", "b"], ["get", "c"], "y"], "x"]),
        json!(["!=", ["case", ["has", "a"], "x", ["has", "b"], ["get", "c"], "y"], "y"]),
        json!(["==", ["match", ["get", "k"], ["p", "q"], "hit", "r", ["get", "c"], "miss"], "hit"]),
        json!(["!=", ["match", ["get", "k"], "p", "hit", "miss"], "miss"]),
        json!(["==", ["coalesce", ["get", "c"], ["get", "d"], "z"], "z"]),
        json!(["!=", ["coalesce", ["get", "c"], ["get", "d"], "z"], "z"]),
        json!(["==", ["string", ["get", "c"]], "x"]),
        json!(["!=", ["string", ["get", "c"]], "x"]),
        json!(["!", ["==", ["string", ["get", "c"]], "x"]]),
        json!(["all", ["has", "b"], ["==", ["case", ["has", "a"], "x", ["get", "c"]], "x"]]),
    ];
    let samples = [
        json!({}),
        json!({"a": 1}),
        json!({"b": true, "c": "x"}),
        json!({"b": true, "c": "y"}),
        json!({"b": true, "c": 42}),
        json!({"b": true, "c": null}),
        json!({"b": true, "c": [1]}),
        json!({"k": "p"}),
        json!({"k": "r", "c": "hit"}),
        json!({"k": "r", "c": 99}),
        json!({"k": "other", "d": "z"}),
        json!({"c": null, "d": "x"}),
        json!({"c": "z"}),
    ];
    let mut filters = Vec::new();
    for input in &inputs {
        let [tree, ir, vm] = expressions(input, "boolean");
        assert!(vm_instructions(&vm).is_some(), "expected VM bytecode for {input}");
        for data in &samples {
            for f in [feature(data.clone()), object_feature(data.clone())] {
                let ctx = EvalContext::new(&f);
                let expected = tree.try_evaluate(&ctx);
                for expr in [&ir, &vm] {
                    assert!(same_result(&expr.try_evaluate(&ctx), &expected), "{input} {data}");
                }
            }
        }
        filters.push(crate::compile_filter(input, None).unwrap());
    }
    let refs: Vec<_> = filters.iter().collect();
    let batches = fused::FilterBatch::compile(&refs);
    assert!(!batches.is_empty());
    for data in &samples {
        let f = feature(data.clone());
        let ctx = EvalContext::new(&f);
        for (range, batch) in &batches {
            let mask = batch.evaluate(10., GeometryType::Point, &f.properties);
            for (slot, filter) in batch.slots().zip(&filters[range.clone()]) {
                assert_eq!(
                    mask.get(slot),
                    Some(filter.eval_tree(&ctx).is_ok_and(|v| v.is_truthy())),
                    "{data} slot {slot:?}"
                );
            }
        }
    }
}

#[test]
fn large_match_with_dynamic_arms_uses_lookup_dispatch() {
    let labels_a: Vec<_> = (0..40).map(|i| format!("a{i}")).collect();
    let labels_b: Vec<_> = (0..40).map(|i| format!("b{i}")).collect();
    let labels_c: Vec<_> = (0..20).map(|i| format!("c{i}")).collect();
    // Single dynamic arm with >32 string labels (uses boolean Lookup without Bind).
    let single = json!(["match", ["get", "kind"], labels_a, ["<=", ["get", "rank"], 5], false]);
    // Multi-arm dynamic match nested inside another multi-arm dynamic match (exercises nested Op::Bind).
    let nested = json!([
        "match",
        ["get", "kind"],
        labels_a,
        [
            "match",
            ["get", "sub"],
            labels_c,
            ["+", ["number", ["get", "v"], 1], 10],
            "x",
            20,
            ["number", ["get", "v"], 0]
        ],
        labels_b,
        ["*", ["number", ["get", "v"], 2], 3],
        -1
    ]);
    // Boolean multi-arm dynamic match in a filter (exercises Op::Bind in bytecode::Emitter::branch).
    let filter_multi = json!([
        "all",
        ["has", "kind"],
        [
            "match",
            ["get", "kind"],
            labels_a,
            ["<=", ["number", ["get", "rank"], 99], 5],
            labels_b,
            [">=", ["number", ["get", "rank"], 0], 10],
            false
        ]
    ]);
    for (input, ty) in [(&single, "boolean"), (&nested, "number"), (&filter_multi, "boolean")] {
        let [tree, ir, vm] = expressions(input, ty);
        assert!(vm_instructions(&vm).is_some(), "expected VM bytecode for {input}");
        let Code::Tree(ops, ..) = &ir.compiled.as_ref().unwrap().function.code else { unreachable!() };
        assert!(ops.iter().any(|op| matches!(op, Op::Lookup(..))), "expected Op::Lookup for {input}");
        for data in [
            json!({}),
            json!({"kind": "a0", "sub": "c0", "v": 4, "rank": 3}),
            json!({"kind": "a39", "sub": "x", "v": 4, "rank": 6}),
            json!({"kind": "a15", "sub": "other", "v": 7, "rank": "bad"}),
            json!({"kind": "b0", "v": 5, "rank": 10}),
            json!({"kind": "b39", "rank": 2}),
            json!({"kind": "other", "rank": 1}),
            json!({"kind": 123, "rank": 1}),
        ] {
            for f in [feature(data.clone()), object_feature(data.clone())] {
                let ctx = EvalContext::new(&f);
                let expected = tree.try_evaluate(&ctx);
                for expr in [&ir, &vm] {
                    assert!(same_result(&expr.try_evaluate(&ctx), &expected), "{ty} {data}");
                }
            }
        }
    }
    let compiled_single = crate::compile_filter(&single, None).unwrap();
    let compiled_filter = crate::compile_filter(&filter_multi, None).unwrap();
    let batches = fused::FilterBatch::compile(&[&compiled_single, &compiled_filter]);
    assert_eq!(batches.len(), 1);
    let slots: Vec<_> = batches[0].1.slots().collect();
    for data in [
        json!({"kind": "a0", "rank": 3}),
        json!({"kind": "a0", "rank": 9}),
        json!({"kind": "b12", "rank": 12}),
        json!({"kind": "b12", "rank": 2}),
        json!({"kind": "other", "rank": 3}),
    ] {
        let f = feature(data.clone());
        let ctx = EvalContext::new(&f);
        let mask = batches[0].1.evaluate(10., GeometryType::Point, &f.properties);
        assert_eq!(mask.get(slots[0]), Some(compiled_single.eval_tree(&ctx).is_ok_and(|v| v.is_truthy())), "{data}");
        assert_eq!(mask.get(slots[1]), Some(compiled_filter.eval_tree(&ctx).is_ok_and(|v| v.is_truthy())), "{data}");
    }
}

#[test]
fn match_with_case_and_match_inputs_and_coerced_string_eq() {
    let inputs = [
        (
            "number",
            json!([
                "match",
                [
                    "case",
                    ["match", ["geometry-type"], "LineString", true, false],
                    ["match", ["get", "kind"], ["a", "b"], "one", "c", "two", "none"],
                    "none"
                ],
                "one",
                ["-", 360, ["number", ["get", "angle"], 0]],
                0
            ]),
        ),
        (
            "boolean",
            json!([
                ">",
                [
                    "match",
                    ["case", ["==", ["get", "k"], "x"], "s1", ["has", "h"], ["get", "s"], "s2"],
                    ["s1", "s3"],
                    10,
                    ["number", ["get", "n"], 0]
                ],
                5
            ]),
        ),
        (
            "number",
            json!([
                "match",
                ["case", ["==", ["get", "k"], "x"], ["get", "a"], ["coalesce", ["get", "b"], ["get", "c"]]],
                "hit",
                1,
                "alt",
                2,
                0
            ]),
        ),
        ("boolean", json!(["==", ["to-string", ["get", "n"]], "42"])),
        ("boolean", json!(["==", ["to-string", ["string", ["match", ["get", "k"], "x", "hit", "miss"]]], "hit"])),
    ];
    let samples = [
        json!({}),
        json!({"kind": "a", "angle": 90, "k": "x", "a": "hit", "n": 42}),
        json!({"kind": "c", "angle": 45, "h": 1, "s": "s3", "b": "alt", "n": 3}),
        json!({"kind": "other", "h": 1, "s": 123, "c": "hit", "n": 8}),
        json!({"kind": "b", "s": "other", "n": null}),
        json!({"n": [1, 2]}),
    ];
    for (ty, input) in &inputs {
        let [tree, ir, vm] = expressions(input, ty);
        assert!(vm_instructions(&vm).is_some(), "expected VM bytecode for {input}");
        for data in &samples {
            for geom in [GeometryType::Point, GeometryType::LineString] {
                for mut f in [feature(data.clone()), object_feature(data.clone())] {
                    f.geometry_type = Some(geom);
                    let ctx = EvalContext::new(&f);
                    let expected = tree.try_evaluate(&ctx);
                    for expr in [&ir, &vm] {
                        assert!(same_result(&expr.try_evaluate(&ctx), &expected), "{input} {geom:?} {data}");
                    }
                }
            }
        }
    }
}

#[test]
fn compiled_image_names_match_the_tree() {
    let input = json!([
        "match",
        ["get", "kind"],
        "a",
        [
            "case",
            ["has", "id"],
            ["image", ["concat", "key-", ["to-string", ["get", "id"]], ["global-state", "suffix"]]],
            ["image", "missing"]
        ],
        ["image", ["concat", ["get", "name"]]]
    ]);
    let state = crate::GlobalState::from_values(&json!({"suffix":"-a"})).unwrap();
    let expr = compile_expression(&input, &json!({"type":"resolvedImage"}), None).unwrap();
    assert_eq!(backend(&expr), Backend::Label);
    for data in [
        json!({"kind":"a","id":42}),
        json!({"kind":"a","id":null}),
        json!({"kind":"a"}),
        json!({}),
        json!({"name":"dot"}),
    ] {
        for f in [feature(data.clone()), object_feature(data)] {
            let ctx = EvalContext::new(&f).with_global_state(state.clone());
            let got = dispatch_label(&expr, expr.label.as_ref().unwrap(), &ctx).unwrap().unwrap();
            let expected = expr.eval_tree(&ctx).unwrap();
            assert!(same_value(&got, &expected), "{got:?} vs {expected:?}");
        }
    }
}
