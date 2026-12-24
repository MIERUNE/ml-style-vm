use crate::{
    EvalContext, Feature, Properties, Value,
    analysis::PropertyKeys,
    style::{LayerCompiler, Paint, Style},
};
use serde_json::{Value as Json, json};

#[test]
fn incomplete_line_reference_declines_all_fast_paths() {
    let style = json!({"layers":[{"type":"line","id":"road"}]});
    let spec = json!({"paint_line":{"line-width":{"type":"number","default":1}}});
    let (layers, issues) = LayerCompiler::with_spec(&style, &spec).compile_with_diagnostics();
    assert!(issues.is_empty(), "{issues:?}");
    assert!(layers[0].try_property_plan([Paint::LineColor]).is_err());
}

#[test]
fn every_subset_of_line_properties_is_safe_for_planning() {
    use crate::{plan::LayerPlan, style::Key};
    use Paint::*;
    let keys = [LineWidth, LineOpacity, LineColor, LineGapWidth, LineOffset, LineBlur];
    let reference: Json = serde_json::from_str(include_str!("../../reference/v8.json")).unwrap();
    let complete = (1 << keys.len()) - 1;
    for mask in 0..=complete {
        let mut spec = json!({"paint_line":{}});
        let mut paint = json!({});
        for (i, key) in keys.iter().enumerate() {
            if mask & (1 << i) != 0 {
                spec["paint_line"][key.name()] = reference["paint_line"][key.name()].clone();
                if *key == LineWidth {
                    paint[key.name()] = json!(["number", ["get", "width"]]);
                }
            }
        }
        let style = json!({"layers":[{"type":"line", "id":"road","paint":paint}]});
        let compiler = LayerCompiler::with_spec(&style, &spec);
        let (layers, diagnostics) = compiler.compile_with_diagnostics();
        assert!(diagnostics.is_empty(), "{mask}: {diagnostics:?}");
        let layer = &layers[0];
        let all = mask == complete;
        assert_eq!(layer.try_property_plan(keys).is_ok(), all);
        assert_eq!(LayerPlan::new(&layers, keys).is_ok(), all);
        let filtered = compiler.compile_filtered();
        assert_eq!(LayerPlan::new(filtered.iter().map(|l| l.layer()), keys).is_ok(), all);
        let ctx = EvalContext::at_zoom(4.);
        let selected = filtered[0].select(&ctx).unwrap();
        for (i, key) in keys.iter().enumerate() {
            assert_eq!(selected.evaluate(*key).is_some(), mask & (1 << i) != 0);
        }
    }
}

#[test]
fn property_scan_uses_custom_defaults_for_null_declarations() {
    use crate::style::Declared;
    let spec = json!({"paint_line": {
        "line-opacity": {"type":"number", "default":0.75},
        "line-width": {"type":"number", "property-type":"data-driven", "default":3},
        "line-gap-width": {"type":"number", "default":2},
        "line-offset": {"type":"number", "default":-1},
        "line-blur": {"type":"number", "default":0.5},
        "line-color": {"type":"color", "default":"red"}
    }});
    let style = json!({"layers":[{"id":"road","type":"line","paint":{
        "line-width":["number",["get","w"]], "line-gap-width":null, "line-color":null
    }}]});
    let compiler = LayerCompiler::with_spec(&style, &spec);
    let (layers, diagnostics) = compiler.compile_with_diagnostics();
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    let layer = &layers[0];
    assert_eq!(layer.paint_properties().declared(Paint::LineGapWidth), Some(Declared::Null));
    assert!(!layer.paint_properties().is_set(Paint::LineGapWidth));
    let feature = |props| {
        let Value::Object(o) = Value::from_json(&props) else { unreachable!() };
        Feature::new(Properties::Object(o))
    };
    let plan = layer
        .try_property_plan([
            Paint::LineOpacity,
            Paint::LineWidth,
            Paint::LineGapWidth,
            Paint::LineOffset,
            Paint::LineBlur,
            Paint::LineColor,
        ])
        .unwrap();
    let mut scan = plan.scan(&crate::Environment::at_zoom(5.));
    let values = scan.evaluate(&feature(json!({"w":7}))).unwrap();
    assert_eq!(core::array::from_fn(|i| values[i].as_f64().unwrap()), [0.75, 7., 2., -1., 0.5]);
    assert_eq!(values[5].to_js_string(), "rgba(255,0,0,1)");
}

#[test]
fn incomplete_compilation_never_produces_a_partial_allowlist() {
    let style = json!({"layers":[
        {"type":"line","paint":{"unknown":["get","more"]}},
        {"type":"line","filter":["==",["get","x"]]},
        {"type":"unknown","layout":{"label":"{key}"}},
        {"type":"line","paint":{"line-width":["get","width"]}}
    ]});
    let doc = Style::parse_lenient(style.clone());
    assert!(doc.layers()[..3].iter().all(|l| l.property_keys() == PropertyKeys::All));
    let spec = json!({"paint_line":{"unknown":{"type":"number","property-type":"data-driven",
        "expression":{"parameters":["zoom","feature"]}}}});
    let layers = LayerCompiler::with_spec(&style, &spec).compile();
    assert_eq!(layers[0].property_keys(), PropertyKeys::Known(["more".to_owned()].into_iter().collect()));
    assert_eq!(layers[2].property_keys(), PropertyKeys::All);
    assert_eq!(layers[3].property_keys(), PropertyKeys::All);
}
