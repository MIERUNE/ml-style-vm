use ml_style_vm::{
    EvalContext, Feature, Globals, Object, Properties, PropertyValue, TagTable, Value, plan::LayerPlan, style::*,
};
use serde_json::{Value as J, json};
use std::sync::Arc;

#[test]
fn default_zoom_is_zero_and_unspecified_zoom_is_explicit() {
    let feature = Feature::default();
    assert_eq!(Globals::default().zoom, 0.0);
    assert_eq!(EvalContext::default().globals().zoom, 0.0);
    assert_eq!(EvalContext::new(&feature).globals().zoom, 0.0);
    assert!(EvalContext::at_zoom(f64::NAN).with_feature(&feature).globals().zoom.is_nan());
}

fn style() -> J {
    json!({"version":8,"sources":{"s":{"type":"geojson","data":{"type":"FeatureCollection","features":[]}}},
        "state":{"k":{"default":3}},"layers":[
        {"id":"roads","type":"line","source":"s","filter":["==",["get","class"],"road"],
            "paint":{"line-width":["number",["get","w"],1],"line-offset":["number",["global-state","k"],2],
            "line-opacity":["match",["get","class"],"road",0.5,0.8]}},
        {"id":"outline","ref":"roads","paint":{"line-width":["number",["get","w"],1]}},
        {"id":"paths","type":"line","source":"s","filter":["==",["get","class"],"path"],
            "paint":{"line-width":["number",["get","w"],1]}}
    ]})
}

#[test]
fn plan_error_identifies_the_first_missing_output_in_input_order() {
    let mut input = style();
    input["layers"][2] = json!({"id":"parks","type":"fill","source":"s"});
    let layers = CompiledLayers::compile(&input).0;
    let filtered = Style::parse_lenient(input).into_parts().layers;
    let keys = [Property::Layout(Layout::Visibility), Paint::LineWidth.into(), Layout::LineCap.into()];
    for result in [LayerPlan::new([&layers[0], &layers[2]], keys), LayerPlan::new([&filtered[0], &filtered[2]], keys)] {
        let Err(error) = result else { panic!("fill has no line-width") };
        assert_eq!(error.layer_index, 1);
        assert_eq!(error.layer_id, "parks");
        assert!(matches!(error.property, Property::Paint(Paint::LineWidth)));
        assert!(error.to_string().contains("line-width"));
    }
    let Err(error) = LayerPlan::new(&filtered, [Layout::LineCap]) else { panic!("fill has no line-cap") };
    assert!(matches!(error.property, Property::Layout(Layout::LineCap)));
    assert!(error.to_string().contains("line-cap"));
}

fn same(a: &PropertyValue, b: &PropertyValue) -> bool {
    matches!((a.as_expression(),b.as_expression()),(Some(x),Some(y)) if std::ptr::eq(x,y))
}
#[test]
fn incremental_edits_retain_only_valid_programs() {
    let mut c = StyleCompiler::default();
    let mut j = style();
    let (a, issues) = c.compile(&j).into_parts();
    assert_eq!(issues, validate(&j));
    assert_eq!(c.reused_expressions(), 0);
    let n = c.cached_expressions();
    let (b, _) = c.compile(&j).into_parts();
    assert_eq!(n, c.reused_expressions());
    let width = Paint::LineWidth;
    let offset = Paint::LineOffset;
    assert!(same(a.layers()[0].paint(width), b.layers()[1].paint(width)));
    j["state"]["k"]["default"] = json!(8);
    let (updated, _) = c.compile(&j).into_parts();
    assert_eq!(c.reused_expressions(), n - 1);
    assert!(same(a.layers()[0].paint(width), updated.layers()[0].paint(width)));
    for (doc, v) in [(&a, 3.), (&updated, 8.)] {
        assert_eq!(doc.layers()[0].paint(offset).evaluate(&EvalContext::default()).as_f64(), Some(v));
    }
    j["layers"][0]["filter"] = json!(["==", ["get", "class"], "trail"]);
    j["layers"][2]["paint"]["line-width"] = json!(["number", ["get", "width"], 2]);
    j["layers"].as_array_mut().unwrap().swap(0, 2);
    let (edited, issues) = c.compile(&j).into_parts();
    assert_eq!(issues, validate(&j));
    assert_eq!(edited.layers()[1].layout_group_index(), 1);
    assert_eq!(edited.layers()[2].layout_group_index(), 1);
    assert!(Arc::ptr_eq(edited.layers()[1].filter().unwrap(), edited.layers()[2].filter().unwrap()));
    assert!(!same(edited.layers()[0].paint(width), a.layers()[2].paint(width)));
    j["layers"][2]["filter"] = json!(["=="]);
    let (invalid, issues) = c.compile(&j).into_parts();
    assert_eq!(issues, validate(&j));
    assert!(invalid.layers()[1].filter().is_none());
    j["layers"] = json!([]);
    c.compile(&j).into_parts();
    assert_eq!(c.cached_expressions(), 0);
}

#[test]
fn batch_agrees_with_individual_values_across_tiles_and_zooms() {
    let doc = Style::parse_lenient(json!({"layers":[{"type":"line","paint":{
        "line-width":["interpolate",["linear"],["zoom"],0,0,10,["number",["get","w"],1]],
        "line-opacity":["case",["boolean",["feature-state","selected"],false],0.8,0.1],
        "line-color":["interpolate",["linear"],["zoom"],0,"red",10,"blue"]
    }}]}));
    let l = &doc.layers()[0];
    let keys = [Paint::LineWidth, Paint::LineOpacity, Paint::LineColor, Paint::LineWidth];
    let plan = l.try_property_plan(keys).unwrap();
    let err = l.try_property_plan([Paint::LineWidth, Paint::FillColor]).unwrap_err();
    assert_eq!(err.kind, ml_style_vm::plan::LayerPlanErrorKind::Unavailable);
    assert_eq!(err.property, Paint::FillColor.into());
    let table = |n| {
        Arc::new(TagTable::new(vec!["w".into()], vec![Value::Number(n), Value::Number(4.)], vec![0, 0, 0, 1, 0, 9]))
    };
    let a = table(2.);
    let b = table(6.);
    for t in [&a, &a, &b, &a] {
        for (z, end) in [(5., 2), (5., 4), (5., 6), (8., 2), (5., 2), (f64::NAN, 2), (5., 0)] {
            let mut scan = plan.scan(&ml_style_vm::Environment::at_zoom(z));
            let f = Feature::new(Properties::tags(t.clone(), 0..end));
            for flag in [true, false] {
                let state = Object::from_iter([("selected".into(), Value::Bool(flag))]);
                let mut ctx = EvalContext::default().with_feature(&f);
                ctx.set_feature_state(&state);
                ctx.set_globals(Globals::at_zoom(z));
                let expected = keys.map(|k| l.paint(k).evaluate(&ctx).to_json());
                let actual =
                    scan.evaluate_with_state(&f, &state).unwrap().iter().map(Value::to_json).collect::<Vec<_>>();
                assert_eq!(expected.as_slice(), actual);
            }
        }
    }
}

#[test]
fn filtered_group_matches_individual_layers_in_order() {
    let style = style();
    let layers = CompiledLayers::compile(&style).0;
    let keys = [Paint::LineWidth, Paint::LineOpacity];
    let plan = LayerPlan::new(&layers, keys).unwrap();

    for name in ["road", "path", "other", "road"] {
        let f = Feature::new(Properties::Object(Arc::new(Object::from_iter([
            ("class".into(), Value::from(name)),
            ("w".into(), Value::Number(7.)),
        ]))));
        let mut ctx = EvalContext::default().with_feature(&f);
        for z in [10., 11., f64::NAN] {
            ctx.set_zoom(z);
            let mut actual = Vec::new();
            plan.scan(ctx.environment())
                .evaluate(&f, |l, row| {
                    actual.push((layers[l].id().to_owned(), row.iter().map(Value::to_json).collect::<Vec<_>>()))
                })
                .unwrap();
            let expected = layers
                .iter()
                .filter_map(|l| {
                    if !l.filter()?.evaluate(&ctx).is_truthy() {
                        return None;
                    }
                    Some((l.id().to_owned(), keys.map(|k| l.paint(k).evaluate(&ctx).to_json()).to_vec()))
                })
                .collect::<Vec<_>>();
            assert_eq!(actual, expected);
        }
    }
}

#[test]
fn mixed_outputs_follow_image_changes() {
    let d = Style::parse_lenient(json!({"layers":[{"type":"symbol","layout":{
        "icon-image":["coalesce",["image","a"],["image","b"]]
    }}]}));
    let plan = d.layers()[0]
        .try_property_plan([Property::Layout(Layout::IconImage), Property::Paint(Paint::IconOpacity)])
        .unwrap();
    for name in ["a", "b", "a"] {
        let lookup = |s: &str| s == name;
        let mut ctx = EvalContext::at_zoom(2.);
        ctx = ctx.with_image_lookup(&lookup);

        let mut scan = plan.scan(ctx.environment());
        let row = scan.evaluate(None).unwrap();
        assert!(matches!(&row[0],Value::ResolvedImage(image) if image.available && image.name==name));
        assert_eq!(row[1].as_f64(), Some(1.));
    }
}

#[test]
fn errors_can_be_propagated() {
    fn compile() -> Result<(), Box<dyn std::error::Error>> {
        ml_style_vm::compile_filter(&json!(["=="]), None)?;
        Ok(())
    }
    assert!(!compile().unwrap_err().to_string().is_empty());
}

#[test]
fn update_distinguishes_signed_zero_and_reordered_literals() {
    let mut compiler = StyleCompiler::default();
    let mut j = style();
    j["layers"][0]["paint"]["line-offset"] = json!(["literal", 0.0]);
    j["layers"][0]["paint"]["line-width"] = json!(["number", ["get", "w"], 1]);
    let (a, _) = compiler.compile(&j).into_parts();
    j["layers"][0]["paint"]["line-offset"] = json!(["literal", -0.0]);
    let (b, _) = compiler.compile(&j).into_parts();
    for (d, n) in [(&a, 0.0_f64), (&b, -0.0_f64)] {
        let plan = LayerPlan::new(d.layers(), [Paint::LineOffset]).unwrap();
        let f = Feature::new(Properties::Object(Arc::new(Object::from_iter([("class".into(), Value::from("road"))]))));
        let mut ctx = EvalContext::default().with_feature(&f);
        ctx.set_zoom(10.);
        let mut values = vec![];
        plan.scan(ctx.environment()).evaluate(&f, |_, row| values.push(row[0].as_f64().unwrap().to_bits())).unwrap();
        assert_eq!(values, [n.to_bits(), 0f64.to_bits()]);
    }
    let mut j = json!({"version":8,"sources":{},"layers":[{"id":"bg","type":"background","paint":{
        "background-opacity":["case",["==",["to-string",["literal",{"a":1,"b":2}]],"{\"a\":1,\"b\":2}"],1,0]
    }}]});
    for (obj, n) in [(json!({"a":1,"b":2}), 1.), (json!({"b":2,"a":1}), 0.)] {
        j["layers"][0]["paint"]["background-opacity"][1][1][1][1] = obj;
        let (d, issues) = compiler.compile(&j).into_parts();
        assert!(issues.is_empty(), "{issues:?}");
        assert_eq!(d.layers()[0].paint(Paint::BackgroundOpacity).evaluate(&EvalContext::default()).as_f64(), Some(n));
    }
}

#[test]
fn incremental_update_rebuilds_geometry_and_group_indices() {
    let mut compiler = StyleCompiler::default();
    let mut json = style();
    let (before, _) = compiler.compile(&json).into_parts();
    assert_eq!(before.layers()[2].layout_zoom_group_index(), 2);
    assert!(!before.layers()[2].needs_geometry());

    json["layers"] = json!([json["layers"][2].clone()]);
    json["layers"][0]["filter"] = json!(["within", {
        "type":"Polygon", "coordinates":[[[-5,-5],[5,-5],[5,5],[-5,5],[-5,-5]]]
    }]);
    let (after, issues) = compiler.compile(&json).into_parts();
    assert!(issues.is_empty(), "{issues:?}");
    let layer = &after.layers()[0];
    assert_eq!(layer.id(), "paths");
    assert_eq!((layer.layout_group_index(), layer.layout_zoom_group_index()), (0, 0));
    assert!(layer.filter().unwrap().needs_geometry());
    assert!(layer.needs_geometry());
    assert!(after.requirements(0.0..20.0)[&("s".into(), None)].needs_geometry);
    assert_eq!(before.layers()[2].layout_group_index(), 2);
    assert!(!before.layers()[2].needs_geometry());

    let storage = after.layers().as_ptr();
    let filter = Arc::clone(layer.filter().unwrap());
    let state = after.global_state().clone();
    let parts = after.into_parts();
    assert_eq!(storage, parts.layers.as_ptr());
    assert!(Arc::ptr_eq(&filter, parts.layers[0].filter().unwrap()));
    assert!(std::ptr::eq(state.values(), parts.global_state.values()));
    assert_eq!(parts.layers[0].id(), "paths");
}

#[test]
fn updating_global_state_keeps_old_filter_and_state_in_sync() {
    let mut compiler = StyleCompiler::default();
    let mut input = style();
    input["layers"][0]["filter"] = json!(["==", ["global-state", "k"], 3]);
    let (before, issues) = compiler.compile(&input).into_parts();
    assert!(issues.is_empty(), "{issues:?}");
    input["state"]["k"]["default"] = json!(8);
    let (after, issues) = compiler.compile(&input).into_parts();
    assert!(issues.is_empty(), "{issues:?}");

    // A caller may reuse the same context when switching between revisions.
    let ctx = EvalContext::at_zoom(14.);
    let overridden = ctx.clone().with_global_state(after.global_state().clone());
    for (doc, k) in [(&before, 3.), (&after, 8.), (&before, 3.)] {
        assert_eq!(doc.global_state().values()["k"].as_f64(), Some(k));
        let actual = doc.layers()[0].filter().unwrap().try_evaluate(&ctx).unwrap();
        assert_eq!(actual.is_truthy(), k == 3.);
        assert!(!doc.layers()[0].filter().unwrap().evaluate(&overridden).is_truthy());
    }
}

#[test]
fn owned_layers_keep_the_compilers_sharing_indices() {
    let input = style();
    let compiler = || CompiledLayers::compile(&input);
    let groups = |layer: &Layer| (layer.id().to_owned(), layer.layout_group_index(), layer.layout_zoom_group_index());
    let expected = compiler().0.iter().map(groups).collect::<Vec<_>>();
    assert_eq!(expected[1].1, 0);
    assert_eq!(expected[2].1, 2);
    let compiled = StyleCompiler::new().compile(&input);
    assert_eq!(compiled.style().layers().iter().map(groups).collect::<Vec<_>>(), expected);
    let (layers, _) = compiler();
    let parts = Style::parse_lenient(input).into_parts();
    for owned in [layers, parts.layers] {
        let moved: Vec<_> = owned.into_iter().map(|l| groups(&l)).collect();
        assert_eq!(moved, expected);
    }
}

#[test]
fn visibility_respects_state_overrides_and_zoom_range() {
    let style = json!({"state":{"vis":{"default":"none"}},"layers":[
        {"id":"a","type":"line","minzoom":3,"maxzoom":6,"layout":{"visibility":["global-state","vis"]}}
    ]});
    let (dynamic, issues) = CompiledLayers::compile(&style);
    assert!(issues.is_empty(), "{issues:?}");
    let state = ml_style_vm::GlobalState::from_values(&json!({"vis":"visible"})).unwrap();
    assert!(dynamic[0].is_hidden(&EvalContext::at_zoom(3.)));
    for (zoom, hidden) in [(2., true), (3., false), (5.5, false), (6., true)] {
        let ctx = EvalContext::at_zoom(zoom).with_global_state(state.clone());
        assert!(dynamic[0].is_hidden(&EvalContext::at_zoom(zoom)));
        assert_eq!(dynamic[0].is_hidden(&ctx), hidden);
    }
}

#[test]
fn shared_filters_query_images_for_each_layer() {
    let filter = json!(["==", ["to-string", ["coalesce", ["image", "first"], ["image", "fallback"]]], "first"]);
    let doc = Style::parse(json!({"version":8,"sources":{"s":{"type":"geojson","data":"points.json"}},"layers":[
        {"id":"a","type":"line","source":"s","filter":filter},
        {"id":"b","type":"line","source":"s","filter":filter}
    ]}))
    .unwrap();
    let calls = std::sync::atomic::AtomicUsize::new(0);
    let lookup = |name: &str| {
        if name != "first" {
            return true;
        }
        calls.store(calls.load(std::sync::atomic::Ordering::Relaxed) + 1, std::sync::atomic::Ordering::Relaxed);
        calls.load(std::sync::atomic::Ordering::Relaxed) % 2 == 1
    };
    let feature = Feature::default();
    let ctx = EvalContext::new(&feature).with_image_lookup(&lookup);
    let plan = LayerPlan::new(doc.layers(), [Paint::LineWidth]).unwrap();
    let mut accepted = Vec::new();
    plan.scan(ctx.environment())
        .evaluate(&feature, |layer, _| accepted.push(doc.layers()[layer].id().to_owned()))
        .unwrap();
    assert_eq!(accepted, ["a"]);
    assert_eq!(calls.load(std::sync::atomic::Ordering::Relaxed), 2);
    calls.store(0, std::sync::atomic::Ordering::Relaxed);
    let mut events = vec![];
    plan.scan(ctx.environment())
        .evaluate_many(&[Feature::default(), Feature::default()], |i, layer, _| {
            events.push((i, layer, calls.load(std::sync::atomic::Ordering::Relaxed)));
        })
        .unwrap();
    assert_eq!(events, [(0, 0, 2), (1, 0, 4)]);
}

#[test]
fn owned_plans_preserve_selection_after_dropping_layers() {
    fn build() -> (ml_style_vm::plan::PropertyPlan, LayerPlan) {
        let layers = CompiledLayers::compile(&style()).0;
        let keys = [Paint::LineOpacity, Paint::LineWidth, Paint::LineOpacity];
        let properties = layers[0].try_property_plan(keys).unwrap();
        let group = [&layers[2], &layers[0], &layers[1]];
        (properties, LayerPlan::new(group, keys).unwrap())
    }
    let (properties, layers) = build();
    assert_eq!(properties.output_count(), 3);
    std::thread::spawn(move || {
        let f = Feature::new(Properties::Object(Arc::new(Object::from_iter([
            ("class".into(), Value::from("road")),
            ("w".into(), Value::Number(7.)),
        ]))));

        for zoom in [10., f64::NAN] {
            let ctx = EvalContext::at_zoom(zoom).with_feature(&f);
            let mut values = properties.scan(&ml_style_vm::Environment::at_zoom(zoom));
            let expected = values.evaluate(&f).unwrap();
            assert_eq!(expected.iter().map(|v| v.as_f64().unwrap()).collect::<Vec<_>>(), [0.5, 7., 0.5]);
            let mut matched = Vec::new();
            layers
                .scan(ctx.environment())
                .evaluate(&f, |i, row| {
                    matched.push(i);
                    if i == 1 {
                        assert!(row.iter().map(Value::to_json).eq(expected.iter().map(Value::to_json)));
                    }
                })
                .unwrap();
            assert_eq!(matched, [1, 2]);
        }
    })
    .join()
    .unwrap();
}

#[test]
fn plan_compatibility_tracks_order_filters_constants_and_selected_programs() {
    let mut input = json!({"version":8,"sources":{"s":{"type":"geojson","data":"points.json"}},
        "state":{"width":{"default":2}},"layers":[
        {"id":"a","type":"line","source":"s","filter":["has","kind"],
         "paint":{"line-width":["number",["global-state","width"]],"line-color":"red"}},
        {"id":"b","type":"line","source":"s","paint":{"line-width":0}}
    ]});
    let mut compiler = StyleCompiler::new();
    let first = compiler.compile(&input).into_result().unwrap();
    let plan = LayerPlan::new(first.layers(), [Paint::LineWidth]).unwrap();
    assert!(plan.is_compatible_with(first.layers()));
    assert!(!plan.is_compatible_with(first.layers().iter().rev()));
    assert!(!plan.is_compatible_with(&first.layers()[..1]));
    assert!(!plan.is_compatible_with(first.layers().iter().chain(first.layers())));
    drop(first);
    input["layers"][0]["paint"]["line-color"] = json!("blue");
    let second = compiler.compile(&input).into_result().unwrap();
    assert!(plan.is_compatible_with(second.layers()));
    for (path, value) in [
        ("/layers/1/paint/line-width", json!(-0.0)),
        ("/layers/1/paint/line-width", json!(3)),
        ("/layers/1/paint/line-width", json!(["number", ["get", "w"], 0])),
        ("/layers/0/filter", json!(["has", "other"])),
        ("/state/width/default", json!(4)),
    ] {
        let mut edited = input.clone();
        *edited.pointer_mut(path).unwrap() = value;
        let mut fresh = StyleCompiler::new();
        let original = fresh.compile(&input).into_result().unwrap();
        let plan = LayerPlan::new(original.layers(), [Paint::LineWidth]).unwrap();
        let updated = fresh.compile(&edited).into_result().unwrap();
        assert!(!plan.is_compatible_with(updated.layers()), "{path}");
    }
}

#[test]
fn script_support_observes_each_layer_and_visits_in_feature_order() {
    let layers: Vec<_> = ["first", "second"]
        .into_iter()
        .map(|id| {
            json!({
                "id":id, "type":"line", "source":"s",
                "filter":["is-supported-script","filter"],
                "paint":{"line-width":["case",["is-supported-script","paint"],2,1]}
            })
        })
        .collect();
    let style =
        Style::parse(json!({"version":8,"sources":{"s":{"type":"geojson","data":"roads.json"}},"layers":layers}))
            .unwrap();
    let plan = LayerPlan::new(style.layers(), [Paint::LineWidth]).unwrap();
    let log = std::sync::Mutex::new(Vec::new());
    let check = |s: &str| {
        log.lock().unwrap().push(s.to_owned());
        true
    };
    let env = ml_style_vm::Environment::at_zoom(12.).with_supported_script(&check);
    let features = [Feature::default(), Feature::default()];
    let mut single = plan.scan(&env);
    for f in &features {
        single.evaluate(f, |_, _| log.lock().unwrap().push("visit".into())).unwrap();
    }
    let expected = std::mem::take(&mut *log.lock().unwrap());
    for kind in ["filter", "paint", "visit"] {
        assert_eq!(expected.iter().filter(|s| s.as_str() == kind).count(), 4);
    }
    plan.scan(&env).evaluate_many(&features, |_, _, _| log.lock().unwrap().push("visit".into())).unwrap();
    assert_eq!(std::mem::take(&mut *log.lock().unwrap()), expected);
}

#[test]
fn replacing_selected_typed_values_invalidates_the_plan() {
    use Property::{Layout as L, Paint as P};
    for (ty, key, before, after) in [
        ("line", P(Paint::LineColor), json!("red"), json!("blue")),
        ("line", P(Paint::LineDasharray), json!([1, 2]), json!([2, 1])),
        ("line", L(Layout::LineCap), json!("butt"), json!("round")),
        ("line", P(Paint::LineWidth), json!({"stops":[[0,1],[10,2]]}), json!({"stops":[[0,1],[10,3]]})),
        ("fill", P(Paint::FillPattern), json!("a"), json!("b")),
        ("symbol", L(Layout::IconPadding), json!([1, 2, 3, 4]), json!([1, 2, 3, 5])),
        ("symbol", L(Layout::TextField), json!("hello"), json!("world")),
        ("symbol", L(Layout::TextVariableAnchorOffset), json!(["top", [0, 1]]), json!(["top", [0, 2]])),
        ("hillshade", P(Paint::HillshadeShadowColor), json!(["red", "blue"]), json!(["red", "green"])),
    ] {
        let (section, name) = match key {
            P(k) => ("paint", k.name()),
            L(k) => ("layout", k.name()),
            _ => unreachable!(),
        };
        let mut input = json!({"layers":[{"id":"a","type":ty,"source":"s"}]});
        input["layers"][0][section][name] = before;
        let (original, issues) = CompiledLayers::compile(&input);
        assert!(issues.is_empty(), "{name} {issues:?}");
        let plan = LayerPlan::new(&original, [key]).unwrap();
        assert!(plan.is_compatible_with(&original), "{name}");
        input["layers"][0][section][name] = after;
        let (updated, issues) = CompiledLayers::compile(&input);
        assert!(issues.is_empty(), "{name} {issues:?}");
        assert!(!plan.is_compatible_with(&updated), "{name}");
    }
}
