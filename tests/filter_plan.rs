use ml_style_vm::{
    EvalContext, Expression, Feature, Properties, TagTable, Value, compile_expression, compile_filter, plan::FilterPlan,
};
use serde_json::{Value as Json, json};
use std::sync::Arc;

fn filter(expression: Json) -> Expression {
    compile_filter(&expression, None).unwrap()
}

fn feature(props: Json) -> Feature {
    let Value::Object(values) = Value::from_json(&props) else { unreachable!() };
    Feature::new(Properties::Object(values))
}

// Saved work is visible only with internal-testing. Other builds check the public results.
fn evaluate(plan: &FilterPlan, ctx: &EvalContext, out: &mut [bool]) -> Option<usize> {
    #[cfg(feature = "internal-testing")]
    {
        let mut public = out.to_vec();
        plan.evaluate(ctx, &mut public).unwrap();
        let decided = plan.evaluate_counted(ctx, out).unwrap();
        assert_eq!(public, out);
        Some(decided)
    }
    #[cfg(not(feature = "internal-testing"))]
    {
        plan.evaluate(ctx, out).unwrap();
        None
    }
}

#[track_caller]
fn assert_decided(decided: Option<usize>, expected: usize) {
    if let Some(decided) = decided {
        assert_eq!(decided, expected);
    }
}

fn verify(plan: &FilterPlan, filters: &[Arc<Expression>], ctx: &mut EvalContext) -> Option<usize> {
    let mut actual = vec![true; filters.len()];
    let fast = evaluate(plan, ctx, &mut actual);
    let expected = filters.iter().map(|f| matches!(f.evaluate(ctx), Value::Bool(true))).collect::<Vec<_>>();
    assert_eq!(actual, expected, "at zoom {} on {:?}", ctx.globals().zoom, ctx.feature());
    fast
}

#[test]
fn script_support_receives_each_features_text_in_direct_and_planned_filters() {
    let asked = std::sync::Mutex::new(Vec::new());
    let ascii = |text: &str| {
        asked.lock().unwrap().push(text.to_owned());
        text.is_ascii()
    };
    let filters = [Arc::new(filter(json!(["is-supported-script", ["get", "name"]])))];
    let plan = FilterPlan::new(&filters);
    for (name, expected) in [("Tokyo", true), ("東京", false)] {
        let f = feature(json!({"name": name}));
        let ctx = EvalContext::new(&f).with_supported_script(&ascii);
        assert_eq!(filters[0].evaluate(&ctx).is_truthy(), expected);
        let mut out = [!expected];
        plan.evaluate(&ctx, &mut out).unwrap();
        assert_eq!(out, [expected]);
    }
    assert_eq!(*asked.lock().unwrap(), ["Tokyo", "Tokyo", "東京", "東京"]);
}

#[test]
fn scalar_keys_follow_strict_equality_across_storage_types() {
    use ml_style_vm::PropertyRef;
    use std::collections::HashSet;

    let values = [
        Value::Null,
        Value::Bool(false),
        Value::Bool(true),
        Value::Number(0.0),
        Value::Number(-0.0),
        Value::Number(1.0),
        Value::Number(f64::INFINITY),
        Value::Number(f64::NEG_INFINITY),
        Value::String("0".into()),
    ];
    for a in &values {
        let keys = HashSet::from([PropertyRef::from(a).equality_key().unwrap()]);
        for b in &values {
            assert_eq!(keys.contains(&PropertyRef::from(b).equality_key().unwrap()), a.strict_eq(b));
        }
        assert_eq!(
            keys.contains(&PropertyRef::from("0").equality_key().unwrap()),
            a.strict_eq(&Value::String("0".into()))
        );
    }
    assert!(PropertyRef::Number(f64::NAN).equality_key().is_none());
    for unsupported in [json!([]), json!({})] {
        assert!(PropertyRef::from(&Value::from_json(&unsupported)).equality_key().is_none());
    }
}

#[test]
fn equality_can_reject_candidates_without_proving_a_match() {
    let predicate = filter(json!(["all", ["==", ["get", "x"], 0], ["has", "y"]]));
    let required = predicate.filter_equality().unwrap();
    assert_eq!(required.key, "x");
    assert!(!required.exact);
    assert!(required.value.strict_eq(&Value::Number(-0.0)));
    assert!(!required.value.strict_eq(&Value::String("0".into())));
    let f = feature(json!({"x": -0.0}));
    assert!(!predicate.evaluate(&EvalContext::default().with_feature(&f)).is_truthy());
}

#[test]
fn filter_result_reuse_preserves_presence_and_signed_zero() {
    let matches =
        |expr: &Expression, props| expr.evaluate(&EvalContext::default().with_feature(&feature(props))).is_truthy();
    let null = filter(json!(["==", ["get", "x"], null]));
    let has = filter(json!(["has", "x"]));
    assert!(null.filter_equality().unwrap().exact);
    assert!(matches(&null, json!({})));
    assert!(matches(&null, json!({"x": null})));
    assert_eq!(has.filter_inputs().unwrap().properties, [Arc::from("x")]);
    assert!(!matches(&has, json!({})));
    assert!(matches(&has, json!({"x": null})));

    let negative = filter(json!(["<", ["/", 1, ["number", ["get", "x"]]], 0]));
    assert_eq!(negative.filter_inputs().unwrap().properties, [Arc::from("x")]);
    assert!(!matches(&negative, json!({"x": 0.0})));
    assert!(matches(&negative, json!({"x": -0.0})));
}

#[test]
fn selected_steps_compile_even_with_unsupported_inactive_arms() {
    let a = filter(json!(["step", ["zoom"], [">", ["pitch"], 20], 12, ["has", "code"], 16, false]));
    let b =
        filter(json!(["all", ["has", "code"], ["step", ["zoom"], false, 14, ["==", ["get", "code"], 3], 17, true]]));
    let filters = [a, b].map(Arc::new);
    let plan = FilterPlan::new(&filters);
    assert_eq!(plan.scan(&ml_style_vm::Environment::at_zoom(15.)).zoom_range(), 14.0..16.0);
    let f = feature(json!({"code":3}));
    let mut ctx = EvalContext::default().with_feature(&f);
    ctx.set_globals(ctx.globals().clone().with_pitch(40.));
    for z in [11., 12., 14f64.next_down(), 14., 15.75, 16f64.next_down(), 16., 17., f64::NAN] {
        ctx.set_zoom(z);
        assert_decided(
            verify(&plan, &filters, &mut ctx),
            if !z.is_finite() {
                0
            } else if z < 12. {
                1
            } else {
                2
            },
        );
    }
    ctx.set_feature(None);
    ctx.set_zoom(15.);
    assert_decided(verify(&plan, &filters, &mut ctx), 0);
}

#[test]
fn dispatch_uses_necessary_conditions_anywhere_and_preserves_order() {
    let expressions = [
        filter(json!(["all", ["has", "a"], ["==", ["get", "kind"], 0]])),
        filter(json!(["==", "kind", "0"])),
        filter(json!(["any", ["==", ["get", "kind"], "other"], ["has", "b"]])),
        filter(json!(["==", false, ["get", "kind"]])),
        filter(json!(["==", ["get", "kind"], null])),
        filter(json!(["all", ["has", "kind"], ["==", ["get", "kind"], null]])),
        filter(json!(["all", ["==", ["get", "kind"], 0], ["==", ["get", "kind"], 2]])),
        filter(json!(["==", ["get", ["string", ["get", "attr"]]], "x"])),
        filter(json!(["==", ["get", "kind"], 0])),
    ];
    let filters = expressions.map(Arc::new);
    let plan = FilterPlan::new(&filters);
    #[cfg(feature = "internal-testing")]
    assert_eq!(plan.scan(&ml_style_vm::Environment::at_zoom(12.)).dispatch_key(), Some("kind"));
    for props in [
        json!({}),
        json!({"kind":null}),
        json!({"kind":"0","attr":"name","name":"x"}),
        json!({"kind":0,"a":null}),
        json!({"kind":-0.0}),
        json!({"kind":false,"b":1}),
        json!({"kind":1}),
        json!({"kind":"other"}),
        json!({"kind":[]}),
    ] {
        let f = feature(props);
        let mut ctx = EvalContext::default().with_feature(&f);
        assert!(verify(&plan, &filters, &mut ctx).is_none_or(|n| n >= 4));
    }
    // A repeated MVT key uses the last valid value.
    let table = TagTable::new(vec!["kind".into()], vec![Value::Number(0.), Value::from("0")], vec![0, 0, 0, 1, 0, 99]);
    let f = Feature::new(Properties::tags(Arc::new(table), 0..6));
    verify(&plan, &filters, &mut EvalContext::default().with_feature(&f));
}

#[test]
fn runtime_state_guard_failures_and_defaults_stay_local() {
    let stateful = json!(["==", ["get", "kind"], ["global-state", "target"]]);
    let expressions = [
        compile_filter(&stateful, None).unwrap(),
        compile_filter(&stateful, Some(&ml_style_vm::GlobalState::from_values(&json!({"target":"a"})).unwrap()))
            .unwrap(),
        compile_filter(&stateful, Some(&ml_style_vm::GlobalState::from_values(&json!({"target":"b"})).unwrap()))
            .unwrap(),
        filter(json!(["==", "kind", "c"])),
        filter(json!(["any", [">", ["number", ["get", "n"]], 0], true])),
        filter(json!(["has", "ok"])),
        compile_expression(
            &json!(["all", [">", ["number", ["get", "n"]], 0], false]),
            &json!({"type":"boolean","default":true}),
            None,
        )
        .unwrap(),
    ];
    let filters = expressions.map(Arc::new);
    let plan = FilterPlan::new(&filters);
    #[cfg(feature = "internal-testing")]
    assert_eq!(plan.scan(&ml_style_vm::Environment::at_zoom(12.)).dispatch_key(), Some("kind"));
    for props in [json!({"kind":"a","n":1}), json!({"kind":"b","n":"oops","ok":true}), json!({"kind":"c"})] {
        let f = feature(props);
        let mut ctx = EvalContext::default().with_feature(&f);
        for target in ["a", "b", "c"] {
            let Value::Object(state) = Value::from_json(&json!({"target": target})) else { unreachable!() };
            ctx = ctx.with_global_state(state.into());
            verify(&plan, &filters, &mut ctx);
        }
    }
}

#[test]
fn continuous_zoom_and_large_batches() {
    let expressions: Vec<_> =
        (0..75).map(|i| filter(json!(["all", [">=", ["zoom"], i % 4], ["has", format!("k{i}")]]))).collect();
    let filters: Vec<_> = expressions.into_iter().map(Arc::new).collect();
    let f = feature(json!({"k0":true,"k29":false,"k32":0,"k74":null}));
    let mut ctx = EvalContext::default().with_feature(&f);
    let plan = FilterPlan::new(&filters);
    for z in [2f64.next_down(), 2., 2f64.next_up(), 4., f64::NAN, f64::INFINITY, 5., 2.] {
        ctx.set_zoom(z);
        let mut scan = plan.scan(&ml_style_vm::Environment::at_zoom(17.).with_filter_zoom(z));
        let mut hits = vec![false; filters.len()];
        scan.evaluate(&f, &mut hits).unwrap();
        let n = verify(&plan, &filters, &mut ctx);
        assert_eq!(
            hits,
            filters.iter().map(|filter| matches!(filter.evaluate(&ctx), Value::Bool(true))).collect::<Vec<_>>()
        );
        assert!(n.is_none_or(|n| if z.is_finite() { n > 31 } else { n == 0 }));
        #[cfg(feature = "internal-testing")]
        {
            let mut counted = vec![false; filters.len()];
            assert_eq!(scan.evaluate_counted(&f, &mut counted).ok(), n);
            assert_eq!(counted, hits);
        }
        if z.is_finite() {
            assert_eq!(scan.zoom_range(), f64::NEG_INFINITY..f64::INFINITY);
        }
    }
    assert_decided(evaluate(&FilterPlan::new(&[]), &ctx, &mut []), 0);
}

#[test]
fn planned_batches_dispatch_step_filters() {
    let exprs = [0, 1, 2, 3, 4, 5].map(|i| {
        let rank = json!(["step", ["number", ["get", "x"]], 0, 2, 1, 5, 2, 10, 3, 15, 4]);
        filter(json!(["all", ["==", ["get", "kind"], i % 3], [(if i < 3 { ">" } else { "<" }), rank, 1]]))
    });
    let filters = exprs.map(Arc::new);
    let plan = FilterPlan::new(&filters);
    let f = feature(json!({"x":1,"kind":2}));
    let mut ctx = EvalContext::default().with_feature(&f);
    assert_decided(verify(&plan, &filters, &mut ctx), 6);
}

#[test]
fn plan_outlives_its_document_and_releases_filters() {
    let (plan, weak) = {
        let doc = ml_style_vm::style::Style::parse_lenient(json!({"version":8,"layers":[
            {"id":"a","type":"line","source":"v","filter":["step",["zoom"],false,12,["has","code"]]},
            {"id":"b","type":"line","source":"v","filter":["has","name"]}
        ]}));
        let filters: Vec<_> = doc.layers().iter().filter_map(|l| l.filter().cloned()).collect();
        (FilterPlan::new(&filters), Arc::downgrade(&filters[0]))
    };
    assert_eq!(weak.strong_count(), 1);
    let f = feature(json!({"code": 1}));
    let mut ctx = EvalContext::default().with_feature(&f);
    let mut out = [true; 2];
    for z in [15., 11., 12.] {
        ctx.set_zoom(z);
        plan.evaluate(&ctx, &mut out).unwrap();
        assert_eq!(out, [z >= 12., false]);
    }
    drop(plan);
    assert!(weak.upgrade().is_none());
}

#[test]
fn overlapping_lists_dispatch_once_and_keep_residual_checks() {
    let mut filters = Vec::new();
    for start in [0, 64, 200, 300] {
        let values: Vec<_> = (start..start + 80).collect();
        filters.push(Arc::new(filter(json!(["all", ["in", ["get", "code"], ["literal", values]], ["has", "ok"]]))));
    }
    filters.push(Arc::new(filter(json!(["==", ["get", "code"], 70]))));
    filters.push(Arc::new(filter(json!(["has", "other"]))));
    let plan = FilterPlan::new(&filters);
    #[cfg(feature = "internal-testing")]
    assert_eq!(plan.scan(&ml_style_vm::Environment::at_zoom(12.)).dispatch_key(), Some("code"));
    for code in [json!(70), json!(0), json!(214), json!(500), json!("70"), json!(null), json!([])] {
        for props in [json!({"code":code,"other":true}), json!({"code":code,"ok":false})] {
            let f = feature(props);
            let mut ctx = EvalContext::default().with_feature(&f);
            ctx.set_zoom(12.);
            verify(&plan, &filters, &mut ctx);
        }
    }
}

#[test]
fn camera_distance_changes_between_filter_evaluations() {
    let filters = [Arc::new(filter(json!(["<", ["distance-from-camera"], 1])))];
    let plan = FilterPlan::new(&filters);
    let f = feature(json!({}));
    let mut ctx = EvalContext::default().with_feature(&f);
    for distance in [0., 1., 2., 0.] {
        ctx.set_globals(ctx.globals().clone().with_distance_from_camera(distance));
        verify(&plan, &filters, &mut ctx);
    }
}

#[test]
fn legacy_null_checks_require_a_present_property() {
    let batch = [feature(json!({})), feature(json!({"x": null})), feature(json!({"x": 1}))];
    let cases = [
        (json!(["==", "x", null]), [false, true, false]),
        (json!(["!=", "x", null]), [true, false, true]),
        (json!(["in", "x", null, 1]), [false, true, true]),
        (json!(["!in", "x", null, 1]), [true, false, false]),
        (json!(["<=", "x", null]), [false, true, false]),
        (json!([">=", "x", null]), [false, true, false]),
        (json!(["==", ["get", "x"], null]), [true, true, false]),
    ];
    let filters = cases.each_ref().map(|(input, _)| Arc::new(filter(input.clone())));
    assert!(!filters[0].filter_equality().is_some_and(|e| e.exact));
    let plan = FilterPlan::new(&filters);
    let mut results = vec![false; batch.len() * filters.len()];
    plan.evaluate_many(&EvalContext::default(), &batch, &mut results).unwrap();
    for (i, f) in batch.iter().enumerate() {
        for (j, (input, expected)) in cases.iter().enumerate() {
            assert_eq!(filters[j].evaluate(&EvalContext::new(f)).is_truthy(), expected[i], "{input} feature {i}");
            assert_eq!(results[i * filters.len() + j], expected[i], "{input} feature {i}");
        }
    }
}

#[test]
fn missing_id_is_null_even_though_missing_properties_are_not() {
    let f = Feature::default();
    let ctx = EvalContext::new(&f);
    for (key, expected) in [("$id", true), ("missing", false)] {
        assert_eq!(filter(json!(["==", key, null])).evaluate(&ctx).is_truthy(), expected);
    }
}

#[test]
fn string_ordering_mirrored_operands_assertions_and_threshold_shifts() {
    let filters = [
        // Expression syntax with literal on both sides, covering all four mirrored operators
        // and explicit `["string", ["get", ...]]` assertions where non-string errors decide the filter.
        json!(["<", "m", ["get", "code"]]),
        json!(["<=", "m", ["get", "code"]]),
        json!([">", "m", ["get", "code"]]),
        json!([">=", "m", ["get", "code"]]),
        json!([">=", ["string", ["get", "code"]], "m"]),
        json!(["<", "m", ["string", ["get", "code"]]]),
        // Multiple literals inserted in descending order to exercise `Arena::shift_thresholds`,
        // plus UTF-16 code-unit order (`\u{1F600}` precedes `\u{E000}`).
        json!(["all", ["<", "code", "z"], [">=", "code", "m"], ["<=", "code", "y"]]),
        json!(["all", [">=", "code", "\u{1F600}"], ["<", "code", "\u{E000}"]]),
    ]
    .map(|input| Arc::new(filter(input)));
    let plan = FilterPlan::new(&filters);
    let any_filters = [
        json!(["any", [">", ["get", "code"], "z"], ["<", ["get", "code"], "a"], [">=", ["get", "code"], "m"]]),
        json!(["!", ["<", "m", ["get", "code"]]]),
    ]
    .map(|input| Arc::new(filter(input)));
    let any_plan = FilterPlan::new(&any_filters);
    let samples = [
        (json!({}), false),
        (json!({"code": null}), false),
        (json!({"code": 123}), false),
        (json!({"code": true}), false),
        (json!({"code": ""}), true),
        (json!({"code": "a"}), true),
        (json!({"code": "l"}), true),
        (json!({"code": "m"}), true),
        (json!({"code": "n"}), true),
        (json!({"code": "y"}), true),
        (json!({"code": "z"}), true),
        (json!({"code": "\u{1F600}"}), true),
        (json!({"code": "\u{E000}"}), true),
        (json!({"code": "\u{FFFF}"}), true),
    ];
    for (props, is_string) in samples {
        let f = feature(props);
        let mut ctx = EvalContext::default().with_feature(&f);
        assert_decided(verify(&plan, &filters, &mut ctx), filters.len());
        let any_compiled = verify(&any_plan, &any_filters, &mut ctx);
        assert_decided(any_compiled, if is_string { any_filters.len() } else { 0 });
        if !is_string {
            assert!(filters[0].try_evaluate(&ctx).is_err());
            assert!(filters[4].try_evaluate(&ctx).is_err());
        }
    }
}

#[test]
fn mixed_zoom_dispatch_uses_the_whole_step_interval() {
    let mut filters: Vec<_> = ["a", "b", "c", "d"]
        .map(|k| {
            Arc::new(filter(json!([
                "all",
                ["==", ["get", "kind"], k],
                ["step", ["zoom"], false, 10, ["<", ["zoom"], 10.5], 11, false]
            ])))
        })
        .into();
    filters.push(Arc::new(filter(json!([
        "case",
        ["<", ["zoom"], 10.5],
        ["==", ["get", "kind"], "a"],
        ["==", ["get", "kind"], "b"]
    ]))));
    filters.push(Arc::new(filter(json!([">", ["interpolate", ["linear"], ["zoom"], 10, 0, 11, 1], 0.25]))));
    let plan = FilterPlan::new(&filters);
    let table =
        Arc::new(TagTable::new(vec!["kind".into()], vec![Value::from("a"), Value::from("b")], vec![0, 0, 0, 1]));
    let features: Vec<_> = (0..40)
        .map(|i| {
            let start = (i % 2) * 2;
            Feature::new(Properties::tags(table.clone(), start..start + 2))
        })
        .collect();
    // The first bind makes the first four predicates false. They must still be
    // available when moving backwards past a threshold within the same step.
    for z in [10.75, 10., 10.25, 10.25_f64.next_up(), 10.5_f64.next_down(), 10.5, 11., 9.5, 10.2] {
        let env = ml_style_vm::Environment::at_zoom(16.).with_filter_zoom(z);
        let mut scan = plan.scan(&env);
        if (10.0..11.0).contains(&z) {
            assert_eq!(scan.zoom_range(), 10.0..11.0);
            #[cfg(feature = "internal-testing")]
            assert_eq!(scan.dispatch_key(), Some("kind"));
        }
        let mut rows = vec![false; features.len() * filters.len()];
        scan.evaluate_many(&features, &mut rows).unwrap();
        for (f, row) in features.iter().zip(rows.chunks(filters.len())) {
            let mut ctx = EvalContext::new(f);
            ctx.set_zoom(z);
            let expected: Vec<_> = filters.iter().map(|e| matches!(e.evaluate(&ctx), Value::Bool(true))).collect();
            assert_eq!(row, expected, "at {z}");
            verify(&plan, &filters, &mut ctx);
        }
    }
}

#[test]
fn shared_key_index_keeps_duplicate_names_and_program_local_slots() {
    use ml_style_vm::style::{Paint, Style};
    let doc = Style::parse_lenient(json!({"layers":[{"id":"roads","type":"line","paint":{
        "line-width":["number",["get","w"],0],"line-offset":["number",["get","offset"],0]
    }}]}));
    let props = doc.layers()[0].try_property_plan([Paint::LineWidth, Paint::LineOffset]).unwrap();
    let filters = FilterPlan::new(&[
        Arc::new(filter(json!(["has", "missing"]))),
        Arc::new(filter(json!(["==", ["get", "offset"], 7]))),
        Arc::new(filter(json!(["==", ["get", "w"], 3]))),
    ]);
    let env = ml_style_vm::Environment::at_zoom(12.);
    let mut fs = filters.scan(&env);
    let mut ps = props.scan(&env);
    for width in [63, 64, 65, 1024, 1025, 64] {
        let mut keys = vec![Arc::from("other"); width];
        keys[1] = Arc::from("offset");
        keys[2] = Arc::from("w");
        keys[width - 1] = Arc::from("w");
        let last = width as u32 - 1;
        let table = Arc::new(
            TagTable::new(
                keys,
                vec![Value::Number(3.), Value::Number(7.)],
                vec![2, 1, last, 0, 2, 99, 1, 1, last, 0, 2, 1, 1, 0, 9999, 0],
            )
            .with_key_index()
            .with_key_index(),
        );
        let features: Vec<_> = (0..64)
            .map(|i| {
                let start = i % 2 * 8;
                Feature::new(Properties::tags(table.clone(), start..start + 8))
            })
            .collect();
        let mut rows = vec![false; 3 * features.len()];
        fs.evaluate_many(&features, &mut rows).unwrap();
        for (i, f) in features.iter().enumerate() {
            let even = i % 2 == 0;
            let expected = [false, even, even];
            let mut out = [false; 3];
            fs.evaluate(f, &mut out).unwrap();
            assert_eq!(out, expected);
            assert_eq!(&rows[i * 3..i * 3 + 3], expected);
            let row = ps.evaluate(f).unwrap();
            assert_eq!(row[0].as_f64(), Some(if even { 3. } else { 7. }));
            assert_eq!(row[1].as_f64(), Some(if even { 7. } else { 3. }));
        }
    }
}

#[test]
fn greedy_batch_packing_handles_cap_overflow_order_strings_and_zoom_rebinds() {
    // 1. 20 filters reading distinct properties exceed CAP = 16 fields and must pack into
    //    batches cleanly without dropping neighbors at the overflow boundary.
    let mut filters: Vec<Arc<Expression>> =
        (0..20).map(|i| Arc::new(filter(json!(["==", ["get", format!("k{i}")], i as i64])))).collect();
    // Include string-ordering filters alongside the field-heavy predicates.
    filters.push(Arc::new(filter(json!(["<", ["string", ["get", "name"], ""], "m"]))));
    filters.push(Arc::new(filter(json!(["<", ["string", ["get", "name"], ""], "z"]))));
    // Include zoom-step filters alongside static filters to exercise `static_bounds` reuse
    // across multiple zoom intervals (z = 4, 8, 12, 16).
    filters.push(Arc::new(filter(json!([
        "all",
        [">=", ["zoom"], 10],
        ["!=", ["zoom"], 12],
        ["==", ["get", "k0"], 0]
    ]))));
    filters.push(Arc::new(filter(json!(["step", ["zoom"], false, 6, ["==", ["get", "k1"], 1], 14, false]))));

    let plan = FilterPlan::new(&filters);
    let mut props = ml_style_vm::Object::new();
    for i in 0..20 {
        if i % 2 == 0 {
            props.insert(format!("k{i}").into(), Value::Number(i as f64));
        }
    }
    props.insert("name".into(), Value::from("alpha"));
    let f = Feature::new(Properties::Object(Arc::new(props)));

    for z in [4.0, 6.0, 8.0, 10.0, 12.0, 14.0, 16.0] {
        let mut ctx = EvalContext::new(&f);
        ctx.set_zoom(z);
        verify(&plan, &filters, &mut ctx);
    }

    // Verify `Zooms::Many` (`!=` zoom) reports both disjoint ranges accurately.
    let ne_bounds = filters[22].filter_constraints(0.0..20.0);
    assert_eq!(ne_bounds.zoom_ranges().len(), 2);
    assert!(ne_bounds.may_match(11.0, &f.properties));
    assert!(!ne_bounds.may_match(12.0, &f.properties));
    assert!(ne_bounds.may_match(13.0, &f.properties));
}

#[test]
fn one_shot_evaluation_uses_the_filter_zoom_like_a_scan() {
    use ml_style_vm::Environment;
    let filters = [Arc::new(filter(json!([">=", ["zoom"], 12]))), Arc::new(filter(json!(["<", ["zoom"], 12])))];
    let plan = FilterPlan::new(&filters);
    let f = feature(json!({}));
    for (display, filter_zoom, expected) in
        [(14., 10., [false, true]), (10., 14., [true, false]), (14., 14., [true, false])]
    {
        let env = Environment::at_zoom(display).with_filter_zoom(filter_zoom);
        let mut scanned = [false; 2];
        plan.scan(&env).evaluate(&f, &mut scanned).unwrap();
        let ctx = EvalContext::from(&env).with_feature(&f);
        let mut once = [false; 2];
        plan.evaluate(&ctx, &mut once).unwrap();
        let mut many = [false; 2];
        plan.evaluate_many(&ctx, std::slice::from_ref(&f), &mut many).unwrap();
        assert_eq!((scanned, once, many), (expected, expected, expected), "display {display}, filter {filter_zoom}");
        // A compiled filter evaluated directly keeps the display zoom.
        assert_eq!(filters[0].evaluate(&ctx).is_truthy(), display >= 12.);
    }
}

#[test]
fn feature_state_survives_the_combined_builder() {
    let f = Feature::from_properties(match Value::from_json(&json!({"k": 1})) {
        Value::Object(o) => o,
        _ => unreachable!(),
    });
    let Value::Object(state) = Value::from_json(&json!({"hover": true})) else { unreachable!() };
    let read = compile_expression(&json!(["feature-state", "hover"]), &json!({"type": "boolean"}), None).unwrap();
    let get = compile_expression(&json!(["get", "k"]), &json!({"type": "number"}), None).unwrap();
    let ctx = EvalContext::default().with_feature_and_state(&f, &state);
    assert!(matches!(read.evaluate(&ctx), Value::Bool(true)));
    assert!(matches!(get.evaluate(&ctx), Value::Number(n) if n == 1.));
    // Selecting another feature clears the previous feature's state.
    let mut cleared = ctx.clone();
    cleared.set_feature(&f);
    assert!(!matches!(read.evaluate(&cleared), Value::Bool(true)));
}
