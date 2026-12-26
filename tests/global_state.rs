use ml_style_vm::{
    EvalContext, Feature, GlobalState, Object, Properties, Value,
    analysis::Dependencies,
    plan::FilterPlan,
    style::{CompiledLayers, Paint},
};
use serde_json::json;

#[test]
fn declarations_and_overrides_have_different_shapes() {
    let raw = json!({"scale":{"default":3},"other":{}});
    let defaults = GlobalState::from_declarations(&raw).unwrap();
    assert_eq!(defaults.values().get("scale").unwrap().as_f64(), Some(3.));
    assert!(matches!(defaults.values().get("other"), Some(Value::Null)));
    let values = GlobalState::from_values(&raw).unwrap();
    assert!(matches!(values.values().get("scale"), Some(Value::Object(_))));
    assert!(GlobalState::from_values(&json!([])).is_err());
    assert!(GlobalState::from_declarations(&json!({"scale":3})).is_err());
}

#[test]
fn replacing_global_overrides_preserves_the_feature_its_state_and_zoom() {
    let style = json!({"state":{"base":{"default":3}}, "layers":[{
        "id":"road", "type":"line", "paint":{
            "line-width":["+", ["number", ["global-state","base"]], ["number", ["feature-state","extra"], 0]]
        }
    }]});
    let (layers, issues) = CompiledLayers::compile(&style);
    assert!(issues.is_empty(), "{issues:?}");
    let mut width = layers[0].paint(Paint::LineWidth).scan();
    let road = Feature::default();
    let other = Feature::default();
    let state = Object::from_iter([("extra".into(), Value::Number(2.))]);
    let mut ctx = EvalContext::at_zoom(12.).with_feature_and_state(&road, &state);
    assert_eq!(width.evaluate(&ctx).as_f64(), Some(5.));
    ctx.set_global_state(GlobalState::default().with_value("base", 6.));
    assert_eq!(width.evaluate(&ctx).as_f64(), Some(8.));
    ctx.set_global_state(None);
    assert_eq!(width.evaluate(&ctx).as_f64(), Some(5.));
    assert!(std::ptr::eq(ctx.feature().unwrap(), &road));
    assert_eq!(ctx.globals().zoom, 12.);
    let ctx = ctx.with_feature(&other);
    assert!(ctx.feature_state().is_none());
    assert_eq!(width.evaluate(&ctx).as_f64(), Some(3.));
}

#[test]
fn prepared_properties_follow_actual_inputs_and_preserve_raw_errors() {
    let style = json!({"state":{"x":{"default":3}},"layers":[{
        "id":"road","type":"line","paint":{
            "line-offset":["step",["zoom"],7,10,["number",["global-state","x"]]]
        }
    }]});
    let layers = CompiledLayers::compile(&style).0;
    let offset = layers[0].paint(Paint::LineOffset);
    let mut ctx = EvalContext::at_zoom(12.);
    let mut original = offset.scan();
    for state in [Some(json!({"x":0})), Some(json!({"x":-0.0})), Some(json!({"x":null})), None] {
        ctx.set_global_state(state.map(|v| GlobalState::from_values(&v).unwrap()));
        let mut scan = offset.scan();
        for z in [12., 9., 12.] {
            ctx.set_zoom(z);
            let raw = |r: Result<Value, ml_style_vm::RuntimeError>| r.map(|v| v.as_f64().unwrap().to_bits());
            let expected = raw(offset.try_evaluate(&ctx));
            assert_eq!(raw(original.try_evaluate(&ctx)), expected);
            assert_eq!(raw(scan.try_evaluate(&ctx)), expected);
            assert!(scan.evaluate(&ctx).strict_eq(&offset.evaluate(&ctx)));
        }
    }
}

#[test]
fn style_respects_state_overrides_and_live_image_lookups() {
    let style = json!({"state":{"icon":{"default":"marker"}},"layers":[{
        "id":"icons","type":"symbol","layout":{"icon-image":["image",["string",["global-state","icon"]]]}
    }]});
    let doc = ml_style_vm::style::Style::parse_lenient(style);
    let available = std::sync::atomic::AtomicBool::new(false);
    let lookup = |name: &str| {
        assert_eq!(name, "other");
        available.load(std::sync::atomic::Ordering::Relaxed)
    };
    let ctx = EvalContext::at_zoom(12.)
        .with_image_lookup(&lookup)
        .with_global_state(GlobalState::from_values(&json!({"icon":"other"})).unwrap());
    let mut icon = doc.layers()[0].layout("icon-image").scan();
    for expected in [false, true] {
        available.store(expected, std::sync::atomic::Ordering::Relaxed);
        let Value::ResolvedImage(image) = icon.evaluate(&ctx) else { panic!() };
        assert_eq!(image.available, expected);
    }
}

#[test]
fn property_scan_tracks_state_snapshots_and_zoom_without_feature_tags() {
    let style = json!({"state":{"size":{"default":3}}, "layers":[{
        "id":"example","type":"line","paint":{
            "line-width":["step",["zoom"],0,5,["number",["global-state","size"],1]],
            "line-offset":["number",["global-state","offset"],2]
        }
    }]});
    let layers = CompiledLayers::compile(&style).0;
    let plan = layers[0].try_property_plan([Paint::LineWidth, Paint::LineOffset, Paint::LineWidth]).unwrap();
    let mut ctx = EvalContext::at_zoom(5.);
    for (state, zoom, width, offset) in [
        (None, 5., 3., 2.),
        (Some(json!({"size":9})), 5., 9., 2.),
        (Some(json!({"offset":4})), 4., 0., 4.),
        (Some(json!({"offset":4})), 5., 3., 4.),
        (Some(json!({"size":null,"offset":null})), 5., 3., 2.),
        (None, 5., 3., 2.),
    ] {
        ctx.set_zoom(zoom);
        let mut globals_input = ctx.globals().clone();
        globals_input.global_state = state.map(|v| GlobalState::from_values(&v).unwrap());
        ctx.set_globals(globals_input);
        let mut scan = plan.scan(ctx.environment());
        for _ in 0..2 {
            let row = scan.evaluate(None).unwrap();
            assert_eq!(row[0].as_f64(), Some(width));
            assert_eq!(row[1].as_f64(), Some(offset));
            assert_eq!(row[2].as_f64(), Some(width));
        }
    }
}

#[test]
fn null_overrides_read_the_declared_default_across_scans() {
    let style = json!({"state":{"scale":{"default":3},"kind":{"default":"road"}},
    "layers":[{"type":"line","id":"road",
      "filter":["==",["get","kind"],["global-state","kind"]],
      "paint":{
        "line-width":["interpolate",["linear"],["zoom"],0,["number",["get","w"]],10,["number",["global-state","scale"],1]],
        "line-offset":["number",["get","w"]],
        "line-gap-width":["number",["get","w"]],
        "line-blur":["number",["global-state","missing"],8]
    }}]});
    let (layers, issues) = CompiledLayers::compile(&style);
    assert!(issues.is_empty(), "{issues:?}");
    let layer = &layers[0];
    let filter = layer.filter().unwrap();
    let width = layer.paint(Paint::LineWidth);
    assert!(width.dependencies().contains(Dependencies::GLOBAL_STATE));
    assert!(filter.dependencies().contains(Dependencies::GLOBAL_STATE));
    let mut scan = width.scan();
    let properties = layer.try_property_plan([Paint::LineWidth]).unwrap();
    let plan = FilterPlan::new(std::slice::from_ref(filter));
    let Value::Object(props) = Value::from_json(&json!({"w":7,"kind":"road"})) else { unreachable!() };
    let feature = Feature::new(Properties::Object(props));
    for (state, expected, matches) in [
        (json!({}), 5., true),
        (json!({"scale":99}), 53., true),
        (json!({"kind":"rail"}), 5., false),
        (json!({"scale":null,"kind":null,"missing":null}), 5., true),
        (json!({"scale":null,"kind":"rail"}), 5., false),
        (json!({}), 5., true),
    ] {
        let ctx = EvalContext::at_zoom(5.)
            .with_feature(&feature)
            .with_global_state(GlobalState::from_values(&state).unwrap());
        let mut props_scan = properties.scan(ctx.environment());
        let mut filters = plan.scan(ctx.environment());
        assert_eq!(width.evaluate(&ctx).as_f64(), Some(expected));
        assert_eq!(scan.evaluate(&ctx).as_f64(), Some(expected));
        assert_eq!(props_scan.evaluate(&feature).unwrap()[0].as_f64(), Some(expected));
        assert!(matches!(filter.evaluate(&ctx), Value::Bool(b) if b == matches));
        let mut out = [!matches];
        filters.evaluate(&feature, &mut out).unwrap();
        assert_eq!(out, [matches]);
        out[0] = !matches;
        plan.evaluate_many(&ctx, std::slice::from_ref(&feature), &mut out).unwrap();
        assert_eq!(out, [matches]);
    }
}

#[test]
fn standalone_compilers_distinguish_declarations_from_object_values() {
    let input = json!({"vis":{"default":"none"}});
    let declarations = GlobalState::from_declarations(&input).unwrap();
    let values = GlobalState::from_values(&input).unwrap();
    let expr = json!(["global-state", "vis"]);
    let spec = json!({});
    let ctx = EvalContext::at_zoom(0.).with_global_state(values.clone());
    let read =
        |state| ml_style_vm::compile_expression(&expr, &spec, state).unwrap().try_evaluate(&ctx).unwrap().to_json();
    assert_eq!(read(Some(&declarations)), json!("none"));
    assert_eq!(read(Some(&values)), input["vis"]);
    assert_eq!(read(None), input["vis"]);
}

#[test]
fn shared_tag_rows_keep_each_filters_defaults_across_state_changes() {
    use ml_style_vm::TagTable;
    use std::sync::Arc;

    let filters = ["road", "rail"].map(|kind| {
        let style = json!({"state":{"kind":{"default":kind}}, "layers":[{
            "id":"transport", "type":"line", "filter":["==",["get","kind"],["global-state","kind"]]
        }]});
        CompiledLayers::compile(&style).0[0].filter().unwrap().clone()
    });
    let plan = FilterPlan::new(&filters);
    let table = Arc::new(TagTable::new(
        vec!["kind".into()],
        ["road", "rail"].map(|kind| Value::from_json(&json!(kind))).into(),
        vec![0, 0, 0, 1],
    ));
    // Alternate road, rail and a missing key within a single dictionary run.
    let features: Vec<_> = (0..96)
        .map(|i| {
            let start = (i % 3) * 2;
            Feature::new(Properties::tags(table.clone(), start..(start + 2).min(4)))
        })
        .collect();
    let mut rows = vec![[false; 2]; features.len()];
    for (overrides, expected) in [
        (json!({}), [[true, false], [false, true], [false, false]]),
        (json!({"kind":"rail"}), [[false, false], [true, true], [false, false]]),
        (json!({"kind":null}), [[true, false], [false, true], [false, false]]),
        (json!({}), [[true, false], [false, true], [false, false]]),
    ] {
        let state = GlobalState::from_values(&overrides).unwrap();
        let ctx = EvalContext::at_zoom(5.).with_global_state(state.clone());
        let mut scan = plan.scan(ctx.environment());
        plan.evaluate_many(&ctx, &features, rows.as_flattened_mut()).unwrap();
        for (i, (feature, row)) in features.iter().zip(&rows).enumerate() {
            let input = EvalContext::at_zoom(5.).with_global_state(state.clone()).with_feature(feature);
            let mut single = [false; 2];
            scan.evaluate(feature, &mut single).unwrap();
            assert_eq!(*row, expected[i % 3]);
            assert_eq!(single, expected[i % 3]);
            for (filter, result) in filters.iter().zip(single) {
                assert!(matches!(filter.evaluate(&input), Value::Bool(b) if b == result));
            }
        }
    }
}

#[test]
fn malformed_declarations_warn_in_styles_but_fail_standalone_conversion() {
    use ml_style_vm::style::{DiagnosticCode, Severity, Style, lint, validate};
    let state = json!({"a":5, "b\"c":null, "empty":{}, "ok":{"default":7}});
    let style = json!({"version":8, "sources":{}, "layers":[], "state":state});
    let errors = GlobalState::from_declarations(&state).unwrap_err();
    assert!(validate(&style).is_empty());
    let diagnostics = lint(&style);
    assert_eq!(errors.len(), 2);
    assert_eq!(diagnostics.len(), 2);
    assert_eq!(diagnostics[0].path, r#"state["a"]"#);
    assert_eq!(diagnostics[1].path, r#"state["b\"c"]"#);
    for (error, issue) in errors.iter().zip(&diagnostics) {
        assert_eq!(issue.path, format!("state{}", error.path));
        assert_eq!(issue.severity, Severity::Warning);
        assert_eq!(issue.code, DiagnosticCode::PropertyType);
    }
    let strict = Style::parse(style.clone()).unwrap();
    let (doc, issues) = ml_style_vm::style::StyleCompiler::new().compile(&style).into_parts();
    assert!(issues.is_empty());
    for loaded in [strict, doc, Style::parse_lenient(style)] {
        assert_eq!(loaded.global_state().values().get("ok").unwrap().as_f64(), Some(7.));
        for key in ["a", "b\"c", "empty"] {
            assert!(matches!(loaded.global_state().values().get(key), Some(Value::Null)));
        }
    }
}

#[test]
fn document_snapshot_can_bind_an_independent_filter() {
    let doc = ml_style_vm::style::Style::parse(json!({
        "version": 8, "sources": {}, "layers": [], "state": {"enabled":{"default": true}}
    }))
    .unwrap();
    let filter = ml_style_vm::compile_filter_expression(
        &json!(["==", ["global-state", "enabled"], true]),
        Some(doc.global_state()),
    )
    .unwrap();
    let state = doc.into_parts().global_state;
    let ctx = EvalContext::default().with_global_state(state);
    assert!(matches!(filter.evaluate(&ctx), Value::Bool(true)));
}

#[test]
fn filter_and_property_scans_keep_independent_environment_snapshots() {
    let style = json!({"state":{"scale":{"default":1}},"layers":[
        {"type":"line","id":"road","filter":["step",["zoom"],false,10,["==",["global-state","scale"],2]],
         "paint":{"line-width":["interpolate",["linear"],["zoom"],0,0,10,["number",["global-state","scale"]]]}}
    ]});
    let layers = CompiledLayers::compile(&style).0;
    let layer = &layers[0];
    let filters = FilterPlan::new(std::slice::from_ref(layer.filter().unwrap()));
    let props = layer.try_property_plan([Paint::LineWidth]).unwrap();
    let feature = Feature::default();
    let mut env = ml_style_vm::Environment::at_zoom(5.)
        .with_filter_zoom(10.)
        .with_global_state(GlobalState::from_values(&json!({"scale":2})).unwrap());
    let mut a = (filters.scan(&env), props.scan(&env));
    env.globals.global_state = None;
    let mut b = (filters.scan(&env), props.scan(&env));
    env.globals.zoom = 10.;
    env.globals.global_state = Some(GlobalState::from_values(&json!({"scale":2})).unwrap());
    env.filter_zoom = Some(9.);
    let mut c = (filters.scan(&env), props.scan(&env));
    for _ in 0..3 {
        for ((f, p), hit, width) in [(&mut a, true, 1.), (&mut b, false, 0.5), (&mut c, false, 2.)] {
            let mut out = [!hit];
            f.evaluate(&feature, &mut out).unwrap();
            assert_eq!(out, [hit]);
            out[0] = !hit;
            f.evaluate_many(std::slice::from_ref(&feature), &mut out).unwrap();
            assert_eq!(out, [hit]);
            assert_eq!(p.evaluate(&feature).unwrap()[0].as_f64(), Some(width));
        }
    }
}

#[test]
fn feature_image_names_use_declared_defaults_and_live_overrides() {
    let doc = ml_style_vm::style::Style::parse_lenient(json!({
        "state":{"suffix":{"default":"day"}},
        "layers":[{"id":"icons","type":"symbol","layout":{
            "icon-image":["image",["concat",["get","name"],"-",["global-state","suffix"]]]
        }}]
    }));
    let Value::Object(props) = Value::from_json(&json!({"name":"marker"})) else { panic!() };
    let feature = Feature::new(Properties::Object(props));
    let mut icon = doc.layers()[0].layout("icon-image").scan();
    for (value, expected) in [(json!("night"), "marker-night"), (json!(null), "marker-day")] {
        let state = GlobalState::from_values(&json!({"suffix":value})).unwrap();
        let ctx = EvalContext::new(&feature).with_global_state(state);
        let Value::ResolvedImage(image) = icon.evaluate(&ctx) else { panic!() };
        assert_eq!(image.name, expected);
    }
}
