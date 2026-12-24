use ml_style_vm::{
    EvalContext, Feature, Properties, Value,
    style::{CompiledLayers, Paint},
};
use serde_json::json;

#[test]
fn numeric_endpoints_use_runtime_overrides() {
    let style = json!({"state":{"scale":{"default":3}},"layers":[{"id":"road","type":"line","paint":{
        "line-width":["interpolate",["linear"],["zoom"],0,["number",["get","w"]],10,["number",["global-state","scale"],1]]
    }}]});
    let (layers, issues) = CompiledLayers::compile(&style);
    assert!(issues.is_empty(), "{issues:?}");
    let p = layers[0].paint(Paint::LineWidth);
    let Value::Object(props) = Value::from_json(&json!({"w":7})) else { unreachable!() };
    let Value::Object(state) = Value::from_json(&json!({"scale":99})) else { unreachable!() };
    let feature = Feature::new(Properties::Object(props));
    let mut numbers = p.scan();
    for zoom in [5., 6., 5.] {
        let ctx = EvalContext::at_zoom(zoom).with_feature(&feature).with_global_state(state.clone().into());
        let expected = p.evaluate(&ctx).as_f64();
        if zoom == 5. {
            assert_eq!(expected, Some(53.));
        }
        assert_eq!(numbers.evaluate(&ctx).as_f64(), expected);
    }
}

#[test]
fn line_batches_do_not_reuse_values_at_another_zoom() {
    use ml_style_vm::TagTable;
    use std::{borrow::Cow, sync::Arc};

    let style = json!({"layers":[{"type":"line","paint":{
        "line-width":["interpolate",["linear"],["zoom"],0,["number",["get","w"]],10,12]
    }}]});
    let layers = CompiledLayers::compile(&style).0;
    let layer = &layers[0];
    let width = layer.paint(Paint::LineWidth);
    assert!(matches!(width.curve().stops, Cow::Borrowed([0., 10.])));
    let table = Arc::new(TagTable::new(vec!["w".into()], vec![Value::Number(2.)], vec![0, 0]));
    let feature = Feature::new(Properties::tags(table, 0..2));
    let program = layer.try_property_plan([Paint::LineWidth]).unwrap();
    let mut batch = width.scan();
    for zoom in [3., 7., 3., 7., 3.] {
        let ctx = EvalContext::at_zoom(zoom).with_feature(&feature);
        let expected = width.evaluate(&ctx).as_f64().unwrap();
        assert_eq!(program.scan(ctx.environment()).evaluate(&feature).unwrap()[0].as_f64(), Some(expected));
        assert_eq!(batch.evaluate(&ctx).as_f64(), Some(expected));
    }
}

#[test]
fn property_and_expression_evaluation_observe_image_changes() {
    let style = json!({"layers":[{"type":"line","paint":{
        "line-width":["number",["get","w"],1],
        "line-opacity":["number",["get","o"],1],
        "line-blur":["case",["==",["to-string",["coalesce",["image","special"],["image","default"]]],"special"],7,1]
    }}]});
    let (layers, issues) = CompiledLayers::compile(&style);
    assert!(issues.is_empty(), "{issues:?}");
    let layer = &layers[0];
    let Value::Object(props) = Value::from_json(&json!({"w":5,"o":0.5})) else { unreachable!() };
    let feature = Feature::new(Properties::Object(props));
    let blur = layer.paint(Paint::LineBlur);
    let mut numbers = blur.scan();
    let plan = layer.try_property_plan([Paint::LineBlur]).unwrap();
    for available in [false, true, false] {
        let lookup = |name: &str| name == "default" || available;
        let ctx = EvalContext::at_zoom(4.).with_feature(&feature).with_image_lookup(&lookup);
        let expected = if available { 7. } else { 1. };
        assert_eq!(blur.evaluate(&ctx).as_f64(), Some(expected));
        assert_eq!(numbers.evaluate(&ctx).as_f64(), Some(expected));
        assert_eq!(plan.scan(ctx.environment()).evaluate(&feature).unwrap()[0].as_f64(), Some(expected));
    }
}

#[test]
fn line_progress_is_neither_shared_nor_cached_by_feature() {
    let style = json!({"layers":[
        {"type":"line", "id":"shared", "paint":{"line-opacity":["line-progress"]}},
        {"type":"line", "id":"partial", "paint":{
            "line-opacity":["line-progress"],
            "line-width":["number",["get","width"]],
            "line-offset":["number",["get","offset"]]
        }}
    ]});
    let (layers, issues) = CompiledLayers::compile(&style);
    assert!(issues.is_empty(), "{issues:?}");
    let layer = &layers[1];
    let opacity = layer.paint(Paint::LineOpacity);
    let mut numbers = opacity.scan();
    let Value::Object(props) = Value::from_json(&json!({"width":3,"offset":1})) else { unreachable!() };
    let feature = Feature::new(Properties::Object(props));
    let mut ctx = EvalContext::at_zoom(8.).with_feature(&feature);
    for progress in [0.25, 0.75, 0.25] {
        ctx.line_progress = Some(progress);
        assert_eq!(opacity.evaluate(&ctx).as_f64(), Some(progress));
        assert_eq!(numbers.evaluate(&ctx).as_f64(), Some(progress));
    }
}
