use ml_style_vm::GeometryType;
use ml_style_vm::{
    EvalContext, Feature, Properties, Value,
    plan::FilterPlan,
    style::{Paint::*, Style},
};
use serde_json::json;

#[test]
fn prepared_properties_and_filters_agree_with_fixed_zoom_batches() {
    let doc = Style::parse_lenient(json!({"version":8,"layers":[
        {"id":"roads","type":"line","filter":["step",["zoom"],false,12,["has","width"]],
         "paint":{
             "line-width":["interpolate",["linear"],["zoom"],10,1,16,["number",["get","width"]]],
             "line-color":["match",["get","class"],"primary","red","blue"],
             "line-gap-width":2,"line-offset":-1,"line-opacity":0.75,"line-blur":0.5
         }},
        {"id":"labels","type":"symbol","filter":["==",["get","class"],"primary"]}
    ]}));
    let layer = &doc.layers()[0];
    let features = [json!({"class":"primary","width":7}), json!({"class":"path","width":4}), json!({})].map(|props| {
        let Value::Object(properties) = Value::from_json(&props) else { unreachable!() };
        Feature::new(Properties::Object(properties)).with_geometry_type(GeometryType::LineString)
    });
    let filters = doc.layers().iter().map(|l| l.filter().cloned().unwrap()).collect::<Vec<_>>();
    for zoom in [11.5, 12., 14.25, 16.] {
        let mut predicates = filters.iter().map(|f| f.scan()).collect::<Vec<_>>();
        let plan = FilterPlan::new(&filters);
        let mut ctx = EvalContext::default();
        ctx.set_zoom(zoom);
        ctx = ctx.with_global_state(doc.global_state().clone());

        let mut rows = vec![false; features.len() * filters.len()];
        plan.evaluate_many(&ctx, &features, &mut rows).unwrap();
        let keys = [LineOpacity, LineWidth, LineGapWidth, LineOffset, LineBlur];
        let mut numbers = keys.map(|key| layer.paint(key).scan());
        let mut color = layer.paint(LineColor).scan();
        let plan = layer.try_property_plan(keys.into_iter().chain([LineColor])).unwrap();
        let mut batch = plan.scan(ctx.environment());
        for (feature, row) in features.iter().zip(rows.chunks_exact(filters.len())) {
            ctx.set_feature(feature);
            for ((filter, predicate), &actual) in filters.iter().zip(&mut predicates).zip(row) {
                let expected = filter.evaluate(&ctx).is_truthy();
                assert_eq!(predicate.evaluate(&ctx).is_truthy(), expected);
                assert_eq!(actual, expected);
            }
            let individual = |key| layer.paint(key).evaluate(&EvalContext::at_zoom(zoom).with_feature(feature));
            let expected = keys.map(|key| individual(key).as_f64().unwrap().to_bits());
            assert_eq!(numbers.each_mut().map(|p| p.evaluate(&ctx).as_f64().unwrap().to_bits()), expected);
            let expected_color = individual(LineColor).to_json();
            assert_eq!(color.evaluate(&ctx).to_json(), expected_color);
            let v = batch.evaluate(feature).unwrap();
            assert_eq!(core::array::from_fn(|i| v[i].as_f64().unwrap().to_bits()), expected);
            assert_eq!(v[5].to_json(), expected_color);
        }
    }
}
