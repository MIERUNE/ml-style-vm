//! Regression tests for automatic zoom specialization across shared layers.
use super::{Layout, Paint, Style};
use crate::{EvalContext, Feature, Object, Properties, Value};
use alloc::sync::Arc;
use serde_json::json;

#[test]
fn shared_layers_prepare_once_and_keep_independent_zoom_views() {
    let layer = json!({"id":"a","type":"line","paint":{
        "line-width":["interpolate",["linear"],["zoom"],10,["number",["get","w"]],14,10]
    }});
    let mut other = layer.clone();
    other["id"] = json!("b");
    let doc = Style::parse_lenient(json!({"version":8,"layers":[layer,other]}));
    let width = |i: usize| doc.layers[i].paint(Paint::LineWidth);
    let a = width(0).as_expression().unwrap();
    let b = width(1).as_expression().unwrap();
    let first = a.prepare_zoom(11.);
    let second = b.prepare_zoom(13.);
    assert!(Arc::ptr_eq(first.program.as_ref().unwrap(), second.program.as_ref().unwrap()));
    let mut left = width(0).scan();
    let mut right = width(1).scan();
    let feature = Feature {
        properties: Properties::Object(Object::from_iter([("w".into(), Value::Number(2.))]).into()),
        ..Default::default()
    };
    let mut ctx = EvalContext::new(&feature);
    for (zoom, expected) in [(11., 4.), (13., 8.), (14., 10.), (10., 2.)] {
        ctx.environment.globals.zoom = zoom;
        assert_eq!(left.evaluate(&ctx).as_f64(), Some(expected));
        assert_eq!(right.evaluate(&ctx).as_f64(), Some(expected));
    }
    ctx.environment.globals.zoom = 11.;
    ctx.set_feature(None);
    assert!(left.try_evaluate(&ctx).is_err());
    let property = width(0);
    assert_eq!(property.evaluate(&ctx).as_f64(), Some(1.));
    assert_eq!(property.scan().evaluate(&ctx).as_f64(), Some(1.));
    assert!(a.prepare_zoom(f64::NAN).program.is_none());
}

#[test]
fn filters_layout_and_legacy_properties_use_the_actual_context() {
    let doc = Style::parse_lenient(json!({"version":8,"layers":[{
        "id":"labels","type":"symbol",
        "filter":["step",["zoom"],false,10,["==",["get","class"],"city"]],
        "layout":{"text-size":["step",["zoom"],8,10,["number",["get","size"]]],
                  "icon-size":{"stops":[[0,1],[12,3]]},
                  "text-field":["concat","City ",["get","class"]]}
    }]}));
    let layer = &doc.layers[0];
    let filter = layer.data.filter.as_ref().unwrap();
    let mut predicate = filter.scan();
    // The filter changes at the zoom boundary.
    assert!(filter.prepare_zoom(12.).program.is_some());
    assert!(layer.layout(Layout::IconSize).as_legacy_function().is_some());
    let props = Object::from_iter([("class".into(), Value::from("city")), ("size".into(), Value::Number(17.))]);
    let feature = Feature { properties: Properties::Object(props.into()), ..Default::default() };
    let mut ctx = EvalContext::new(&feature);
    for zoom in [12., 8.] {
        ctx.environment.globals.zoom = zoom;
        assert_eq!(predicate.evaluate(&ctx).is_truthy(), zoom >= 10.);
        for key in [Layout::IconSize, Layout::TextSize, Layout::TextField, Layout::Visibility] {
            let value = layer.layout(key);
            let mut property = value.scan();
            assert_eq!(property.evaluate(&ctx).to_json(), value.evaluate(&ctx).to_json());
            assert_eq!(
                property.evaluate(&ctx).to_json(),
                value.evaluate(&crate::EvalContext::at_zoom(zoom).with_feature(&feature)).to_json()
            );
        }
    }
}
