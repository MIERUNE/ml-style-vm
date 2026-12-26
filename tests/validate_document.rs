use ml_style_vm::style::{
    Diagnostic, DiagnosticCode,
    DiagnosticCode::*,
    Severity::{self, Error, Warning},
    Style, lint, validate,
};
use serde_json::{Value, json};

fn expect(items: &[Diagnostic], level: Severity, code: DiagnosticCode, path: &str) {
    assert!(
        items.iter().any(|d| d.severity == level && d.code == code && d.path == path && !d.message.is_empty()),
        "missing {level:?} {code:?} at {path}: {items:#?}"
    );
}

fn line(paint: Value) -> Value {
    json!({"version":8,"sources":{"roads":{"type":"vector","url":"local://tilejson"}},
 "layers":[{"id":"road","type":"line","source":"roads","source-layer":"ways","paint":paint}]})
}

#[test]
fn checked_loading_preserves_diagnostics_and_distinguishes_errors_from_warnings() {
    let mut style = line(json!({"line-width":{"stops":[[0,1],[10,5]]}}));
    style["light"] = json!({"intensity":0.25});
    style["layers"].as_array_mut().unwrap().push(json!({"id":"edge","ref":"road"}));
    let warnings = validate(&style);
    assert!(!warnings.is_empty() && warnings.iter().all(|d| d.severity == Warning));
    for doc in [Style::parse(&style).unwrap(), Style::parse(style.clone()).unwrap()] {
        assert_eq!(doc.layers().len(), 2);
        assert_eq!(doc.sources()[0].0, "roads");
        assert_eq!(
            doc.light().unwrap().evaluate("intensity", &ml_style_vm::Environment::at_zoom(0.)).unwrap().as_f64(),
            Some(0.25)
        );
    }
    assert_eq!(ml_style_vm::style::StyleCompiler::new().compile(&style).into_parts().1, warnings);

    style["layers"][0]["filter"] = json!(["=="]);
    let errors = validate(&style);
    expect(&errors, Error, Compilation, "layers[0].filter");
    assert_eq!(Style::parse(&style).unwrap_err().as_ref(), errors);
    assert_eq!(Style::parse(style.clone()).unwrap_err().as_ref(), errors);
    assert!(Style::parse_lenient(style.clone()).layers()[0].filter().is_none());
    let (doc, diagnostics) = ml_style_vm::style::StyleCompiler::new().compile(&style).into_parts();
    assert_eq!(diagnostics, errors);
    assert_eq!(doc.layers().len(), 2);
    assert!(doc.layers().iter().all(|l| l.filter().is_none()));
}

#[test]
fn checked_owned_loading_moves_inline_data_and_metadata() {
    use ml_style_vm::{EvalContext, GlobalState, source::Source};
    let input = json!({
        "version":8, "metadata":{"description":"Places"}, "state":{"show":{"default":true}},
        "sources":{
            "g":{"type":"geojson","filter":["global-state","show"],
                "data":{"type":"FeatureCollection","features":[
                    {"type":"Feature","geometry":{"type":"Point","coordinates":[1,2]},"properties":{}}
                ]}},
            "v":{"type":"vector","url":"local://tiles"}
        },
        "layers":[{"id":"places","source":"g","type":"circle"}]
    });
    let features = input["sources"]["g"]["data"]["features"].as_array().unwrap().as_ptr();
    let label = input["metadata"]["description"].as_str().unwrap().as_ptr();
    let borrowed = Style::parse(&input).unwrap();
    assert_ne!(borrowed.metadata().unwrap()["description"].as_str().unwrap().as_ptr(), label);
    let doc = Style::parse(input).unwrap();
    assert_eq!(doc.metadata().unwrap()["description"].as_str().unwrap().as_ptr(), label);
    let [(id, Source::GeoJson(g)), (_, Source::Vector(_))] = doc.sources() else { panic!() };
    assert_eq!(id, "g");
    assert_eq!(g.data["features"].as_array().unwrap().as_ptr(), features);
    let filter = g.options.filter.as_ref().unwrap();
    assert!(!filter.evaluate(&EvalContext::default()).is_truthy());
    let ctx = EvalContext::default().with_global_state(GlobalState::from_values(&json!({"show": true})).unwrap());
    assert!(filter.evaluate(&ctx).is_truthy());
    assert_eq!(doc.layers()[0].id(), "places");
    // Cow<'_, Value> works for both borrowed and owned variants.
    let cow_input = std::borrow::Cow::Owned(json!({"version": 8, "sources": {}, "layers": []}));
    assert!(Style::parse(cow_input).is_ok());
}

#[test]
fn checked_loading_handles_missing_layers_and_invalid_roots() {
    for style in [Value::Null, json!([]), json!({}), json!({"version":8,"sources":{},"sky":42,"layers":false})] {
        let expected = validate(&style);
        assert_eq!(Style::parse(style.clone()).unwrap_err().as_ref(), expected);
        let (doc, diagnostics) = ml_style_vm::style::StyleCompiler::new().compile(&style).into_parts();
        assert_eq!(diagnostics, expected);
        assert!(doc.layers().is_empty());
    }
}

#[test]
fn reports_required_fields_without_mutation() {
    expect(&validate(&Value::Null), Error, Structure, "$");
    let items = validate(&json!({}));
    expect(&items, Error, Version, "version");
    expect(&items, Error, Structure, "sources");
    expect(&items, Error, Structure, "layers");
    let s =
        json!({"version":7,"sources":{},"layers":[{},{"type":"background","id":"x"},{"type":"background","id":"x"}]});
    let before = s.clone();
    let items = validate(&s);
    assert_eq!(before, s);
    assert_eq!(items, validate(&s));
    expect(&items, Error, Structure, "layers[0].id");
    expect(&items, Error, Compilation, "layers[0].type");
    expect(&items, Error, DuplicateLayer, "layers[2].id");
}

#[test]
fn source_lints_preserve_zoom_bounds_and_ignore_invalid_id_overrides() {
    for id in [json!(42), Value::Null] {
        let style = json!({"version":8,"sources":{"v":{
            "type":"vector","tiles":["local"],"promoteId":id,"minzoom":10,"maxzoom":2
        }},"layers":[]});
        assert!(validate(&style).is_empty());
        let issues = lint(&style);
        expect(&issues, Warning, PropertyType, r#"sources["v"].promoteId"#);
        expect(&issues, Warning, ZoomRange, r#"sources["v"].maxzoom"#);
        assert!(issues.iter().all(|d| d.severity == Warning));
        let doc = Style::parse(style).unwrap();
        let source = doc.sources()[0].1.tiled().unwrap();
        assert!(source.promote_id.is_none());
        let tile = source.tile_json(None);
        assert_eq!((tile.min_zoom, tile.max_zoom), (10., 2.));
    }
    let bad = json!({"version":8,"sources":{"v":{
        "type":"vector","tiles":["local"],"promoteId":{"roads":42}
    }},"layers":[]});
    expect(&validate(&bad), Error, Structure, r#"sources["v"].promoteId["roads"]"#);
    assert!(Style::parse(bad).is_err());
}

#[test]
fn validates_source_declarations_and_compatibility() {
    let s = json!({"version":8,"sources":{
       "bad.name":{"type":"vector","tiles":[3],"minzoom":10,"maxzoom":9},
       "dem":{"type":"raster-dem","url":"local://terrain"},
       "places":{"type":"geojson"},
       "roads":{"type":"vector","tiles":["local://tile"]}
    },"layers":[
       {"id":"a","type":"fill","source":"missing"},
       {"id":"b","type":"line","source":"dem"},
       {"id":"c","type":"hillshade","source":"dem"},
       {"id":"d","type":"line","source":"roads"},
       {"id":"e","type":"line","source":"places","source-layer":"a"},
       {"id":"f","type":"circle","source":"places","minzoom":8,"maxzoom":8}
    ]});
    let d = validate(&s);
    expect(&d, Error, Structure, r#"sources["bad.name"].tiles"#);
    expect(&lint(&s), Warning, ZoomRange, r#"sources["bad.name"].maxzoom"#);
    expect(&d, Error, Structure, r#"sources["places"].data"#);
    expect(&d, Error, UnknownSource, "layers[0].source");
    expect(&d, Error, SourceType, "layers[1].source");
    assert!(!d.iter().any(|d| d.path.starts_with("layers[2]")));
    expect(&d, Error, Structure, "layers[3].source-layer");
    expect(&lint(&s), Warning, SourceType, "layers[4].source-layer");
    expect(&lint(&s), Warning, ZoomRange, "layers[5].maxzoom");
}

#[test]
fn gl_js_accepts_empty_sources_and_unusable_layer_inputs_but_lint_explains_them() {
    let style = json!({"version":8,"sources":{
        "empty":{"type":"vector"}, "blank":{"type":"raster","tiles":[]},
        "g":{"type":"geojson","data":{"type":"FeatureCollection","features":[]}}
    },"layers":[
        {"id":"a","type":"line","source":"g","source-layer":"roads"},
        {"id":"b","type":"raster","source":"g"},
        {"id":"c","type":"line","source":"g","minzoom":10,"maxzoom":9},
        {"id":"d","type":"line","source":"g","minzoom":8,"maxzoom":8}
    ]});
    assert!(validate(&style).is_empty());
    assert_eq!(Style::parse(style.clone()).unwrap().layers().len(), 4);
    let issues = lint(&style);
    expect(&issues, Warning, Structure, r#"sources["empty"]"#);
    expect(&issues, Warning, Structure, r#"sources["blank"].tiles"#);
    expect(&issues, Warning, SourceType, "layers[0].source-layer");
    expect(&issues, Warning, SourceType, "layers[1].source");
    expect(&issues, Warning, ZoomRange, "layers[2].maxzoom");
    expect(&issues, Warning, ZoomRange, "layers[3].maxzoom");
}

#[test]
fn malformed_source_layer_and_out_of_range_zooms_still_fail() {
    for (field, value, code) in [
        ("minzoom", json!(-1), ZoomRange),
        ("maxzoom", json!(25), ZoomRange),
        ("source-layer", json!(false), SourceType),
    ] {
        let mut style = line(json!({}));
        style["sources"]["roads"] = json!({"type":"geojson","data":{}});
        style["layers"][0][field] = value;
        expect(&validate(&style), Error, code, &format!("layers[0].{field}"));
        assert!(Style::parse(style).is_err());
    }
}

#[test]
fn checks_type_enum_array_elements_and_expression_paths() {
    let mut s = line(json!({"line-width":"wide","line-translate":[1,false],"line-opacity":2,
    "line-dasharray":[2,-1],"line-blur":["+",1,"x"],"nonexistent":0}));
    s["layers"][0]["layout"] = json!({"line-cap":"fake"});
    let d = validate(&s);
    expect(&d, Error, PropertyType, r#"layers[0].paint["line-width"]"#);
    expect(&d, Error, PropertyType, r#"layers[0].layout["line-cap"]"#);
    expect(&d, Error, PropertyType, r#"layers[0].paint["line-translate"][1]"#);
    expect(&d, Error, PropertyRange, r#"layers[0].paint["line-opacity"]"#);
    expect(&d, Error, PropertyRange, r#"layers[0].paint["line-dasharray"][1]"#);
    expect(&d, Error, Compilation, r#"layers[0].paint["line-blur"][2]"#);
    expect(&d, Error, Compilation, r#"layers[0].paint["nonexistent"]"#);
}

#[test]
fn valid_forward_ref_and_invalid_ref_fields() {
    let mut s = line(json!({}));
    s["layers"].as_array_mut().unwrap().insert(0, json!({"id":"outline","ref":"road","paint":{"line-width":2}}));
    assert_eq!(validate(&s), []);
    s["layers"][0]["minzoom"] = json!(3);
    s["layers"][0]["maxzoom"] = json!(12);
    assert_eq!(validate(&s), []);
    for field in ["type", "source", "source-layer", "filter", "layout"] {
        let mut invalid = s.clone();
        invalid["layers"][0][field] = json!(null);
        expect(&validate(&invalid), Error, InvalidReference, &format!("layers[0].{field}"));
    }
    s["layers"][0]["layout"] = json!({});
    s["layers"].as_array_mut().unwrap().push(json!({"id":"next","ref":"outline"}));
    let d = validate(&s);
    expect(&d, Error, InvalidReference, "layers[0].layout");
    expect(&d, Error, InvalidReference, "layers[2].ref");
}

#[test]
fn warns_on_legacy_and_proven_dependencies_only() {
    let mut s = line(json!({"line-width":{"stops":[[0,1],[10,5]]}}));
    s["layers"][0]["layout"] = json!({"line-round-limit":1.5});
    let d = validate(&s);
    expect(&d, Warning, LegacyFunction, r#"layers[0].paint["line-width"]"#);
    expect(&d, Warning, Requires, r#"layers[0].layout["line-round-limit"]"#);
    assert!(d.iter().all(|x| x.severity == Warning));
    s["layers"][0]["layout"]["line-join"] = json!(["match", ["get", "class"], "road", "round", "miter"]);
    assert!(!validate(&s).iter().any(|x| x.code == Requires));
}

#[test]
fn valid_styles_and_runtime_values_are_not_rejected() {
    let s = line(json!({"line-opacity":["number",["get","opacity"]],"line-color":"red","line-translate":[1,2]}));
    assert_eq!(validate(&s), []);
    let d = validate(&line(json!({"line-translate":[1]})));
    expect(&d, Error, PropertyType, r#"layers[0].paint["line-translate"]"#);
}

#[test]
fn document_fields_match_upstream_diagnostics() {
    let fixture: Value = serde_json::from_str(include_str!("compatibility/validation.json")).unwrap();
    for case in fixture["cases"].as_array().unwrap() {
        let mut style = json!({"version":8,"sources":{},"layers":[]});
        style.as_object_mut().unwrap().extend(case["fields"].as_object().unwrap().clone());
        let errors: Vec<_> = validate(&style)
            .into_iter()
            .filter(|d| d.severity == Error)
            .map(|d| format!("{}: {}", d.path.replace("sources[\"map\"]", "sources.map"), d.message))
            .collect();
        assert_eq!(json!(errors), case["errors"], "{style}");
    }
}

#[test]
fn paint_transitions_require_an_eligible_property_and_valid_timing() {
    let valid = line(json!({"line-width-transition":{"duration":100,"delay":0}}));
    assert!(Style::parse(valid.clone()).is_ok());
    assert!(ml_style_vm::style::CompiledLayers::compile(&valid).1.is_empty());
    for paint in [
        json!({"line-width-transition":null}),
        json!({"line-width-transition":{"duration":-1}}),
        json!({"line-width-transition":{"delay":"fast"}}),
        json!({"line-width-transition":{"unknown":1}}),
        json!({"line-unknown-transition":{}}),
        json!({"line-gradient-transition":{}}),
    ] {
        assert!(Style::parse(line(paint.clone())).is_err(), "{paint}");
    }
}

#[test]
fn host_sources_skip_schema_checks_but_layer_validation_still_runs() {
    let mut style = json!({"version":8,"sources":{"screen":{"type":"canvas"}},
        "layers":[{"id":"screen","type":"raster","source":"screen"}]});
    assert!(Style::parse(style.clone()).is_ok());
    style["layers"][0]["paint"] = json!({"raster-opacity":2});
    assert!(Style::parse(style.clone()).is_err());
    style["layers"][0]["paint"] = json!({});
    style["sources"]["screen"] = json!({"type":"vector","tiles":["local"]});
    style["layers"][0]["source-layer"] = json!("roads");
    expect(&validate(&style), Error, SourceType, "layers[0].source");
    assert!(Style::parse(style).is_err());
}

#[test]
fn legacy_color_spaces_apply_to_hillshade_color_arrays() {
    let mut style = json!({"version":8,"sources":{"dem":{"type":"raster-dem","tiles":["local://{z}/{x}/{y}"]}},
    "layers":[{"id":"shade","type":"hillshade","source":"dem","paint":{
        "hillshade-shadow-color":{"colorSpace":"lab","stops":[[0,["red","blue"]],[10,["blue","red"]]]}
    }}]});
    let doc = Style::parse(style.clone()).unwrap();
    let result = doc.layers()[0].paint("hillshade-shadow-color").evaluate(&ml_style_vm::EvalContext::at_zoom(5.));
    let ml_style_vm::Value::ColorArray(colors) = result else { panic!("{result:?}") };
    use ml_style_vm::color::{Color, ColorSpace};
    let red = Color::parse("red").unwrap();
    let blue = Color::parse("blue").unwrap();
    assert_eq!(colors.len(), 2);
    assert_eq!(colors[0], Color::interpolate(&red, &blue, 0.5, ColorSpace::Lab));
    assert_eq!(colors[1], Color::interpolate(&blue, &red, 0.5, ColorSpace::Lab));
    style["layers"][0]["paint"]["hillshade-shadow-color"]["colorSpace"] = json!(1);
    assert!(Style::parse(style).is_err());
    assert!(Style::parse(line(json!({"line-width":{"colorSpace":"lab","stops":[[0,1],[10,2]]}}))).is_err());
}

#[test]
fn invalid_legacy_widths_fail_checked_loading() {
    for input in [
        json!({}),
        json!({"stops":[]}),
        json!({"stops":[[0]]}),
        json!({"stops":[[0,"bad"],[10,"oops"]]}),
        json!({"stops":[[0,-1]]}),
        json!({"stops":[[10,2],[0,4]]}),
        json!({"stops":[["a",1]]}),
        json!({"property":"x","type":"categorical","stops":[["a",1],["a",2]]}),
        json!({"type":"exponential","base":0,"stops":[[1,2]]}),
    ] {
        let style = line(json!({"line-width":input}));
        assert!(Style::parse(style.clone()).is_err(), "{input}");
        assert!(
            validate(&style)
                .iter()
                .any(|d| d.severity == Error && d.path.starts_with(r#"layers[0].paint["line-width"]"#)),
            "{input}"
        );
    }
}

#[test]
fn empty_size_stops_fall_back_to_a_constant() {
    use ml_style_vm::{Kind, style::Layout};
    let mut style = line(json!({}));
    style["layers"][0]["type"] = json!("symbol");
    style["layers"][0]["layout"] = json!({"icon-size":{"stops":[]}});
    assert!(Style::parse(style.clone()).is_err());
    let doc = Style::parse_lenient(style);
    assert_eq!(doc.layers()[0].layout(Layout::IconSize).curve().kind, Kind::Constant);
}

#[test]
fn repeated_numeric_stops_in_a_composite_function_are_valid() {
    let style = line(json!({"line-width":{"property":"rank","type":"exponential","stops":[
        [{"zoom":1,"value":0},2],[{"zoom":1,"value":0},2],
        [{"zoom":2,"value":0},3],[{"zoom":2,"value":4},6]
    ]}}));
    Style::parse(style).unwrap();
}

#[test]
fn composite_categories_interpolate_between_zoom_tables() {
    use ml_style_vm::{EvalContext, Feature, Kind, Properties, style::Paint};
    let doc = Style::parse(line(json!({"line-width":{"type":"categorical","property":"x","stops":[
        [{"zoom":0,"value":"a"},1],[{"zoom":10,"value":"a"},11]
    ]}})))
    .unwrap();
    let prop = doc.layers()[0].paint(Paint::LineWidth);
    let ml_style_vm::analysis::ZoomCurve { kind, stops, interpolation, .. } = prop.curve();
    assert_eq!(kind, Kind::Composite);
    assert_eq!(&*stops, &[0., 10.]);
    let t = interpolation.unwrap().factor(5., stops[0], stops[1]);
    assert_eq!(t, 0.5);
    let ml_style_vm::Value::Object(props) = ml_style_vm::Value::from_json(&json!({"x":"a"})) else { unreachable!() };
    let feature = Feature::new(Properties::Object(props));
    assert_eq!(prop.evaluate(&EvalContext::at_zoom(5.).with_feature(&feature)).as_f64(), Some(1. + 10. * t));
}

#[test]
fn geojson_expression_errors_preserve_valid_cluster_properties() {
    use ml_style_vm::source::Source;
    let style = json!({"version":8,"layers":[],"sources":{"places":{
        "type":"geojson","data":{"type":"FeatureCollection","features":[]},
        "filter":["typo",1],"cluster":true,
        "clusterProperties":{"broken":["typo",["typo",1]],"missing":["+"],"valid":["+",1]}
    }}});
    assert!(Style::parse(style.clone()).is_err());
    let (doc, diagnostics) = ml_style_vm::style::StyleCompiler::new().compile(&style).into_parts();
    assert_eq!(diagnostics, validate(&style));
    for field in [
        "filter[0]",
        r#"clusterProperties["broken"][0]"#,
        r#"clusterProperties["broken"][1][0]"#,
        r#"clusterProperties["missing"]"#,
    ] {
        expect(&diagnostics, Error, Compilation, &format!(r#"sources["places"].{field}"#));
    }
    for doc in [doc, Style::parse_lenient(style)] {
        let Source::GeoJson(src) = &doc.sources()[0].1 else { unreachable!() };
        assert!(src.options.filter.is_none());
        let props = &src.options.cluster.as_ref().unwrap().properties;
        assert_eq!(props.len(), 1);
        assert_eq!(&*props[0].name, "valid");
    }
}

#[test]
fn document_does_not_bind_state_defaults_in_geojson_expressions() {
    use ml_style_vm::{EvalContext, GlobalState, source::Source, style::StyleCompiler};
    let mut style = json!({"version":8,"layers":[],"state":{"scale":{"default":3}},
        "sources":{"points":{"type":"geojson","data":"points.json","cluster":true,
            "filter":["==",["global-state","scale"],3],
            "clusterProperties":{"v":[["global-state","scale"],["global-state","scale"]]}
        }}
    });
    let mut incremental = StyleCompiler::default();
    let ctx_match = EvalContext::default().with_global_state(GlobalState::from_values(&json!({"scale":3})).unwrap());
    let ctx_other = EvalContext::default().with_global_state(GlobalState::from_values(&json!({"scale":99})).unwrap());
    for scale in [3, 7] {
        style["state"]["scale"]["default"] = json!(scale);
        for doc in [
            Style::parse(style.clone()).unwrap(),
            Style::parse_lenient(style.clone()),
            ml_style_vm::style::StyleCompiler::new().compile(&style).into_parts().0,
            incremental.compile(&style).into_parts().0,
        ] {
            let Source::GeoJson(src) = &doc.sources()[0].1 else { unreachable!() };
            let filter = src.options.filter.as_ref().unwrap();
            assert!(!filter.evaluate(&EvalContext::default()).is_truthy());
            assert!(filter.evaluate(&ctx_match).is_truthy());
            assert!(!filter.evaluate(&ctx_other).is_truthy());
            let prop = &src.options.cluster.as_ref().unwrap().properties[0];
            assert_eq!(&*prop.name, "v");
            for expr in [&prop.map, &prop.reduce] {
                assert!(expr.evaluate(&EvalContext::default()).is_null());
                assert_eq!(expr.evaluate(&ctx_match).as_f64(), Some(3.));
                assert_eq!(expr.evaluate(&ctx_other).as_f64(), Some(99.));
            }
        }
    }
}

#[test]
fn background_ignores_source_references_but_checks_field_types() {
    let mut style = json!({"version":8,"sources":{},"layers":[
        {"id":"bg","type":"background","source":"unused","source-layer":"roads"}
    ]});
    Style::parse(style.clone()).unwrap();
    for field in ["source", "source-layer"] {
        style["layers"][0][field] = json!(false);
        expect(&validate(&style), Error, SourceType, &format!("layers[0].{field}"));
    }
}

#[test]
fn cluster_expression_context_is_checked_only_for_enabled_clusters() {
    use ml_style_vm::source::Source;
    let mut style = json!({"version":8,"layers":[],"sources":{"s":{
        "type":"geojson","data":"points.json",
        "clusterProperties":{"bad":[["zoom"],["feature-state","n"]],
            "nested":[["+",["feature-state","n"],1],["+",["zoom"],1]],
            "valid":["+",["get","n"]]}
    }}});
    Style::parse(style.clone()).unwrap();
    style["sources"]["s"]["cluster"] = json!(false);
    Style::parse(style.clone()).unwrap();
    style["sources"]["s"]["cluster"] = json!(true);
    assert!(Style::parse(style.clone()).is_err());
    let (doc, issues) = ml_style_vm::style::StyleCompiler::new().compile(&style).into_parts();
    assert_eq!(issues, validate(&style));
    for name in ["bad", "nested"] {
        for index in 0..2 {
            expect(&issues, Error, Compilation, &format!(r#"sources["s"].clusterProperties["{name}"][{index}]"#));
        }
    }
    for doc in [doc, Style::parse_lenient(style)] {
        let Source::GeoJson(s) = &doc.sources()[0].1 else { unreachable!() };
        let props = &s.options.cluster.as_ref().unwrap().properties;
        assert_eq!(props.len(), 1);
        assert_eq!(&*props[0].name, "valid");
    }
}

#[test]
fn geojson_invalid_legacy_comparison_explains_expression_syntax() {
    let style = json!({"version":8,"layers":[],"sources":{"s":{
        "type":"geojson","data":"points.json","filter":["==","a",1]
    }}});
    let errors = Style::parse(style).err().unwrap();
    assert!(errors.iter().any(|d| d.message.contains(r#"["get", "key"]"#)), "{errors:?}");
}

#[test]
fn composite_symbol_blending_is_linear_even_with_an_exponential_base() {
    use ml_style_vm::{EvalContext, Feature, Interpolation, Properties, style::Layout};
    let function = json!({"type":"exponential","base":2,"property":"x","stops":[
        [{"zoom":0,"value":0},1],[{"zoom":0,"value":1},2],
        [{"zoom":2,"value":0},10],[{"zoom":2,"value":1},11]
    ]});
    let doc = Style::parse(json!({"version":8,"sources":{"s":{"type":"geojson","data":"points.json"}},
        "layers":[{"id":"s","type":"symbol","source":"s","layout":{"icon-size":function,"text-size":function}}]}))
    .unwrap();
    let feature = Feature::new(Properties::Object(std::sync::Arc::new(
        [("x".into(), ml_style_vm::Value::Number(0.))].into_iter().collect(),
    )));
    let spec: serde_json::Value = serde_json::from_str(include_str!("../reference/v8.json")).unwrap();
    let ctx = EvalContext::at_zoom(1.).with_feature(&feature);
    for (key, name) in [(Layout::IconSize, "icon-size"), (Layout::TextSize, "text-size")] {
        let prop = doc.layers()[0].layout(key);
        let curve = prop.curve();
        assert!(matches!(curve.interpolation, Some(Interpolation::Linear)));
        assert_eq!(curve.interpolation.unwrap().factor(1., 0., 2.), 0.5);
        assert_eq!(prop.evaluate(&ctx).as_f64(), Some(4.));
        let converted =
            ml_style_vm::compile_property_expression(&function, &spec["layout_symbol"][name], None).unwrap();
        assert_eq!(converted.evaluate(&ctx).as_f64(), Some(5.5));
    }
}

#[test]
fn skipped_definitions_do_not_shift_validation_paths_or_sharing_indices() {
    let style = json!({"version":8,"sources":{},"layers":[
        {"id":"missing"},
        {"id":"background","type":"background"},
        {"id":"broken","type":42},
        {"id":"copy","ref":"background"},
        {"id":"invalid","type":"line","source":"unknown","minzoom":10,"maxzoom":2}
    ]});
    let (doc, issues) = ml_style_vm::style::StyleCompiler::new().compile(&style).into_parts();
    assert_eq!(validate(&style), issues);
    expect(&issues, Error, Compilation, "layers[0].type");
    expect(&issues, Error, Compilation, "layers[2].type");
    expect(&issues, Error, UnknownSource, "layers[4].source");
    expect(&lint(&style), Warning, ZoomRange, "layers[4].maxzoom");
    assert_eq!(doc.layers().len(), 3);
    assert_eq!(doc.layers()[1].layout_group_index(), 0);
    assert_eq!(doc.layers()[1].layout_zoom_group_index(), 0);
    assert_eq!(doc.layers()[2].layout_group_index(), 2);
}

#[test]
fn nested_diagnostics_keep_property_and_stop_indices_in_order() {
    let style = line(json!({
        "line-width":{"type":"categorical","property":"class","default":"bad","stops":[
            [{"zoom":1,"value":"a"},3],[{"zoom":1,"value":"a"},"bad"]
        ]},
        "line-width-transition":{"duration":-1}
    }));
    let issues = validate(&style);
    let paths: Vec<_> = issues.iter().filter(|d| d.severity == Error).map(|d| d.path.as_str()).collect();
    assert_eq!(
        paths,
        [
            r#"layers[0].paint["line-width"].default"#,
            r#"layers[0].paint["line-width"].stops[1][1]"#,
            r#"layers[0].paint["line-width"].stops[1][0].value"#,
            r#"layers[0].paint["line-width-transition"].duration"#,
        ]
    );
}

#[test]
fn folded_layer_values_are_lint_warnings_only() {
    use ml_style_vm::style::lint;
    let mut style = line(json!({
        "line-width":["literal",-1],
        "line-opacity":["+",1,1],
        "line-gap-width":["/",1,0],
        "line-dasharray":["literal",[2,-1]],
        "line-offset":["get","offset"]
    }));
    style["layers"][0]["layout"] = json!({"line-cap":["concat","bo","gus"], "line-join":["literal","bogus"]});
    assert!(validate(&style).is_empty(), "{:?}", validate(&style));
    Style::parse(style.clone()).unwrap();
    let d = lint(&style);
    for path in [
        r#"layers[0].paint["line-width"][1]"#,
        r#"layers[0].paint["line-opacity"]"#,
        r#"layers[0].paint["line-gap-width"]"#,
        r#"layers[0].paint["line-dasharray"][1][1]"#,
    ] {
        expect(&d, Warning, PropertyRange, path);
    }
    expect(&d, Warning, PropertyType, r#"layers[0].layout["line-cap"]"#);
    expect(&d, Warning, PropertyType, r#"layers[0].layout["line-join"][1]"#);
    assert_eq!(d.len(), 6);
}

#[test]
fn empty_image_source_still_requires_coordinates() {
    use ml_style_vm::source::Source;
    let mut style =
        json!({"version":8,"layers":[],"sources":{"s":{"type":"image","coordinates":[[0,1],[1,1],[1,0],[0,0]]}}});
    let doc = Style::parse(style.clone()).unwrap();
    let Source::Image(image) = &doc.sources()[0].1 else { panic!() };
    assert_eq!(image.url, None);
    for bad in [json!(null), json!(123)] {
        style["sources"]["s"]["url"] = bad;
        expect(&validate(&style), Error, Structure, r#"sources["s"].url"#);
    }
    style["sources"]["s"] = json!({"type":"image"});
    assert!(Style::parse(style).is_err());
}

#[test]
fn feature_state_is_a_paint_input_only_in_style_layers() {
    let mut style = json!({"version":8,"sources":{"s":{"type":"geojson","data":"points.json"}},
        "layers":[{"id":"l","type":"line","source":"s",
        "filter":["==",["feature-state","selected"],true],
        "layout":{"line-sort-key":["number",["feature-state","sort"],1]},
        "paint":{"line-width":["number",["feature-state","width"],1]}}]});
    let errors = validate(&style);
    expect(&errors, Error, Compilation, "layers[0].filter");
    expect(&errors, Error, Compilation, r#"layers[0].layout["line-sort-key"]"#);
    style["layers"][0].as_object_mut().unwrap().remove("filter");
    style["layers"][0].as_object_mut().unwrap().remove("layout");
    Style::parse(style).unwrap();
}

#[test]
fn constant_declarations_require_literals() {
    for (ty, section, key, literal) in [
        ("fill", "paint", "fill-layer-blend", json!("normal")),
        ("line", "paint", "line-layer-blend", json!("normal")),
        ("raster", "paint", "raster-layer-blend", json!("normal")),
        ("heatmap", "layout", "heatmap-geometry-mode", json!("point")),
        ("fill-extrusion", "layout", "fill-extrusion-rounded-corner-distance", json!(0)),
    ] {
        let source =
            if ty == "raster" { json!({"type":"raster","tiles":["x"]}) } else { json!({"type":"geojson","data":"x"}) };
        let mut style = json!({"version":8,"sources":{"s":source},"layers":[{"id":"l","type":ty,"source":"s",section:{key:literal}}]});
        Style::parse(style.clone()).unwrap();
        for value in [json!(["literal", literal]), json!({"stops":[[0,literal]]})] {
            style["layers"][0][section][key] = value;
            expect(&validate(&style), Error, Compilation, &format!("layers[0].{section}[{key:?}]"));
        }
    }
}

#[test]
fn source_expressions_cannot_read_camera_inputs() {
    for op in ["pitch", "bearing", "distance-from-camera"] {
        let style = json!({"version":8,"layers":[],"sources":{"s":{"type":"geojson","data":"points.json",
            "filter":[">",[op],0],"cluster":true,"clusterProperties":{"n":[[op],[op]]}}}});
        let errors = validate(&style);
        for path in [
            r#"sources["s"].filter"#,
            r#"sources["s"].clusterProperties["n"][0]"#,
            r#"sources["s"].clusterProperties["n"][1]"#,
        ] {
            expect(&errors, Error, Compilation, path);
        }
    }
}

#[test]
fn empty_tile_sources_and_empty_layer_ranges_are_valid() {
    for ty in ["vector", "raster", "raster-dem"] {
        let mut style = json!({"version":8,"sources":{"s":{"type":ty}},"layers":[]});
        Style::parse(style.clone()).unwrap();
        style["sources"]["s"]["tiles"] = json!([]);
        Style::parse(style.clone()).unwrap();
        for bad in [json!([123]), json!("url"), json!(null)] {
            style["sources"]["s"]["tiles"] = bad;
            expect(&validate(&style), Error, Structure, r#"sources["s"].tiles"#);
        }
    }
    for max in [7, 8] {
        let style =
            json!({"version":8,"sources":{},"layers":[{"id":"empty","type":"background","minzoom":8,"maxzoom":max}]});
        Style::parse(style.clone()).unwrap();
        expect(&lint(&style), Warning, ZoomRange, "layers[0].maxzoom");
    }
}

#[test]
fn upstream_style_documents_match_validation_outcomes() {
    let fixture: Value = serde_json::from_str(include_str!("compatibility/validation.json")).unwrap();
    let documents = fixture["upstream"].as_array().unwrap();
    assert!(!documents.is_empty());
    for case in documents {
        let issues = validate(&case["style"]);
        let valid = !issues.iter().any(|issue| issue.severity == Error);
        assert_eq!(valid, case["valid"], "{}: {issues:?}", case["name"]);
    }
}

#[test]
fn line_gradient_requires_geojson_line_metrics() {
    let mut style = line(json!({"line-gradient":["interpolate",["linear"],["line-progress"],0,"red",1,"blue"]}));
    let id = style["layers"][0]["source"].as_str().unwrap().to_owned();
    for source in [
        json!({"type":"vector"}),
        json!({"type":"geojson","data":{}}),
        json!({"type":"geojson","data":{},"lineMetrics":false}),
    ] {
        style["sources"][&id] = source;
        expect(&validate(&style), Error, SourceType, r#"layers[0].paint["line-gradient"]"#);
    }
    style["sources"][&id]["lineMetrics"] = json!(true);
    assert!(Style::parse(style).is_ok());
}

#[test]
fn custom_dem_parameters_and_empty_video_urls() {
    let mut style = json!({"version":8,"sources":{
        "dem":{"type":"raster-dem","redFactor":0,"greenFactor":1,"blueFactor":2,"baseShift":3},
        "video":{"type":"video","urls":[],"coordinates":[[0,0],[1,0],[1,1],[0,1]]}
    },"layers":[]});
    for encoding in [None, Some("mapbox"), Some("terrarium")] {
        if let Some(name) = encoding {
            style["sources"]["dem"]["encoding"] = json!(name);
        }
        let issues = validate(&style);
        for key in ["redFactor", "greenFactor", "blueFactor", "baseShift"] {
            expect(&issues, Error, Structure, &format!(r#"sources["dem"].{key}"#));
        }
    }
    style["sources"]["dem"]["encoding"] = json!("custom");
    assert!(Style::parse(style.clone()).is_ok());
    style["sources"]["video"]["urls"] = json!([1]);
    assert!(Style::parse(style).is_err());
}

#[test]
fn font_outputs_must_be_enumerable_in_every_branch() {
    let mut style = json!({"version":8, "glyphs":"local://glyphs/{fontstack}/{range}.pbf",
        "sources":{"s":{"type":"geojson","data":{}}},
        "layers":[{"type":"symbol","id":"labels","source":"s","layout":{"text-field":"label"}}]});
    for fonts in [
        json!(["match", ["get", "lang"], "ja", ["literal", ["JP"]], ["literal", ["EN"]]]),
        json!(["case", ["has", "lang"], ["literal", ["A"]], ["literal", ["B"]]]),
        json!(["step", ["zoom"], ["literal", ["A"]], 10, ["literal", ["B"]]]),
    ] {
        style["layers"][0]["layout"]["text-font"] = fonts;
        assert!(Style::parse(style.clone()).is_ok(), "{:?}", validate(&style));
    }
    for fonts in [
        json!(["get", "font"]),
        json!(["match", ["get", "lang"], "ja", ["literal", ["JP"]], ["array", "string", ["get", "font"]]]),
        json!(["array", "string", ["coalesce", ["get", "a"], ["get", "b"]]]),
        json!({"type":"identity","property":"font"}),
    ] {
        style["layers"][0]["layout"]["text-font"] = fonts;
        expect(&validate(&style), Error, Compilation, r#"layers[0].layout["text-font"]"#);
    }
}

#[test]
fn ref_layer_gradient_skips_the_parent_source_check() {
    let mut style = line(json!({}));
    style["layers"].as_array_mut().unwrap().push(json!({"id":"copy","ref":"road","paint":{"line-gradient":"red"}}));
    assert!(Style::parse(style).is_ok());
}

#[test]
fn isolated_upstream_fields_match_validation_outcomes() {
    let fixture: Value = serde_json::from_str(include_str!("compatibility/validation.json")).unwrap();
    let cases = fixture["isolated"].as_array().unwrap();
    assert!(!cases.is_empty());
    let mut extra_acceptances = Vec::new();
    for case in cases {
        let name = case["name"].as_str().unwrap();
        let issues = validate(&case["style"]);
        let valid = !issues.iter().any(|issue| issue.severity == Error);
        if case["valid"].as_bool().unwrap() {
            assert!(valid, "{name}: {issues:?}");
        } else if valid {
            extra_acceptances.push(name);
        }
    }
    extra_acceptances.sort_unstable();
    // Check the exact differences in both directions, including stale exceptions.
    assert_eq!(
        extra_acceptances,
        [
            // The DEM source has an extra "constructor" field.
            "malformed-sources.input.json/sources.dem",
            // GL JS delegates source types outside the schema to the host.
            "sources.input.json/sources.canvas",
            "sources.input.json/sources.invalid-type",
        ]
    );
}

#[test]
fn malformed_legacy_filters_are_rejected_before_lowering_can_hide_them() {
    for (filter, suffix) in [
        (json!({}), ""),
        (json!([]), ""),
        (json!(["any", [], ["==", "kind", "street"]]), "[1]"),
        (json!(["none", ["==", "kind", "street"], ["case", true, true, false]]), "[2][0]"),
        (json!(["==", "$type", "MultiPoint"]), "[2]"),
        (json!(["!in", "$type", "Point", "bad"]), "[3]"),
        (json!(["<", "$type", "Polygon"]), ""),
        (json!(["none", ["has", "x", "y"]]), "[1]"),
        (json!(["none", ["==", "x"]]), "[1]"),
        (json!(["!has", 42]), "[1]"),
        (json!(["==", "kind", null]), "[2]"),
    ] {
        let mut style = line(json!({}));
        style["layers"][0]["filter"] = filter;
        expect(&validate(&style), Error, Structure, &format!("layers[0].filter{suffix}"));
        assert!(Style::parse(style).is_err());
    }
    // Runtime compilation remains permissive, including the historical empty-filter fallback.
    let filter = ml_style_vm::compile_filter(&json!(["any", []]), None).unwrap();
    assert!(filter.evaluate(&ml_style_vm::EvalContext::default()).is_truthy());
}

#[test]
fn filter_syntax_is_classified_once_for_the_whole_tree() {
    for filter in [
        json!(true),
        json!(false),
        json!(["any"]),
        json!(["none"]),
        json!(["none", ["in", "$type", "Point", "LineString", "Polygon"], ["!has", "kind"]]),
        json!(["any", ["==", ["get", "x"], null], ["case", ["has", "y"], true, false]]),
        json!(["all", ["==", "kind", "street"], ["==", ["get", "class"], "primary"]]),
    ] {
        let mut style = line(json!({}));
        style["layers"][0]["filter"] = filter;
        assert!(Style::parse(style.clone()).is_ok(), "{style}: {:?}", validate(&style));
    }
}

#[test]
fn hillshade_arrays_and_raster_resampling_are_checked_per_declaration() {
    let mut style = json!({"version":8,"sources":{"dem":{"type":"raster-dem","tiles":["x"]}},
        "layers":[{"type":"hillshade","source":"dem","id":"shade","paint":{}}]});
    for (key, value) in [
        ("hillshade-illumination-altitude", json!(45)),
        ("hillshade-illumination-direction", json!(90)),
        ("hillshade-highlight-color", json!("white")),
        ("hillshade-shadow-color", json!("black")),
    ] {
        style["layers"][0]["paint"][key] = json!([]);
        expect(&validate(&style), Error, PropertyType, &format!("layers[0].paint[{key:?}]"));
        style["layers"][0]["paint"][key] = json!([value]);
        assert!(Style::parse(style.clone()).is_ok());
        style["layers"][0]["paint"][key] = value;
        assert!(Style::parse(style.clone()).is_ok());
    }
    style["sources"]["dem"]["type"] = json!("raster");
    style["layers"][0]["type"] = json!("raster");
    for key in ["resampling", "raster-resampling"] {
        style["layers"][0]["paint"] = json!({(key):"nearest"});
        assert!(Style::parse(style.clone()).is_ok());
    }
    style["layers"][0]["paint"]["resampling"] = json!("linear");
    expect(&validate(&style), Error, Structure, "layers[0].paint");
}

#[test]
fn null_paint_is_invalid_in_documents_but_compiles_to_the_default() {
    use ml_style_vm::{
        EvalContext,
        style::{CompiledLayers, Paint},
    };
    for (ty, name, key, default) in
        [("circle", "circle-radius", Paint::CircleRadius, 5.0), ("fill", "fill-opacity", Paint::FillOpacity, 1.0)]
    {
        let mut style = line(json!({(name): null}));
        style["layers"][0]["type"] = json!(ty);
        let errors = validate(&style);
        expect(&errors, Error, PropertyType, &format!("layers[0].paint[{name:?}]"));
        assert_eq!(Style::parse(style.clone()).unwrap_err().as_ref(), errors);

        let (layers, diagnostics) = CompiledLayers::compile(&style);
        assert!(diagnostics.is_empty());
        assert_eq!(layers[0].paint(key).evaluate(&EvalContext::default()).as_f64(), Some(default));

        style["layers"][0]["paint"] = json!({});
        assert!(Style::parse(style).is_ok());
    }
}

#[test]
fn identity_functions_validate_base_and_color_space() {
    let symbol = |layout: Value| {
        json!({"version":8,"sources":{"s":{"type":"geojson","data":{"type":"FeatureCollection","features":[]}}},
            "layers":[{"id":"l","type":"symbol","source":"s","layout":layout}]})
    };
    assert!(Style::parse(symbol(json!({"text-field":{"type":"identity","property":"p"}}))).is_ok());
    for function in [
        json!({"type":"identity","property":"p","base":"2"}),
        json!({"type":"identity","property":"p","base":0}),
        json!({"type":"identity","property":"p","colorSpace":"lab"}),
    ] {
        assert!(Style::parse(symbol(json!({"text-field":function}))).is_err(), "{function}");
    }
    assert!(Style::parse(line(json!({"line-color":{"type":"identity","property":"p","colorSpace":1}}))).is_err());
}

#[test]
fn lint_warns_on_unknown_root_transition_and_closed_source_fields() {
    let style = json!({
        "version": 8,
        "id": "demo-style",
        "unknownRoot": true,
        "transition": {"duration": 300, "extra": 1},
        "sources": {
            "g": {"type": "geojson", "data": {"type": "FeatureCollection", "features": []}, "typo": 1},
            "img": {"type": "image", "url": "local://img.png", "coordinates": [[0,1],[1,1],[1,0],[0,0]], "extra": true},
            "v": {"type": "vector", "url": "local://tiles", "tilejson": "3.0.0", "customTileKey": 1},
            "empty": {"type": "vector", "tiles": []},
            "custom": {"type": "host-custom", "anything": 123}
        },
        "layers": [
            {"id": "a", "type": "circle", "source": "g"},
            {"id": "b", "type": "raster", "source": "img"},
            {"id": "c", "type": "line", "source": "v", "source-layer": "roads"},
            {"id": "e", "type": "line", "source": "empty", "source-layer": "roads"},
            {"id": "d", "type": "line", "source": "custom"}
        ]
    });
    assert!(validate(&style).is_empty());
    let issues = lint(&style);
    expect(&issues, Warning, UnknownProperty, "id");
    expect(&issues, Warning, UnknownProperty, "unknownRoot");
    expect(&issues, Warning, UnknownProperty, "transition.extra");
    expect(&issues, Warning, UnknownProperty, r#"sources["g"].typo"#);
    expect(&issues, Warning, UnknownProperty, r#"sources["img"].extra"#);
    // Resource-structure warnings remain Structure, separate from UnknownProperty and PropertyType.
    expect(&issues, Warning, Structure, r#"sources["empty"].tiles"#);
    // Tiled sources allow TileJSON extensions ('*') and unknown source types stay host-defined.
    assert!(!issues.iter().any(|d| d.path.contains(r#"sources["v"]"#)));
    assert!(!issues.iter().any(|d| d.path.contains(r#"sources["custom"]"#)));
    assert!(issues.iter().all(|d| d.severity == Warning));
}
