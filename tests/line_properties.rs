use ml_style_vm::GeometryType;
use ml_style_vm::{
    CanonicalTileId, Environment, EvalContext, Feature, Properties, Value,
    style::{Paint, Style},
};
use serde_json::{Value as Json, json};

fn document(paint: Json) -> Style {
    Style::parse_lenient(json!({"version": 8, "layers": [{"id": "roads", "type": "line", "paint": paint}]}))
}

fn feature(props: Json) -> Feature {
    let Value::Object(o) = Value::from_json(&props) else { unreachable!() };
    Feature::new(Properties::Object(o))
}

fn compare(doc: &Style, features: &[Feature]) {
    use Paint::*;
    let layer = &doc.layers()[0];
    let plan =
        layer.try_property_plan([LineOpacity, LineWidth, LineGapWidth, LineOffset, LineBlur, LineColor]).unwrap();
    for zoom in [0., 3.5, 8., 15., 3.5] {
        for f in features {
            let ctx = EvalContext::at_zoom(zoom).with_feature(f);
            let mut scan = plan.scan(ctx.environment());
            let values = scan.evaluate(f).unwrap();
            let reference = |key: Paint| layer.paint(key).evaluate(&ctx);
            let expected = [LineOpacity, LineWidth, LineGapWidth, LineOffset, LineBlur]
                .map(|k| reference(k).as_f64().unwrap().to_bits());
            assert_eq!(core::array::from_fn(|i| values[i].as_f64().unwrap().to_bits()), expected);
            let (Value::Color(a), Value::Color(b)) = (&values[5], reference(LineColor)) else { panic!() };
            assert_eq!(a, &b);
        }
    }
}

#[test]
fn property_plan_owns_inputs_and_keeps_scan_colors_independent() {
    fn shareable<T: Send + Sync>() {}
    shareable::<ml_style_vm::plan::PropertyPlan>();
    let doc = document(json!({
        "line-width": ["number", ["get","w"]],
        "line-color": ["interpolate-lab", ["linear"], ["zoom"], 0, "red", 8, "blue"]
    }));
    let plan = doc.layers()[0].try_property_plan([Paint::LineColor]).unwrap();

    drop(doc);
    let mut a = plan.scan(&Environment::at_zoom(0.));
    let mut b = plan.scan(&Environment::at_zoom(8.));
    let f = feature(json!({"w":3}));
    let red = a.evaluate(&f).unwrap()[0].to_json();
    let blue = b.evaluate(&f).unwrap()[0].to_json();
    assert_ne!(red, blue);
    assert_eq!(a.evaluate(&f).unwrap()[0].to_json(), red);
}

#[test]
fn property_scan_passes_tile_to_individual_properties() {
    let doc = document(json!({
        "line-width": ["number", ["get","w"]],
        "line-opacity": ["number", ["get","alpha"]],
        "line-offset": ["case", ["within", {"type":"Polygon","coordinates":[[[-5,-5],[5,-5],[5,5],[-5,5],[-5,-5]]]}], 2, 0]
    }));
    let plan = doc.layers()[0].try_property_plan([Paint::LineOffset]).unwrap();
    let mut scan = plan.scan(&Environment::at_zoom(5.));
    let mut f = feature(json!({"w":3,"alpha":0.5}));
    f.geometry_type = Some(GeometryType::LineString);
    let paths = vec![vec![[4096., 4096.], [4097., 4097.]]];
    for (z, expected) in [(0, 2.), (1, 0.), (0, 2.)] {
        let tile = CanonicalTileId { z, x: 0, y: 0 };
        let shape = Shape::new(&f, tile, paths.clone());
        assert_eq!(scan.evaluate_spatial(&f, None, &shape.row()).unwrap()[0].as_f64(), Some(expected));
    }
}

#[test]
fn compiled_ramp_keeps_transparent_endpoints_and_runtime_guards() {
    let doc = document(json!({
        "line-width": ["number", ["get","w"]],
        "line-color": ["interpolate-lab", ["linear"], ["zoom"], 0, "#ff000000", 8, "#0044ff80", 14, "white"]
    }));
    compare(&doc, &[feature(json!({"w":2}))]);
}

#[test]
fn property_scan_handles_mixed_expression_inputs() {
    let doc = document(json!({
        "line-opacity": ["match",["coalesce",["get","x"],0],1,0.2,1],
        "line-width": ["number",["get","w"]],
        "line-blur": ["length",["string",["get","name"]]],
        "line-color": ["to-color", ["get", "paint"]]
    }));
    compare(
        &doc,
        &[
            feature(json!({"x":1,"w":3,"name":"road","paint":"red"})),
            feature(json!({"x":null,"w":5,"name":"川","paint":"blue"})),
            feature(json!({"w":2})),
        ],
    );
}

#[test]
fn mixed_width_and_offset_match_individual_evaluation() {
    let mut width = vec![json!("+")];
    width.extend((0..17).map(|i| json!(["number", ["get", format!("x{i}")], 1])));
    let doc = document(json!({
        "line-opacity": ["number", ["get", "alpha"]],
        "line-width": width,
        "line-offset": ["number", ["get", "offset"]]
    }));
    compare(&doc, &[feature(json!({"alpha":0.75,"x3":4,"offset":-3}))]);
}

#[test]
fn large_property_sets_agree_with_individual_evaluation() {
    let labels: Vec<_> = (0..64).collect();
    let mut paint = json!({});
    for (i, key) in ["line-opacity", "line-width", "line-gap-width", "line-offset", "line-blur"].iter().enumerate() {
        paint[*key] = json!(["match", ["get", "x"], labels, i as f64 / 5., 1]);
    }
    // Constant arms use one lookup per property, so the full program fits.
    let compact = document(paint.clone());
    compare(&compact, &[feature(json!({"x":63}))]);

    // Keep the branch chains for the budget test with a dynamic fallback.
    for expr in paint.as_object_mut().unwrap().values_mut() {
        expr[4] = json!(["number", ["get", "fallback"], 1]);
    }
    let doc = document(paint);
    compare(&doc, &[feature(json!({"x":63})), feature(json!({"x":"63"}))]);
}

#[test]
fn numeric_and_property_scans_follow_the_current_feature_state() {
    let doc = document(json!({
        "line-width": ["number", ["get","w"]],
        "line-opacity": ["number", ["get","alpha"]],
        "line-offset": ["number", ["feature-state","offset"], 2]
    }));
    let layer = &doc.layers()[0];
    let prop = layer.paint(Paint::LineOffset);
    let mut numeric = prop.scan();
    let plan = layer.try_property_plan([Paint::LineOffset]).unwrap();
    let mut scan = plan.scan(&ml_style_vm::Environment::at_zoom(5.));
    let f = feature(json!({"w":3, "alpha":0.5}));
    let Value::Object(state) = Value::from_json(&json!({"offset":8})) else { unreachable!() };
    for (state, expected) in [(None, 2.), (Some(state.as_ref()), 8.), (None, 2.)] {
        let mut ctx = EvalContext::at_zoom(5.).with_feature(&f);
        ctx.set_feature_state(state);
        assert_eq!(prop.evaluate(&ctx).as_f64(), Some(expected));
        assert_eq!(scan.evaluate_with_state(&f, state).unwrap()[0].as_f64(), Some(expected));
        assert_eq!(numeric.evaluate(&ctx).as_f64(), Some(expected));
    }
    let empty = EvalContext::at_zoom(5.);
    assert_eq!(numeric.evaluate(&empty).as_f64(), prop.evaluate(&empty).as_f64());
    assert_eq!(scan.evaluate(None).unwrap()[0].as_f64(), prop.evaluate(&empty).as_f64());
}

#[path = "support/spatial.rs"]
mod spatial;
use spatial::Shape;
