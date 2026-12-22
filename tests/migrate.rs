use ml_style_vm::{
    EvalContext, Feature, GeometryType, Properties, Value, compile_filter, compile_property_expression,
    style::{DiagnosticCode, Severity, migrate},
};
use serde_json::{Value as J, json};

fn feature(properties: J) -> Feature {
    let Value::Object(props) = Value::from_json(&properties) else { unreachable!() };
    Feature::new(Properties::Object(props))
}

#[test]
fn functions_keep_zoom_values_and_missing_property_defaults() {
    let spec = json!({"type":"number","default":1,"property-type":"data-driven","expression":{"interpolated":true,"parameters":["zoom","feature"]}});
    for function in [
        json!({"base":1.5,"stops":[[1,0],[8,6],[14,12]]}),
        json!({"type":"interval","stops":[[2,7],[9,4]]}),
        json!({"type":"identity","property":"k"}),
        json!({"type":"categorical","property":"k","stops":[["road",4],["water",3]],"default":2}),
        json!({"type":"categorical","property":"k","stops":[[true,4],[false,3]]}),
        json!({"property":"k","stops":[[0,3],[5,7]]}),
    ] {
        let mut style =
            json!({"layers":[{"id":"child","ref":"base","paint":{"line-width":function}},{"id":"base","type":"line"}]});
        let original = ml_style_vm::style::CompiledLayers::compile(&style).0;
        let report = migrate(&mut style);
        assert_eq!(report.converted_functions, 1, "{report:?}");
        let old = original[0].paint("line-width");
        let new = compile_property_expression(&style["layers"][0]["paint"]["line-width"], &spec, None).unwrap();
        for props in [json!({}), json!({"k":"road"}), json!({"k":2}), json!({"k":true}), json!({"k":null})] {
            let f = feature(props);
            let mut ctx = EvalContext::default().with_feature(&f);
            for z in [0., 2., 5.5, 9., 16.] {
                ctx.set_zoom(z);
                assert_eq!(old.evaluate(&ctx).to_json(), new.evaluate(&ctx).to_json(), "{style}");
            }
        }
        assert_eq!(migrate(&mut style), Default::default());
    }
}

#[test]
fn filter_groups_preserve_missing_mistyped_and_metadata_inputs() {
    for filter in [
        json!(["any", [">", "k", 1], ["==", "$type", "Point"]]),
        json!(["none", ["in", "k", "road", "water"], ["has", "$id"]]),
        json!(["all", ["!in", "k", 0, 2], ["!=", "$id", 7], ["!has", "x"]]),
        json!(["none", ["<", "k", "z"]]),
        json!(["==", "k", 2]),
    ] {
        let mut style = json!({"layers":[{"filter":filter}]});
        let report = migrate(&mut style);
        assert_eq!(report.converted_filters, 1, "{report:?}");
        assert!(!style.to_string().contains("filter-"));
        let old = compile_filter(&filter, None).unwrap();
        let new = compile_filter(&style["layers"][0]["filter"], None).unwrap();
        for props in
            [json!({}), json!({"k":2}), json!({"k":null}), json!({"k":"road"}), json!({"k":{}}), json!({"k":[]})]
        {
            let mut f = feature(props);
            for id in [None, Some(Value::Number(7.))] {
                f.geometry_type = Some(if id.is_some() { GeometryType::Point } else { GeometryType::Polygon });
                f.id = id;
                let ctx = EvalContext::default().with_feature(&f);
                assert_eq!(old.evaluate(&ctx).to_json(), new.try_evaluate(&ctx).unwrap().to_json(), "{style}");
            }
        }
        assert_eq!(migrate(&mut style), Default::default());
    }
}

#[test]
fn only_symbol_templates_are_expanded() {
    let mut style = json!({"metadata":{"text-field":"{name}"},"layers":[{"type":"symbol","layout":{
        "text-field":"駅 {name}","icon-image":"{icon}","text-font":["{name}"]},"filter":["==",["get","kind"],"x"]}]});
    let report = migrate(&mut style);
    assert_eq!(report.converted_tokens, 2, "{report:?}");
    let layout = &style["layers"][0]["layout"];
    assert_eq!(layout["text-field"], json!(["concat", "駅 ", ["get", "name"]]));
    assert_eq!(layout["icon-image"], json!(["to-string", ["get", "icon"]]));
    assert_eq!(layout["text-font"], json!(["{name}"]));
    assert_eq!(style["metadata"]["text-field"], "{name}");
    assert_eq!(report.converted_filters, 0);
    assert_eq!(migrate(&mut style), Default::default());
}

#[test]
fn unsafe_declarations_are_reported_and_preserved() {
    for f in [
        json!({"stops":[[14,10],[14.0,12],[20,14]]}),
        json!({"stops":[[14,10],[12,4]]}),
        json!({"stops":[[1]]}),
        json!({"type":"categorical","property":"k","stops":[["a",1],["b",2],["a",3]]}),
        json!({"property":"k","base":2,"stops":[[{"zoom":3,"value":1},5]]}),
    ] {
        let mut style = json!({"layers":[{"type":"line","paint":{"line-width":f},"filter":["none",false]}]});
        let before = style.clone();
        let report = migrate(&mut style);
        assert_eq!(style, before);
        assert_eq!(report.skipped.len(), 2);
        assert_eq!(report.skipped[0].path, "layers[0].filter");
        assert_eq!(report.skipped[1].path, r#"layers[0].paint["line-width"]"#);
        assert!(report.skipped.iter().all(|d| d.severity == Severity::Warning
            && d.code == DiagnosticCode::MigrationSkipped
            && !d.message.is_empty()));
    }
}

#[test]
fn migrated_filters_and_functions_match_upstream_style_spec_and_compile_to_vm() {
    use ml_style_vm::{analysis::ExecutionPath, style::CompiledLayers};

    let fixture: J = serde_json::from_str(include_str!("compatibility/migrate.json")).unwrap();
    let make_feature = |entry: &J| {
        let mut f = feature(entry["properties"].clone());
        f.geometry_type = match entry["type"].as_u64() {
            Some(1) => Some(GeometryType::Point),
            Some(2) => Some(GeometryType::LineString),
            Some(3) => Some(GeometryType::Polygon),
            _ => None,
        };
        if let Some(id) = entry.get("id") {
            f.id = Some(Value::from_json(id));
        }
        f
    };

    let filter_features: Vec<_> = fixture["filter_features"].as_array().unwrap().iter().map(make_feature).collect();
    for case in fixture["filters"].as_array().unwrap() {
        let mut style = json!({"layers": [{"id": "l", "type": "line", "filter": case["filter"]}]});
        let report = migrate(&mut style);
        // Legacy `== null` / `!= null` distinguishes present null from absent properties
        // and is intentionally skipped; all other legacy filters must convert cleanly.
        let skipped_null = matches!(
            case["filter"].as_array().map(Vec::as_slice),
            Some([op, _, val]) if matches!(op.as_str(), Some("==" | "!=")) && val.is_null()
        );
        let already_expr = matches!(
            case["filter"].as_array().map(Vec::as_slice),
            Some([op, key]) if op.as_str() == Some("has") && key.as_str().is_some_and(|k| !k.starts_with('$'))
        );
        if skipped_null {
            assert_eq!(report.converted_filters, 0, "{case}");
            assert_eq!(report.skipped.len(), 1, "{case}");
        } else if already_expr {
            assert_eq!(report.converted_filters, 0, "{case}");
            assert!(report.skipped.is_empty(), "{case}");
        } else {
            assert_eq!(report.converted_filters, 1, "{case}");
        }
        let migrated = compile_filter(&style["layers"][0]["filter"], None).unwrap();
        // Every migrated legacy filter must stay on the compiled VM path (PR #55).
        assert_eq!(migrated.explain().execution, ExecutionPath::Compiled, "{}", style["layers"][0]["filter"]);
        for (f, expected) in filter_features.iter().zip(case["outputs"].as_array().unwrap()) {
            let ctx = EvalContext::at_zoom(12.).with_feature(f);
            assert_eq!(migrated.try_evaluate(&ctx).unwrap().is_truthy(), expected.as_bool().unwrap(), "{style} {f:?}");
        }
    }

    let zooms: Vec<f64> = fixture["zooms"].as_array().unwrap().iter().map(|z| z.as_f64().unwrap()).collect();
    let prop_features: Vec<_> = fixture["prop_features"].as_array().unwrap().iter().map(make_feature).collect();
    for case in fixture["functions"].as_array().unwrap() {
        let layer_type = case["layerType"].as_str().unwrap();
        let section = case["section"].as_str().unwrap();
        let property = case["property"].as_str().unwrap();
        let mut style = json!({"layers": [{"id": "l", "type": layer_type, section: {property: case["value"]}}]});
        let report = migrate(&mut style);
        // Composite stops are intentionally skipped by `migrate` (see docs/compatibility.md),
        // while direct evaluation via `PropertyValue::evaluate` still matches upstream.
        let is_composite = case["value"]["stops"][0][0].is_object();
        if is_composite {
            assert_eq!(report.converted_functions, 0, "{case}");
            assert_eq!(report.skipped.len(), 1, "{case}");
        } else {
            assert_eq!(report.converted_functions, 1, "{case}");
        }
        let layers = CompiledLayers::compile(&style).0;
        let prop = if section == "paint" { layers[0].paint(property) } else { layers[0].layout(property) };
        for (zi, &zoom) in zooms.iter().enumerate() {
            for (fi, f) in prop_features.iter().enumerate() {
                let ctx = EvalContext::at_zoom(zoom).with_feature(f);
                let actual = prop.evaluate(&ctx);
                let expected = &case["outputs"][zi][fi];
                match actual {
                    Value::Number(n) => {
                        let want = expected.as_f64().unwrap();
                        assert!((n - want).abs() < 1e-11, "{case} z={zoom} f={fi}: {n} vs {want}");
                    }
                    Value::Color(c) => {
                        let got = c.premultiplied_rgba();
                        let want = expected.as_array().unwrap();
                        for ch in 0..4 {
                            let w = want[ch].as_f64().unwrap();
                            assert!((got[ch] - w).abs() < 1e-11, "{case} z={zoom} f={fi}[{ch}]: {} vs {w}", got[ch]);
                        }
                    }
                    other => assert_eq!(other.to_json(), *expected, "{case} z={zoom} f={fi}"),
                }
            }
        }
    }
}
