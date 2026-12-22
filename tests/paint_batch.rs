use ml_style_vm::GeometryType;
use ml_style_vm::{
    Environment, EvalContext, Feature, FeatureParts, Properties, PropertyRef, PropertyValue, TagTable, Value,
    compile_expression,
    style::{Paint, Style},
};
use serde_json::{Value as Json, json};
use std::sync::Arc;

fn line(paint: Json) -> Style {
    Style::parse_lenient(json!({"version":8,"layers":[{"id":"a","type":"line","paint":paint}]}))
}

fn tagged(table: &Arc<TagTable>, start: u32, end: u32) -> Feature {
    Feature::new(Properties::tags(table.clone(), start..end)).with_geometry_type(GeometryType::LineString)
}

#[test]
fn scans_handle_interleaved_dictionaries_missing_null_type_errors_and_duplicate_tags() {
    let doc = line(json!({
        "line-width": ["case", ["has","w"], ["number",["get","w"]], 9],
        "line-color": ["match", ["get","class"], "road", "red", "blue"],
        "line-opacity": ["interpolate", ["linear"], ["zoom"], 1, 0, 3, 1]
    }));
    let keys = [Paint::LineWidth, Paint::LineOpacity, Paint::LineColor];
    let plan = doc.layers()[0].try_property_plan(keys).unwrap();
    let table = |n| {
        Arc::new(TagTable::new(
            vec!["w".into(), "class".into()],
            vec![Value::Number(n), Value::from("road"), Value::Null, Value::from("wrong"), Value::Number(-0.)],
            vec![0, 0, 1, 1, 0, 2, 0, 3, 0, 0, 0, 4, 0, 0, 0, 9, 1, 1, 0, 0],
        ))
    };
    let a = table(2.);
    let b = table(5.);
    let mut first = plan.scan(&Environment::at_zoom(1.5));
    let mut second = plan.scan(&Environment::at_zoom(2.5));
    for t in [&a, &a, &b, &a] {
        for (start, end) in [(0, 4), (2, 4), (4, 6), (6, 8), (8, 12), (12, 16), (16, 20), (0, 4)] {
            let f = tagged(t, start, end);
            for (scan, z) in [(&mut first, 1.5), (&mut second, 2.5)] {
                let ctx = EvalContext::at_zoom(z).with_feature(&f);
                let parts = FeatureParts { properties: &f.properties, geometry_type: f.geometry_type, id: None };
                let borrowed = scan.evaluate_parts(parts).to_vec();
                for (value, key) in borrowed.iter().zip(keys) {
                    assert_eq!(value.to_json(), doc.layers()[0].paint(key).evaluate(&ctx).to_json());
                }
                for (value, key) in scan.evaluate(&f).iter().zip(keys) {
                    assert_eq!(value.to_json(), doc.layers()[0].paint(key).evaluate(&ctx).to_json());
                }
            }
        }
    }
}

#[test]
fn geometry_type_and_object_inputs_are_not_identified_by_tags() {
    let doc = line(json!({"line-width":["case",["==",["geometry-type"],"LineString"],2,5]}));
    let plan = doc.layers()[0].try_property_plan([Paint::LineWidth]).unwrap();
    let table = Arc::new(TagTable::default());
    let mut f = tagged(&table, 0, 0);
    let mut batch = plan.scan(&Environment::at_zoom(4.));
    assert_eq!(batch.evaluate(&f)[0].as_f64().unwrap(), 2.);
    f.geometry_type = Some(GeometryType::Polygon);
    assert_eq!(batch.evaluate(&f)[0].as_f64().unwrap(), 5.);
    f.properties = Properties::default();
    assert_eq!(batch.evaluate(&f)[0].as_f64().unwrap(), 5.);
}

#[test]
fn specialized_lines_keep_stops_remainders_and_zoom_guards() {
    let doc = line(json!({
        "line-width":["interpolate",["exponential",2],["zoom"],0,1,2,["number",["get","w"]],4,8],
        "line-opacity":["step",["zoom"],0,1,["case",["==",["%",["get","elevation"],50],0],1,0.5]]
    }));
    let layer = &doc.layers()[0];
    let table = Arc::new(TagTable::new(
        vec!["w".into(), "elevation".into()],
        vec![Value::Number(7.), Value::Number(-50.), Value::Number(1.5)],
        vec![0, 0, 1, 1, 0, 0, 1, 2],
    ));
    for z in [-0., 0., 1., 2., 2.25, 4., 7.] {
        let p = layer.try_property_plan([Paint::LineWidth, Paint::LineOpacity]).unwrap();
        let mut batch = p.scan(&Environment::at_zoom(z));
        for start in [0, 4, 0] {
            let f = tagged(&table, start, start + 4);
            let actual = batch.evaluate(&f);
            let reference =
                |k| layer.paint(k).evaluate(&ml_style_vm::EvalContext::at_zoom(z).with_feature(&f)).as_f64().unwrap();
            assert_eq!(actual[0].as_f64().unwrap().to_bits(), reference(Paint::LineWidth).to_bits());
            assert_eq!(actual[1].as_f64().unwrap(), reference(Paint::LineOpacity));
        }
    }
}

fn object(v: Json) -> Arc<ml_style_vm::Object> {
    let Value::Object(o) = Value::from_json(&v) else { unreachable!() };
    o
}

#[test]
fn numeric_scan_preserves_defaults_zoom_signed_zero_and_other_inputs() {
    for input in [
        json!(["get", "v"]),
        json!(["interpolate", ["linear"], ["zoom"], 1, 0, 3, ["number", ["get", "v"]]]),
        json!(["step", ["zoom"], ["number", ["get", "v"]], 2, ["+", ["get", "other"], ["get", "v"]]]),
        json!(["*", ["get", "v"], ["number", ["global-state", "scale"]]]),
        json!(["+", ["get", "v"], ["get", "other"]]),
        json!(["+", ["get", "v"], ["number", ["id"]]]),
        json!(["/", 1, ["get", "v"]]),
        json!(["get","v",["literal",{"v":42}]]),
    ] {
        let e = compile_expression(&input, &json!({"type":"number","default":13}), None).unwrap();
        let p = PropertyValue::from(e);
        let mut scan = p.scan();
        for (i, v) in
            [json!(0.), json!(-0.), json!(3), json!(3), json!("3"), json!(null), json!(3)].into_iter().enumerate()
        {
            let mut f = Feature::new(Properties::Object(object(json!({"v":v,"other":i}))));
            f.id = Some(Value::Number(i as f64));

            let state = ml_style_vm::GlobalState::from_values(&json!({"scale":i})).unwrap();
            for z in [1., 2.5, 4., 2.5] {
                let ctx = ml_style_vm::EvalContext::at_zoom(z).with_feature(&f).with_global_state(state.clone());
                let actual = scan.evaluate(&ctx).as_f64();
                let reference = p.evaluate(&ctx).as_f64();
                assert_eq!(actual.map(f64::to_bits), reference.map(f64::to_bits), "{input} {i} {z}");
            }
        }
    }
}

#[test]
fn numeric_scan_handles_many_values_and_revisited_zooms() {
    let expr =
        compile_expression(&json!(["*", ["zoom"], ["number", ["get", "v"]]]), &json!({"type":"number"}), None).unwrap();
    let p = PropertyValue::from(expr);
    let mut scan = p.scan();
    let state = ml_style_vm::GlobalState::default();
    for zoom in [14.5, 16.25, 14.5] {
        for n in (0..512).map(f64::from).chain([0., -0., 100., 0.]) {
            let f = Feature::new(Properties::Object(object(json!({"v":n}))));
            let actual = scan
                .evaluate(&ml_style_vm::EvalContext::at_zoom(zoom).with_feature(&f).with_global_state(state.clone()))
                .as_f64()
                .unwrap();
            assert_eq!(actual.to_bits(), (zoom * n).to_bits());
        }
    }
}

#[test]
fn numeric_zoom_intervals_preserve_bindings_boundaries_and_errors() {
    for input in [
        json!([
            "let",
            "a",
            ["match", ["get", "v"], 1, 7, 2, 11, 3],
            [
                "let",
                "b",
                ["*", 2, ["var", "a"]],
                [
                    "interpolate",
                    ["exponential", 1.3],
                    ["zoom"],
                    0,
                    ["var", "a"],
                    4,
                    ["var", "b"],
                    10,
                    ["-", 0, ["var", "a"]]
                ]
            ]
        ]),
        json!([
            "interpolate",
            ["linear"],
            ["zoom"],
            0,
            1,
            4,
            ["number", ["get", "v"]],
            10,
            ["number", ["get", "absent"]]
        ]),
        json!(["interpolate", ["linear"], ["zoom"], 0, ["/", 1, ["get", "v"]], 4, 0, 10, 1]),
    ] {
        let p = PropertyValue::from(compile_expression(&input, &json!({"type":"number","default":13}), None).unwrap());
        let mut scan = p.scan();
        let state = ml_style_vm::GlobalState::default();
        for z in [0., 0.1, 1.5, 3.999, 4., 4.25, 9.9, 10., 11., 3., f64::NAN] {
            for v in [1., 2., 0., -0., 3., 4., 5., 6., 7., 8., 9., 1.] {
                let f = Feature::new(Properties::Object(object(json!({"v":v}))));
                let expected = p
                    .evaluate(&ml_style_vm::EvalContext::at_zoom(z).with_feature(&f).with_global_state(state.clone()))
                    .as_f64();
                assert_eq!(
                    scan.evaluate(
                        &ml_style_vm::EvalContext::at_zoom(z).with_feature(&f).with_global_state(state.clone())
                    )
                    .as_f64()
                    .map(f64::to_bits),
                    expected.map(f64::to_bits),
                    "{input} at {z}, {v}"
                );
            }
        }
    }
}

#[test]
fn additional_zoom_reads_prevent_endpoint_reuse() {
    for input in [
        json!([
            "let",
            "z",
            ["zoom"],
            ["interpolate", ["linear"], ["zoom"], 0, ["var", "z"], 10, ["number", ["get", "v"]]]
        ]),
        json!(["interpolate", ["linear"], ["zoom"], 0, ["number", ["get", "v"]], 10, ["zoom"]]),
    ] {
        let p = PropertyValue::from(compile_expression(&input, &json!({"type":"number"}), None).unwrap());
        let mut scan = p.scan();
        let state = ml_style_vm::GlobalState::default();
        let f = Feature::new(Properties::Object(object(json!({"v":7}))));
        for z in [1., 2., 5., 2.] {
            let expected = p
                .evaluate(&ml_style_vm::EvalContext::at_zoom(z).with_feature(&f).with_global_state(state.clone()))
                .as_f64()
                .unwrap();
            assert_eq!(
                scan.evaluate(&ml_style_vm::EvalContext::at_zoom(z).with_feature(&f).with_global_state(state.clone()))
                    .as_f64()
                    .unwrap()
                    .to_bits(),
                expected.to_bits()
            );
        }
    }
}

#[test]
fn borrowed_rows_preserve_id_type_and_state_across_identical_tags() {
    let doc = line(json!({
        "line-width":["case", ["==",["id"],"42"], 1, ["==",["id"],42], 2, 3],
        "line-offset":["case",["==",["geometry-type"],"LineString"],["number",["get","offset"]],0],
        "line-opacity":["case",["boolean",["feature-state","selected"],false],0.8,0.1]
    }));
    let keys = [Paint::LineWidth, Paint::LineOffset, Paint::LineOpacity];
    let plan = doc.layers()[0].property_plan(keys);
    let table = TagTable::new(vec!["offset".into()], vec![Value::Number(7.)], vec![0, 0]);
    let props = Properties::tags(table.into(), 0..2);
    let state = object(json!({"selected":true}));
    let mut scan = plan.scan(&Environment::at_zoom(8.));
    let parts = FeatureParts {
        properties: &props,
        geometry_type: Some(GeometryType::LineString),
        id: Some(PropertyRef::Number(42.)),
    };
    let numbers = |row: &[Value]| row.iter().map(|v| v.as_f64().unwrap()).collect::<Vec<_>>();
    assert_eq!(numbers(scan.evaluate_parts_with_state(parts, state.as_ref())), [2., 7., 0.8]);
    let name = String::from("42");
    let text = FeatureParts { id: Some(name.as_str().into()), geometry_type: None, ..parts };
    assert_eq!(numbers(scan.evaluate_parts(text)), [1., 0., 0.1]);
    assert_eq!(numbers(scan.evaluate(None)), [3., 0., 0.1]);
    assert_eq!(numbers(scan.evaluate_parts(FeatureParts { id: None, ..parts })), [3., 7., 0.1]);
    assert_eq!(numbers(scan.evaluate_parts(parts)), [2., 7., 0.1]);
}

#[test]
fn property_plan_substitutes_null_for_unavailable_keys() {
    let doc = line(json!({"line-width": 4}));
    let layer = &doc.layers()[0];
    assert!(layer.try_property_plan([Paint::LineWidth, Paint::CircleRadius]).is_err());
    let plan = layer.property_plan([Paint::LineWidth, Paint::CircleRadius]);
    assert_eq!(plan.output_count(), 2);
    let mut scan = plan.scan(&Environment::at_zoom(5.));
    let row = scan.evaluate(None);
    assert_eq!(row[0].as_f64(), Some(4.));
    assert!(row[1].is_null());
}

#[test]
fn property_scan_and_environment_forward_distance_from_camera() {
    let filter = ml_style_vm::compile_filter(&json!(["<", ["distance-from-camera"], 2.0]), None).unwrap();
    let prop = PropertyValue::from(filter);
    let plan = ml_style_vm::plan::PropertyPlan::new([&prop]);
    assert!(plan.dependencies().contains(ml_style_vm::analysis::Dependencies::DISTANCE_FROM_CAMERA));
    let env = Environment::at_zoom(10.).with_distance_from_camera(1.5);
    let mut scan = plan.scan(&env);
    assert!(scan.evaluate(None)[0].is_truthy());
    scan.distance_from_camera = Some(2.5);
    assert!(!scan.evaluate(None)[0].is_truthy());
    scan.distance_from_camera = None;
    assert!(scan.evaluate(None)[0].is_truthy());
}

#[test]
fn plan_dependencies_aggregate_selected_properties_and_filters() {
    use ml_style_vm::analysis::Dependencies as D;
    use ml_style_vm::plan::LayerPlan;

    let doc = Style::parse_lenient(json!({"version": 8, "layers": [{
        "id": "a",
        "type": "line",
        "filter": ["==", ["geometry-type"], "LineString"],
        "paint": {
            "line-width": 2,
            "line-opacity": ["case", ["boolean", ["feature-state", "hover"], false], 1, 0.5],
            "line-color": {"property": "kind", "type": "categorical", "stops": [["a", "#ff0000"]]}
        }
    }]}));
    let layer = &doc.layers()[0];
    let static_plan = layer.property_plan([Paint::LineWidth]);
    assert_eq!(static_plan.dependencies(), D::default());

    let state_plan = layer.property_plan([Paint::LineWidth, Paint::LineOpacity, Paint::LineColor]);
    assert_eq!(state_plan.dependencies(), D::FEATURE_STATE | D::FEATURE_PROPERTIES);

    let layer_plan = LayerPlan::new(doc.layers(), [Paint::LineWidth, Paint::LineOpacity]).unwrap();
    assert_eq!(layer_plan.dependencies(), D::GEOMETRY_TYPE | D::FEATURE_STATE);
}
