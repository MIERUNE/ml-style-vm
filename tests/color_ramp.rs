use ml_style_vm::{
    EvalContext, Value,
    color::{Color, ColorSpace},
    compile_expression,
};
use serde_json::json;

#[test]
fn prepared_ramps_match_direct_interpolation_and_keep_endpoints() {
    for (op, space) in [
        ("interpolate", ColorSpace::Rgb),
        ("interpolate-lab", ColorSpace::Lab),
        ("interpolate-hcl", ColorSpace::Hcl),
        ("interpolate-oklab", ColorSpace::Oklab),
        ("interpolate-oklch", ColorSpace::Oklch),
    ] {
        for curve in [json!(["linear"]), json!(["exponential", 1.7]), json!(["cubic-bezier", 0.2, 0.3, 0.8, 0.7])] {
            let stops = ["#ff000000", "#00ff0080", "#808080", "#0000ff"];
            let colors = stops.map(|s| Color::parse(s).unwrap());
            let expr = ml_style_vm::compile_property_expression(
                &json!([op, curve, ["zoom"], 0, stops[0], 1, stops[1], 2, stops[2], 3, stops[3]]),
                &json!({"type":"color","expression":{"parameters":["zoom"],"interpolated":true}}),
                None,
            )
            .unwrap();
            let ramp = expr.color_ramp().unwrap();
            let positions = [0., 2.25, 2.75, 1., 0.3, f64::NAN, 1.125, 2., 3., 4., -1., 1.125];
            for (v, c) in positions.into_iter().zip(ramp.samples(positions)) {
                let mut ctx = EvalContext::default();
                ctx.set_zoom(v);
                let single = expr.try_evaluate(&ctx);
                let direct = expr.evaluate_color(&ctx);
                assert_eq!(direct, effective_color(expr.evaluate(&ctx)));
                if v.is_nan() {
                    assert_eq!(c.unwrap_err(), single.unwrap_err());
                    continue;
                }
                let expected = if v <= 0. {
                    colors[0]
                } else if v >= 3. {
                    colors[3]
                } else {
                    let i = v.floor() as usize;
                    let t = expr.interpolation().unwrap().factor(v, i as f64, (i + 1) as f64);
                    Color::interpolate(&colors[i], &colors[i + 1], t, space)
                };
                let Value::Color(actual) = single.unwrap() else { panic!() };
                for color in [*actual, c.unwrap(), direct.unwrap()] {
                    assert_eq!(color.rgba().map(f64::to_bits), expected.rgba().map(f64::to_bits), "{op} {curve} {v}");
                }
            }
        }
    }
}

#[test]
fn sampling_uses_the_interpolation_input_and_preserves_dynamic_outputs() {
    let spec = json!({"type":"color"});
    let expr = compile_expression(
        &json!(["interpolate-lab", ["linear"], ["*", 2, ["zoom"]], 0, "red", 1, "blue"]),
        &spec,
        None,
    )
    .unwrap();
    let mut ctx = EvalContext::default();
    ctx.set_zoom(0.25);
    let Value::Color(mid) = expr.try_evaluate(&ctx).unwrap() else { panic!() };
    assert_eq!(expr.color_ramp().unwrap().samples([0.5]).next().unwrap().unwrap(), *mid);
    let dynamic = compile_expression(
        &json!(["interpolate-lab", ["linear"], ["zoom"], 0, "red", 1, ["get", "color"]]),
        &spec,
        None,
    )
    .unwrap();
    assert!(dynamic.color_ramp().is_none());
    ctx.set_zoom(0.);
    assert!(dynamic.try_evaluate(&ctx).is_ok());
    ctx.set_zoom(0.5);
    assert!(dynamic.try_evaluate(&ctx).is_err());
    assert_eq!(dynamic.evaluate_color(&ctx), effective_color(dynamic.evaluate(&ctx)));
}

fn effective_color(value: Value) -> Option<Color> {
    match value {
        Value::Color(c) => Some(*c),
        _ => None,
    }
}

#[test]
fn color_output_observes_bindings_defaults_and_feature_selection() {
    use ml_style_vm::{Feature, GlobalState, Properties, PropertyValue};
    let bound = GlobalState::from_values(&json!({"offset": 0.25})).unwrap();
    let spec = json!({"type":"color", "default":"#014589"});
    let table = [
        json!(["interpolate", ["linear"], ["+", ["global-state", "offset"], ["zoom"]], 0, "red", 2, "blue"]),
        json!(["interpolate", ["linear"], ["number", ["get", "x"]], 0, "red", 2, "blue"]),
        json!([
            "interpolate",
            ["linear"],
            ["zoom"],
            0,
            ["match", ["get", "kind"], "road", "red", "black"],
            2,
            ["match", ["get", "kind"], "road", "blue", "white"]
        ]),
    ];
    for input in table {
        let e = compile_expression(&input, &spec, Some(&bound)).unwrap();
        let prop = PropertyValue::from(e);
        for data in [json!({"x":0.75,"kind":"road"}), json!({"x":"bad"}), json!({})] {
            let Value::Object(obj) = Value::from_json(&data) else { unreachable!() };
            let f = Feature::new(Properties::Object(obj));
            let mut ctx =
                EvalContext::new(&f).with_global_state(GlobalState::from_values(&json!({"offset":0.5})).unwrap());
            for z in [0., 0.25, 1., 2., f64::NAN] {
                ctx.set_zoom(z);
                assert_eq!(prop.evaluate_color(&ctx), effective_color(prop.evaluate(&ctx)), "{input} at {z}");
            }
        }
    }
    let ctx = EvalContext::default();
    assert_eq!(PropertyValue::from(Value::Number(3.)).evaluate_color(&ctx), None);
    let red = Color::parse("red").unwrap();
    assert_eq!(PropertyValue::from(Value::Color(red.into())).evaluate_color(&ctx), Some(red));
}
