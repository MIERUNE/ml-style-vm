use crate::{EvalContext, Feature, LegacyFunction, Properties, Value, convert_function};
use serde_json::{Value as Json, json};

fn feature(properties: Json) -> Feature {
    let Value::Object(map) = Value::from_json(&properties) else { unreachable!() };
    Feature::new(Properties::Object(map))
}

#[test]
fn interleaved_composite_stops_keep_both_axes_and_their_bases() {
    let spec = json!({"type":"number","expression":{"interpolated":true},"default":-1});
    let function = json!({"property":"rank","base":2,"stops":[
        [{"zoom":2,"value":0},0], [{"zoom":4,"value":0},30],
        [{"zoom":2,"value":2},20], [{"zoom":4,"value":2},50]
    ]});
    let compiled = LegacyFunction::new(&function, &spec).unwrap();
    let data = feature(json!({"rank":1}));
    assert!(compiled.is_composite());
    assert_eq!(compiled.zoom_curve().0, [2., 4.]);
    // Linear feature interpolation, exponential zoom interpolation at the midpoint.
    for (zoom, expected) in [(1., 10.), (2., 10.), (3., 20.), (4., 40.), (8., 40.)] {
        assert_eq!(compiled.evaluate(&EvalContext::at_zoom(zoom).with_feature(&data)).as_f64(), Some(expected));
    }
    assert_eq!(compiled.evaluate(&EvalContext::at_zoom(3.)).as_f64(), Some(-1.));
    // Expression conversion always uses linear zoom interpolation here.
    assert_eq!(
        convert_function(&function, &spec).unwrap(),
        json!([
            "interpolate",
            ["linear"],
            ["zoom"],
            2,
            ["interpolate", ["linear"], ["number", ["get", "rank"]], 0, 0, 2, 20],
            4,
            ["interpolate", ["linear"], ["number", ["get", "rank"]], 0, 30, 2, 50]
        ])
    );
}

#[test]
fn duplicate_and_unsorted_stops_keep_the_original_lookup_order() {
    let spec = json!({"type":"number","default":-1});
    for (rows, zoom, expected) in [
        (json!([]), 1., -1.),
        (json!([[2, 7]]), 5., 7.),
        (json!([[0, 1], [2, 4], [2, 5], [4, 9]]), 2., 5.),
        (json!([[0, 1], [3, 4], [1, 5], [4, 9]]), 3., 5.),
    ] {
        let f = LegacyFunction::new(&json!({"type":"interval","stops":rows}), &spec).unwrap();
        assert_eq!(f.evaluate(&EvalContext::at_zoom(zoom)).as_f64(), Some(expected));
    }
    let one = json!({"stops":[[3,[1,2]]]});
    assert_eq!(
        convert_function(&one, &json!({"type":"array","value":"number","length":2})).unwrap(),
        json!(["step", ["zoom"], ["literal", [1, 2]], 0, ["literal", [1, 2]]])
    );
}

#[test]
fn categorical_keys_distinguish_types_and_missing_properties() {
    let spec = json!({"type":"string", "default":"spec"});
    for (key, other) in [(json!(true), json!("true")), (json!(2), json!("2")), (json!("2"), json!(2))] {
        let input = json!({"type":"categorical","property":"k","default":"unknown","stops":[[key,"match"]]});
        let f = LegacyFunction::new(&input, &spec).unwrap();
        let evaluate = |data: Json| f.evaluate(&EvalContext::at_zoom(0.).with_feature(&feature(data))).to_js_string();
        assert_eq!(evaluate(json!({"k":key})), "match");
        assert_eq!(evaluate(json!({"k":other})), "unknown");
        assert_eq!(evaluate(json!({})), "unknown");
    }
}

#[test]
fn numeric_categories_keep_last_stop_and_legacy_mixed_keys() {
    let spec = json!({"type":"number", "default":-1});
    for (stops, cases) in [
        (json!([[0, 1], [-0.0, 2], [0.25, 3], [1e21, 4]]), [(json!(0), 2.), (json!(0.25), 3.), (json!(1e21), 4.)]),
        (json!([[0, 1], ["0", 2], ["1e+21", 3], ["01", 4]]), [(json!(-0.0), 2.), (json!(1e21), 3.), (json!(1), -1.)]),
    ] {
        let input = json!({"type":"categorical", "property":"k", "stops":stops});
        let f = LegacyFunction::new(&input, &spec).unwrap();
        for (key, expected) in cases {
            let data = feature(json!({"k":key}));
            assert_eq!(f.evaluate(&EvalContext::at_zoom(0.).with_feature(&data)).as_f64(), Some(expected), "{key}");
        }
    }
}

#[test]
fn padding_blends_all_sides_and_unequal_typed_arrays_keep_the_lower_stop() {
    for (ty, lower, upper, expected) in [
        ("padding", json!([0, 2]), json!([4, 6, 8, 10]), "[2,4,4,6]"),
        ("numberArray", json!([1, 2]), json!([3]), "[1,2]"),
        ("colorArray", json!(["red"]), json!(["blue", "green"]), r#"[{"r":1,"g":0,"b":0,"a":1}]"#),
    ] {
        let spec = json!({"type":ty,"expression":{"interpolated":true}});
        let input = json!({"type":"exponential","stops":[[0,lower],[2,upper]]});
        let function = LegacyFunction::new(&input, &spec).unwrap();
        assert_eq!(function.evaluate(&EvalContext::at_zoom(1.)).to_js_string(), expected, "{ty}");
    }
}

#[test]
fn property_accessors_borrow_programs_and_distinguish_literals_from_constant_expressions() {
    use crate::{PropertyValue, compile_expression};
    use std::sync::Arc;
    let spec = json!({"type":"number"});
    let expr = Arc::new(compile_expression(&json!(["+", 1, 2]), &spec, None).unwrap());
    let legacy = Arc::new(LegacyFunction::new(&json!({"stops":[[0,3],[10,5]]}), &spec).unwrap());
    let computed = PropertyValue::from(expr.clone());
    let stops = PropertyValue::from_legacy(legacy.clone());
    let literal = PropertyValue::from(Value::Number(3.));

    assert!(computed.is_constant() && computed.as_literal().is_none());
    assert!(std::ptr::eq(computed.as_expression().unwrap(), expr.as_ref()));
    assert!(std::ptr::eq(stops.as_legacy_function().unwrap(), legacy.as_ref()));
    assert!(stops.as_expression().is_none() && stops.as_literal().is_none());
    assert!(literal.as_expression().is_none() && literal.as_legacy_function().is_none());
    assert_eq!(literal.as_literal().unwrap().as_f64(), Some(3.));
    for p in [computed, stops, literal] {
        assert_eq!(p.evaluate(&EvalContext::at_zoom(0.)).as_f64(), Some(3.));
    }
}

#[test]
fn converted_composite_groups_equivalent_zoom_labels() {
    let spec = json!({"type":"number","expression":{"interpolated":true,"parameters":["zoom","feature"]},
        "property-type":"data-driven","default":1});
    for (first, second) in [(json!(1), json!(1.0)), (json!(-0.0), json!(0))] {
        let function = json!({"property":"class","type":"categorical","stops":[
            [{"zoom":first,"value":"a"},2], [{"zoom":5,"value":"a"},6],
            [{"zoom":second,"value":"b"},4], [{"zoom":5,"value":"b"},8]
        ]});
        let converted = convert_function(&function, &spec).unwrap();
        assert_eq!(converted[3].as_f64().unwrap().to_bits(), first.as_f64().unwrap().to_bits());
        assert_eq!(converted.as_array().unwrap().len(), 7);
        let expr = crate::compile_property_expression(&function, &spec, None).unwrap();
        let direct = LegacyFunction::new(&function, &spec).unwrap();
        for (class, expected) in [("a", 2.), ("b", 4.)] {
            let data = feature(json!({"class":class}));
            let ctx = EvalContext::at_zoom(first.as_f64().unwrap()).with_feature(&data);
            assert_eq!(expr.evaluate(&ctx).as_f64(), Some(expected));
            assert_eq!(direct.evaluate(&ctx).as_f64(), Some(expected));
        }
    }
}

#[test]
fn converted_stops_keep_first_output_for_equivalent_numeric_labels() {
    let spec = json!({"type":"number","expression":{"interpolated":true,"parameters":["zoom"]}});
    let function = json!({"stops":[[0,2],[-0.0,2],[1,4],[1.0,4],[2,6]]});
    assert_eq!(
        convert_function(&function, &spec).unwrap(),
        json!(["interpolate", ["linear"], ["zoom"], 0, 2, 1, 4, 2, 6])
    );
    crate::compile_property_expression(&function, &spec, None).unwrap();
}

#[test]
fn identity_text_and_images_print_inputs_like_javascript_strings() {
    let cases = [
        (json!([1, 2]), "1,2"),
        (json!([1, null, [2, "a"]]), "1,,2,a"),
        (json!({"a": 1}), "[object Object]"),
        (json!(1.5), "1.5"),
        (json!(true), "true"),
    ];
    for (input, expected) in cases {
        let data = feature(json!({"p": input}));
        let ctx = EvalContext::at_zoom(0.).with_feature(&data);
        let text =
            LegacyFunction::new(&json!({"type":"identity","property":"p"}), &json!({"type":"formatted","default":""}))
                .unwrap()
                .evaluate(&ctx);
        assert_eq!(text.to_js_string(), expected, "{input}");
        let image = LegacyFunction::new(&json!({"type":"identity","property":"p"}), &json!({"type":"resolvedImage"}))
            .unwrap()
            .evaluate(&ctx);
        let Value::ResolvedImage(image) = image else { panic!("{image:?}") };
        assert_eq!(image.name, expected, "{input}");
    }
}

#[test]
fn identity_images_without_a_name_ignore_the_default() {
    let f = LegacyFunction::new(
        &json!({"type":"identity","property":"p","default":"pin"}),
        &json!({"type":"resolvedImage"}),
    )
    .unwrap();
    for input in [json!(""), json!(null), json!([]), json!([null]), json!([""])] {
        let data = feature(json!({"p": input}));
        let value = f.evaluate(&EvalContext::at_zoom(0.).with_feature(&data));
        assert!(value.is_null(), "{input}: {value:?}");
    }
    let data = feature(json!({}));
    let value = f.evaluate(&EvalContext::at_zoom(0.).with_feature(&data));
    assert_eq!(value.to_js_string(), "pin", "a missing property uses the default");
}

#[test]
fn composite_arrays_keep_the_lower_stop_unless_numbers_blend() {
    let at = |stops: Json, spec: Json| {
        let f = LegacyFunction::new(&json!({"property":"p","type":"categorical","stops":stops}), &spec).unwrap();
        let data = feature(json!({"p": 0}));
        f.evaluate(&EvalContext::at_zoom(5.).with_feature(&data)).to_json()
    };
    let font = json!({"type":"array","value":"string","expression":{"interpolated":false}});
    assert_eq!(at(json!([[{"zoom":0,"value":0},["A"]],[{"zoom":10,"value":0},["B"]]]), font), json!(["A"]));
    let dash = json!({"type":"array","value":"number","expression":{"interpolated":false}});
    let uneven = json!([[{"zoom":0,"value":0},[1,2]],[{"zoom":10,"value":0},[3]]]);
    assert_eq!(at(uneven, dash.clone()), json!([1.0, 2.0]));
    let even = json!([[{"zoom":0,"value":0},[1,2]],[{"zoom":10,"value":0},[3,4]]]);
    assert_eq!(at(even, dash.clone()), json!([2.0, 3.0]));
    let longer = json!([[{"zoom":0,"value":0},[1,2]],[{"zoom":10,"value":0},[3,4,5]]]);
    assert_eq!(at(longer, dash), json!([2.0, 3.0]));
}
