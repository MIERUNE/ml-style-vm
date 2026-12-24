use ml_style_vm::{CanonicalTileId, EvalContext, Feature, GeometryType, Value, compile_expression};
use serde_json::json;

const WORLD: CanonicalTileId = CanonicalTileId { z: 0, x: 0, y: 0 };

#[test]
fn to_number_uses_the_same_string_rules_for_constants_and_attributes() {
    let spec = json!({"type":"number"});
    let dynamic = compile_expression(&json!(["to-number", ["get", "n"], -1]), &spec, None).unwrap();
    for (text, expected) in
        [("0x+1", -1.), ("0b+1", -1.), ("0o+7", -1.), ("\u{85}1", -1.), ("0x10000000000000000", 2f64.powi(64))]
    {
        let folded = compile_expression(&json!(["to-number", text, -1]), &spec, None).unwrap();
        let Value::Object(props) = Value::from_json(&json!({"n": text})) else { unreachable!() };
        let feature = Feature::new(ml_style_vm::Properties::Object(props));
        let ctx = EvalContext::new(&feature);
        for expr in [&folded, &dynamic] {
            assert_eq!(expr.try_evaluate(&ctx).unwrap().as_f64(), Some(expected), "{text:?}");
        }
    }
}

#[test]
fn ordinary_and_prepared_properties_use_the_same_runtime_inputs() {
    use ml_style_vm::style::{Paint, Style};
    let doc = Style::parse_lenient(json!({"layers":[{"type":"line","paint":{
        "line-width":["case",["boolean",["feature-state","active"],false],8,2],
        "line-gap-width":{"stops":[[0,0],[10,4]]},
        "line-offset":1
    }}]}));
    let feature = Feature::default();
    let state = [("active".into(), Value::Bool(true))].into_iter().collect();
    let mut ctx = EvalContext::default().with_feature(&feature);
    ctx.set_zoom(10.);
    for (key, active, inactive) in
        [(Paint::LineWidth, 8., 2.), (Paint::LineGapWidth, 4., 4.), (Paint::LineOffset, 1., 1.)]
    {
        let p = doc.layers()[0].paint(key);
        assert_eq!(p.is_zoom_constant(), key != Paint::LineGapWidth);
        assert_eq!(p.is_input_independent(), key == Paint::LineOffset);
        let mut scan = p.scan();
        for (input, expected) in [(Some(&state), active), (None, inactive)] {
            ctx.set_feature_state(input);
            assert_eq!(p.evaluate(&ctx).as_f64(), Some(expected));
            assert_eq!(scan.evaluate(&ctx).as_f64(), Some(expected));
        }
    }
}

#[test]
fn property_image_lookup_follows_sprite_changes() {
    use ml_style_vm::style::{Layout, Style};
    use std::collections::HashSet;

    let doc = Style::parse_lenient(json!({"layers":[{"type":"symbol","layout":{
        "icon-image":["coalesce",["image","special"],["image","default"]]
    }}]}));
    let icon = doc.layers()[0].layout(Layout::IconImage);
    assert!(icon.is_constant() && icon.is_zoom_constant());
    assert!(!icon.is_input_independent());
    let mut names = HashSet::from(["default"]);
    for (special, expected) in [(false, "default"), (true, "special"), (false, "default")] {
        if special {
            names.insert("special");
        } else {
            names.remove("special");
        }
        let lookup = |name: &str| names.contains(name);
        let mut ctx = EvalContext::at_zoom(12.);
        ctx = ctx.with_image_lookup(&lookup);
        let value = icon.evaluate(&ctx);
        let Value::ResolvedImage(image) = value else { panic!() };
        assert_eq!(image.name, expected);
        assert!(image.available);
    }
    assert_eq!(icon.evaluate(&EvalContext::at_zoom(12.)).as_str(), Some("special"));
}

#[test]
fn image_fallback_preserves_order_across_direct_and_conditional_candidates() {
    let conditional = json!(["case", ["has", "alternate"], ["image", "alt"], ["image", "pin"]]);
    let direct = json!(["image", ["concat", "mark-", ["to-string", ["zoom"]]]]);
    for (a, b, first) in [(conditional.clone(), direct.clone(), "pin"), (direct, conditional, "mark-0")] {
        let e = compile_expression(&json!(["coalesce", a, b]), &json!(null), None).unwrap();
        let ctx = EvalContext::default();
        assert_eq!(e.try_evaluate(&ctx).unwrap().as_str(), Some(first));
        for name in ["pin", "mark-0"] {
            let names = [name.to_owned()];
            let mut ctx = EvalContext::default();
            ctx = ctx.with_available_images(&names);

            let Value::ResolvedImage(image) = e.try_evaluate(&ctx).unwrap() else { panic!() };
            assert!(image.available);
            assert_eq!(image.name, name);
        }
    }
}

#[test]
fn interpolation_errors_identify_the_stop_outputs_and_expression_path() {
    let input = json!([
        "case",
        [">", ["zoom"], 0],
        ["interpolate", ["linear"], ["zoom"], 0, ["get", "lower"], 10, ["get", "upper"]],
        ["get", "lower"]
    ]);
    for (ty, lower, upper, detail) in [
        (
            "variableAnchorOffsetCollection",
            json!(["top", [0, 0]]),
            json!(["top", [1, 1], "left", [2, 2]]),
            "lower stop has 1 and the upper stop has 2",
        ),
        ("colorArray", json!(["red"]), json!(["red", "blue"]), "Found 1 at the lower stop and 2 at the upper stop"),
        (
            "variableAnchorOffsetCollection",
            json!(["top", [0, 0]]),
            json!(["bottom", [1, 1]]),
            "lower stop has 'top' and the upper stop has 'bottom'",
        ),
    ] {
        let expr = compile_expression(&input, &json!({"type":ty}), None).unwrap();
        let Value::Object(properties) = Value::from_json(&json!({"lower": lower, "upper": upper})) else {
            unreachable!()
        };
        let feature = Feature::new(ml_style_vm::Properties::Object(properties));
        let ctx = EvalContext::at_zoom(5.).with_feature(&feature);
        let error = expr.try_evaluate(&ctx).unwrap_err();
        assert_eq!(error.path, "[2]");
        assert!(error.message.contains(detail), "{error:?}");
    }
}

#[test]
fn within_tracks_the_canonical_zoom_and_tile_across_calls() {
    let expr = compile_expression(
        &json!(["within", {"type":"Polygon", "coordinates":[[[-5,-5],[5,-5],[5,5],[-5,5],[-5,-5]]]}]),
        &json!({"type":"boolean"}),
        None,
    )
    .unwrap();
    let contains = |tile, point| {
        let mut feature = Feature::default();
        feature.geometry_type = Some(GeometryType::Point);
        let shape = Shape::new(&feature, tile, vec![vec![point]]);
        expr.evaluate_spatial(&EvalContext::new(&feature), &shape.row()).is_truthy()
    };
    let tile = CanonicalTileId { z: 1, x: 1, y: 1 };
    assert!(contains(WORLD, [4096., 4096.]));
    assert!(contains(tile, [0., 0.]));
    assert!(!contains(CanonicalTileId { x: 0, ..tile }, [0., 0.]));
    assert!(contains(CanonicalTileId { x: 0, ..tile }, [8191., 0.]));
    assert!(contains(WORLD, [4096., 4096.]));
}

#[test]
fn within_wraps_short_lines_and_rejects_lines_crossing_a_hole() {
    let expr = compile_expression(
        &json!(["within", {"type":"Polygon", "coordinates":[
            [[170,-5],[190,-5],[190,5],[170,5],[170,-5]],
            [[179,-1],[179,1],[181,1],[181,-1],[179,-1]]
        ]}]),
        &json!({"type":"boolean"}),
        None,
    )
    .unwrap();
    let contains = |a, b| {
        let mut feature = Feature::default();
        feature.geometry_type = Some(GeometryType::LineString);
        let shape = Shape::new(&feature, WORLD, vec![vec![[a, 4096.], [b, 4096.]]]);
        expr.evaluate_spatial(&EvalContext::new(&feature), &shape.row()).is_truthy()
    };
    assert!(contains(40., 80.));
    assert!(!contains(-40., 40.));
    assert!(!contains(40., 8152.));
}

fn distance_to(target: serde_json::Value) -> ml_style_vm::Expression {
    compile_expression(&json!(["distance", target]), &json!({"type":"number", "default":-1}), None).unwrap()
}

#[test]
fn spatial_expressions_accept_different_layer_extents_on_the_same_tile() {
    use std::num::NonZeroU32;

    let within = compile_expression(
        &json!(["within", {"type":"Polygon","coordinates":[[[80,-75],[100,-75],[100,-55],[80,-55],[80,-75]]]}]),
        &json!({"type":"boolean"}),
        None,
    )
    .unwrap();
    let distance = distance_to(json!({"type":"Point","coordinates":[60,-60]}));
    let tile = CanonicalTileId { z: 1, x: 1, y: 1 };
    let evaluate = |feature: &Feature, paths| {
        let shape = Shape::new(feature, tile, paths);
        let ctx = EvalContext::new(feature);
        let inside = within.try_evaluate_spatial(&ctx, &shape.row()).unwrap().is_truthy();
        let meters = distance.try_evaluate_spatial(&ctx, &shape.row()).unwrap().as_f64().unwrap();
        assert!(meters.is_finite() && meters > 0.);
        (inside, meters.to_bits())
    };
    for (kind, points) in [
        (GeometryType::Point, vec![[8., 8.]]),
        (GeometryType::LineString, vec![[8., 8.], [8.5, 8.]]),
        (GeometryType::Polygon, vec![[8., 8.], [9., 8.], [9., 9.], [8., 9.], [8., 8.]]),
    ] {
        let coords = |unit: f64| vec![points.iter().map(|[x, y]| [x * unit, y * unit]).collect()];
        let feature = Feature::default().with_geometry_type(kind);
        let expected = evaluate(&feature, coords(512.));
        assert_eq!(expected.0, kind != GeometryType::Polygon);
        for extent in [4096, 8192, 1000, 16384, 4096] {
            let input = normalize(coords(f64::from(extent) / 16.), NonZeroU32::new(extent).unwrap());
            assert_eq!(evaluate(&feature, input), expected, "{kind} at {extent}");
        }
    }
}

#[test]
fn normalizing_tile_geometry_keeps_fractional_and_buffered_coordinates() {
    let input = vec![vec![], vec![[-1., 16385.], [0.5, 1.]]];
    let buffer = input[1].as_ptr();
    let parts = normalize(input, std::num::NonZeroU32::new(16384).unwrap());
    assert!(parts[0].is_empty());
    assert_eq!(parts[1].as_ptr(), buffer);
    assert_eq!(parts[1], [[-0.5, 8192.5], [0.25, 0.5]]);
}

fn normalize(mut paths: Vec<Vec<[f64; 2]>>, extent: std::num::NonZeroU32) -> Vec<Vec<[f64; 2]>> {
    let scale = 8192. / f64::from(extent.get());
    for v in paths.iter_mut().flatten().flatten() {
        *v *= scale;
    }
    paths
}

#[test]
fn distance_to_no_geometries_keeps_the_initial_infinity() {
    let feature = Feature::default().with_geometry_type(GeometryType::Point);
    let shape = Shape::new(&feature, WORLD, vec![vec![[4096., 4096.]]]);
    let ctx = EvalContext::new(&feature);

    for target in [
        json!({"type":"FeatureCollection", "features":[]}),
        json!({"type":"MultiLineString", "coordinates":[]}),
        json!({"type":"MultiPolygon", "coordinates":[]}),
    ] {
        let expr = distance_to(target);
        assert_eq!(expr.try_evaluate_spatial(&ctx, &shape.row()).unwrap().as_f64(), Some(f64::INFINITY));
        assert_eq!(expr.evaluate_spatial(&ctx, &shape.row()).as_f64(), Some(f64::INFINITY));
    }
}

#[test]
fn distance_to_an_empty_component_fails_when_reached() {
    let feature = Feature::default().with_geometry_type(GeometryType::Point);
    let shape = Shape::new(&feature, WORLD, vec![vec![[4096., 4096.]]]);
    let ctx = EvalContext::new(&feature);

    for target in [
        json!({"type":"LineString", "coordinates":[]}),
        json!({"type":"Polygon", "coordinates":[]}),
        json!({"type":"Polygon", "coordinates":[[]]}),
        json!({"type":"MultiLineString", "coordinates":[[], [[10,10],[20,20]]]}),
        json!({"type":"MultiLineString", "coordinates":[[[10,10],[20,20]], []]}),
        json!({"type":"FeatureCollection", "features":[
            {"type":"Feature", "geometry":{"type":"LineString", "coordinates":[]}},
            {"type":"Feature", "geometry":{"type":"Point", "coordinates":[0,0]}}
        ]}),
    ] {
        let expr = distance_to(target.clone());
        assert!(expr.try_evaluate_spatial(&ctx, &shape.row()).is_err(), "{target}");
        assert_eq!(expr.evaluate_spatial(&ctx, &shape.row()).as_f64(), Some(-1.), "{target}");
    }
}

#[test]
fn distance_zero_short_circuits_before_a_later_empty_component() {
    let feature = Feature::default().with_geometry_type(GeometryType::Point);
    let shape = Shape::new(&feature, WORLD, vec![vec![[4096., 4096.]]]);
    let ctx = EvalContext::new(&feature);

    for target in [
        json!({"type":"MultiLineString", "coordinates":[[[0,0],[10,10]], []]}),
        json!({"type":"FeatureCollection", "features":[
            {"type":"Feature", "geometry":{"type":"Point", "coordinates":[0,0]}},
            {"type":"Feature", "geometry":{"type":"Polygon", "coordinates":[[]]}}
        ]}),
    ] {
        assert_eq!(distance_to(target).try_evaluate_spatial(&ctx, &shape.row()).unwrap().as_f64(), Some(0.));
    }
}

#[test]
fn distance_to_polygon_does_not_index_an_empty_interior_ring() {
    let feature = Feature::default().with_geometry_type(GeometryType::Point);
    let shape = Shape::new(&feature, WORLD, vec![vec![[4096., 4096.]]]);
    let ctx = EvalContext::new(&feature);

    let expr = distance_to(json!({"type":"Polygon", "coordinates":[[[10,10],[20,10],[20,20],[10,10]], []]}));
    assert!(expr.try_evaluate_spatial(&ctx, &shape.row()).unwrap().as_f64().unwrap().is_nan());
    assert_eq!(expr.evaluate_spatial(&ctx, &shape.row()).as_f64(), Some(-1.));
}

#[test]
fn distance_from_polygon_to_empty_line_is_an_error() {
    let mut feature = Feature::default();
    feature.geometry_type = Some(GeometryType::Polygon);
    let shape = Shape::new(&feature, WORLD, vec![vec![[0., 0.], [10., 0.], [10., 10.], [0., 0.]]]);

    let ctx = EvalContext::new(&feature);

    let expr = distance_to(json!({"type":"LineString", "coordinates":[]}));
    assert!(expr.try_evaluate_spatial(&ctx, &shape.row()).is_err());
    assert_eq!(expr.evaluate_spatial(&ctx, &shape.row()).as_f64(), Some(-1.));
}

#[test]
fn nested_assertion_keeps_its_runtime_error_path() {
    let expr = compile_expression(&json!(["+", 1, ["number", ["get", "missing"]]]), &json!({}), None).unwrap();
    let error = expr.try_evaluate(&EvalContext::default()).unwrap_err();
    assert_eq!(error.path, "[2]");
}

#[test]
fn distance_with_only_zero_area_rings_uses_the_property_fallback() {
    let expr = distance_to(json!({"type": "Point", "coordinates": [0, 0]}));
    let ring = vec![[0., 0.], [1., 0.], [2., 0.], [0., 0.]];
    let mut feature = Feature::default();
    feature.geometry_type = Some(GeometryType::Polygon);
    let shape = Shape::new(&feature, WORLD, vec![ring.clone(), ring]);

    let ctx = EvalContext::new(&feature);

    assert!(expr.try_evaluate_spatial(&ctx, &shape.row()).is_err());
    assert_eq!(expr.evaluate_spatial(&ctx, &shape.row()).as_f64(), Some(-1.));
}

#[test]
fn bound_state_does_not_leak_to_the_next_expression() {
    let input = json!(["global-state", "n"]);
    let spec = json!({"type": "number"});
    let bound =
        compile_expression(&input, &spec, Some(&ml_style_vm::GlobalState::from_values(&json!({"n": 42})).unwrap()))
            .unwrap();
    let runtime = compile_expression(&input, &spec, None).unwrap();
    let Value::Object(state) = Value::from_json(&json!({"n": 7})) else { unreachable!() };
    let mut ctx = EvalContext::default();
    ctx = ctx.with_global_state(state.clone().into());
    assert_eq!(bound.evaluate(&ctx).as_f64(), Some(42.));
    assert_eq!(runtime.evaluate(&ctx).as_f64(), Some(7.));
    assert!(std::ptr::eq(ctx.globals().global_state.as_ref().unwrap().values(), state.as_ref()));
}

#[test]
fn failing_expression_leaves_absent_state_absent() {
    let expr = compile_expression(
        &json!(["error", ["to-string", ["global-state", "message"]]]),
        &json!({"type": "number", "default": -1}),
        Some(&ml_style_vm::GlobalState::from_values(&json!({"message": "bound"})).unwrap()),
    )
    .unwrap();
    let ctx = EvalContext::default();
    assert_eq!(expr.try_evaluate(&ctx).unwrap_err().message, "bound");
    assert!(ctx.globals().global_state.is_none());
    assert_eq!(expr.evaluate(&ctx).as_f64(), Some(-1.));
    assert!(ctx.globals().global_state.is_none());
}

#[test]
fn nested_distance_reports_the_failing_expression_path() {
    let expr = compile_expression(
        &json!(["+", 1, ["distance", {"type":"LineString", "coordinates":[]}]]),
        &json!({"type":"number", "default":-1}),
        None,
    )
    .unwrap();
    let feature = Feature::default().with_geometry_type(GeometryType::Point);
    let shape = Shape::new(&feature, WORLD, vec![vec![[4096., 4096.]]]);
    let ctx = EvalContext::new(&feature);

    let error = expr.try_evaluate_spatial(&ctx, &shape.row()).unwrap_err();
    assert_eq!(error.path, "[2]");
    assert_eq!(expr.evaluate_spatial(&ctx, &shape.row()).as_f64(), Some(-1.));
}

#[test]
fn array_conversion_identifies_the_first_invalid_item() {
    for (ty, items, expected) in [
        ("colorArray", json!(["red", "bad color", 42]), "CSS color string"),
        ("numberArray", json!([0, "bad number", true]), "number"),
    ] {
        let expr = compile_expression(&json!(["get", "values"]), &json!({"type":ty}), None).unwrap();
        let Value::Object(props) = Value::from_json(&json!({"values":items})) else { unreachable!() };
        let feature = Feature::new(ml_style_vm::Properties::Object(props));
        let ctx = EvalContext::default().with_feature(&feature);
        let error = expr.try_evaluate(&ctx).unwrap_err();
        assert!(error.message.contains("index 1") && error.message.contains(expected), "{error:?}");
    }
}

#[test]
fn mvt_geometry_codes_distinguish_unknown_and_missing() {
    let expr = compile_expression(&json!(["geometry-type"]), &json!(null), None).unwrap();
    assert!(expr.try_evaluate(&EvalContext::new(&Feature::default())).unwrap().is_null());
    for (code, name) in [(0, "Unknown"), (1, "Point"), (2, "LineString"), (3, "Polygon")] {
        let kind = GeometryType::from_mvt(code).unwrap();
        let feature = Feature::default().with_geometry_type(kind);
        assert_eq!(expr.evaluate(&EvalContext::new(&feature)).as_str(), Some(name));
    }
    assert_eq!(GeometryType::from_mvt(4), None);
}

#[test]
fn numeric_defaults_respect_inclusive_property_bounds() {
    for compile in [compile_expression, ml_style_vm::compile_property_expression] {
        let mut spec = json!({"type":"number","minimum":0,"maximum":1,"property-type":"data-driven"});
        let input = json!(["get", "x"]);
        for n in [-0.1, 1.1] {
            spec["default"] = json!(n);
            assert_eq!(compile(&input, &spec, None).unwrap_err()[0].path, "default");
        }
        for n in [0., 0.5, 1.] {
            spec["default"] = json!(n);
            let expr = compile(&input, &spec, None).unwrap();
            assert_eq!(expr.evaluate(&EvalContext::default()).as_f64(), Some(n));
        }
        let spec = json!({"type":"array","value":"number","minimum":0,"default":[0,-1]});
        assert_eq!(compile(&input, &spec, None).unwrap_err()[0].path, "default[1]");
    }
}

#[test]
fn caller_defaults_must_match_the_declared_type() {
    let input = json!(["get", "missing"]);
    for compile in [compile_expression, ml_style_vm::compile_property_expression] {
        for mut spec in [
            json!({"type":"number","default":"bad"}),
            json!({"type":"number","default":[1,2]}),
            json!({"type":"array","value":"number","length":2,"default":[1,"bad"]}),
            json!({"type":"enum","values":["road","rail"],"default":"water"}),
            json!({"type":"color","default":"not-a-color"}),
            json!({"type":"color","default":["+",1,2]}),
            json!({"type":"color","default":{}}),
        ] {
            spec["property-type"] = json!("data-driven");
            let errors = compile(&input, &spec, None).expect_err("invalid default");
            assert_eq!(errors[0].path, "default", "{spec}");
        }
        let spec = json!({"type":"number","default":3,"property-type":"data-driven"});
        let expr = compile(&input, &spec, None).unwrap();
        assert_eq!(expr.evaluate(&EvalContext::default()).as_f64(), Some(3.));
    }
}

#[test]
fn script_support_is_live_and_only_evaluates_text_with_a_host() {
    let spec = json!({"type":"boolean"});
    let expr = compile_expression(&json!(["is-supported-script", "東京 🗺"]), &spec, None).unwrap();
    let default = EvalContext::at_zoom(8.);
    let reject = |s: &str| {
        assert_eq!(s, "東京 🗺");
        false
    };
    let ctx = EvalContext::at_zoom(8.).with_supported_script(&reject);
    assert!(expr.evaluate(&default).is_truthy());
    assert!(!expr.try_evaluate(&ctx).unwrap().is_truthy());
    let mut scan = expr.scan();
    assert!(!scan.evaluate(&ctx).is_truthy());
    assert!(scan.evaluate(&default).is_truthy());

    let missing =
        compile_expression(&json!(["is-supported-script", ["string", ["get", "missing"]]]), &spec, None).unwrap();
    assert!(missing.try_evaluate(&default).unwrap().is_truthy());
    assert!(missing.try_evaluate(&ctx).is_err());
}

#[test]
fn interpolation_preserves_anchor_order_and_blends_each_component() {
    let input = json!(["interpolate", ["linear"], ["zoom"], 0, ["get", "lower"], 8, ["get", "upper"]]);
    for (ty, lower, upper, expected) in [
        (
            "variableAnchorOffsetCollection",
            json!(["top", [0, 4], "left", [-4, 2]]),
            json!(["top", [8, -4], "left", [0, 6]]),
            json!(["top", [2.0, 2.0], "left", [-3.0, 3.0]]),
        ),
        ("padding", json!([0, 4, 8, 12]), json!([4, 12, 4, 4]), json!([1.0, 6.0, 7.0, 10.0])),
    ] {
        let expr = compile_expression(&input, &json!({"type":ty}), None).unwrap();
        let Value::Object(properties) = Value::from_json(&json!({"lower":lower,"upper":upper})) else { unreachable!() };
        let feature = Feature::new(ml_style_vm::Properties::Object(properties));
        let ctx = EvalContext::at_zoom(2.).with_feature(&feature);
        assert_eq!(expr.try_evaluate(&ctx).unwrap().to_json(), json!({"values":expected}), "{ty}");
    }
}

#[test]
fn empty_point_within_requires_nonempty_polygon_bounds() {
    let mut feature = Feature::default();
    feature.geometry_type = Some(GeometryType::Point);
    let ctx = EvalContext::new(&feature);
    let shape = Shape::new(&feature, WORLD, vec![]);
    for (coords, expected) in [(json!([]), false), (json!([[[[-1, -1], [1, -1], [1, 1], [-1, -1]]]]), true)] {
        let expr = compile_expression(
            &json!(["within", {"type":"MultiPolygon","coordinates":coords}]),
            &json!({"type":"boolean"}),
            None,
        )
        .unwrap();
        assert_eq!(expr.try_evaluate_spatial(&ctx, &shape.row()).unwrap().is_truthy(), expected);
    }
}

#[test]
fn text_field_preserves_strings_and_structured_sections() {
    use ml_style_vm::style::Style;
    let doc = Style::parse_lenient(json!({"layers":[
        {"type":"symbol"},
        {"type":"symbol","layout":{"text-field":"plain"}},
        {"type":"symbol","layout":{"text-field":{"stops":[[0,"small"],[8,"large"]]}}},
        {"type":"symbol","layout":{"text-field":["format","label",{"font-scale":2}]}}
    ]}));
    let ctx = EvalContext::at_zoom(2.);
    for (i, text) in ["", "plain", "small"].into_iter().enumerate() {
        let value = doc.layers()[i].layout("text-field").evaluate(&ctx);
        assert!(matches!(value, Value::String(_)), "{i}: {value:?}");
        assert_eq!(value.as_str(), Some(text));
    }
    let value = doc.layers()[3].layout("text-field").evaluate(&ctx);
    assert!(matches!(value, Value::Formatted(_)));
    assert_eq!(value.to_json()["sections"][0]["scale"], 2.);
}

#[test]
fn number_format_checks_literal_and_dynamic_options() {
    let spec = json!({"type":"string"});
    for (key, valid, invalid) in [
        ("locale", "ja-JP", "en_US"),
        ("locale", "en-US-u-nu-latn", "en-u"),
        ("locale", "zh-Hant-TW", "en-US-US"),
        ("locale", "sl-rozaj", "sl-rozaj-ROZAJ"),
        ("locale", "es-419", "en-u-ca-u-nu"),
        ("locale", "de-x-a", "en--US"),
        ("currency", "jpy", "12X"),
        ("currency", "ZZZ", "EURO"),
        ("unit", "meter-per-second", "meter-per-second-per-hour"),
        ("unit", "fluid-ounce", "not-a-unit"),
    ] {
        let input = |value| json!(["number-format", 5, {(key):value}]);
        let compile = |v| compile_expression(&input(v), &spec, None);
        assert!(compile(json!(valid)).is_ok(), "{valid}");
        let errors = compile(json!(invalid)).unwrap_err();
        let expr = compile(json!(["get", "option"])).unwrap();
        let Value::Object(props) = Value::from_json(&json!({"option":invalid})) else { unreachable!() };
        let feature = Feature::new(ml_style_vm::Properties::Object(props));
        let error = expr.try_evaluate(&EvalContext::new(&feature)).unwrap_err();
        assert_eq!(error.path, "[2]");
        assert_eq!(error.message, errors[0].message);
    }
}

#[test]
fn environment_context_carries_the_camera_and_shared_inputs() {
    use ml_style_vm::Environment;
    let spec = json!({"type":"number"});
    let camera = compile_expression(&json!(["+", ["*", 1000, ["pitch"]], ["bearing"]]), &spec, None).unwrap();
    let zoom = compile_expression(&json!(["zoom"]), &spec, None).unwrap();
    let env = Environment::at_zoom(7.5).with_bearing(30.).with_pitch(45.);
    let feature = Feature::default();
    let ctx = env.context().with_feature(&feature);
    assert_eq!(camera.evaluate(&ctx).as_f64(), Some(45030.));
    assert_eq!(zoom.evaluate(&ctx).as_f64(), Some(7.5));
    assert_eq!(
        camera.evaluate(&env.context().with_feature(&feature)).as_f64(),
        camera.evaluate(&EvalContext::from(&env).with_feature(&feature)).as_f64()
    );
}

#[path = "support/spatial.rs"]
mod spatial;
use spatial::Shape;
