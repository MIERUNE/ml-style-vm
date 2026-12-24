//! Public filter group behavior: visibility, shared layouts and filter zoom.
use ml_style_vm::{Environment, GeometryType, Properties, Value};
use serde_json::json;

#[test]
fn grouped_visibility_preserves_shared_matches_and_separates_filter_zoom() {
    use ml_style_vm::style::CompiledLayers;
    let (layers, issues) = CompiledLayers::compile(&json!({"version":8,"layers":[
        {"id":"low","type":"line","source":"a","maxzoom":10,"filter":["has","k"]},
        {"id":"copy","ref":"low","paint":{"line-width":2}},
        {"id":"high","type":"line","source":"a","minzoom":10,"filter":["step",["zoom"],false,12,true]},
        {"id":"other","type":"line","source":"b","filter":["has","k"]},
        {"id":"fallback","type":"line","source":"a","filter":["==",["id"],1]},
        {"id":"all","type":"line","source":"a"}
    ]}));
    assert!(issues.is_empty(), "{issues:?}");
    let groups = layers.filter_groups();
    let low = groups[0].as_ref().unwrap();
    let high = groups[2].as_ref().unwrap();
    let copy = groups[1].as_ref().unwrap();
    assert_eq!(low.index(), copy.index());
    assert_eq!(low.index(), high.index());
    assert_ne!(low.index(), groups[3].as_ref().unwrap().index());
    assert!(groups[4].is_none() && groups[5].is_none());
    let input = [Properties::Object(std::sync::Arc::new([("k".into(), Value::Null)].into_iter().collect()))];
    for (display, filter, a, b) in
        [(9., 12., 1, 0), (9.9, 9., 1, 0), (10., 11., 0, 0), (10., 12., 0, 1), (f64::NAN, 12., 1, 1), (9., 12., 1, 0)]
    {
        let env = Environment::at_zoom(display).with_filter_zoom(filter);
        let hits = low.evaluate_many(&env, &input, |p| (p, GeometryType::LineString));
        assert_eq!(hits.features_for(low).len(), a);
        assert_eq!(hits.features_for(copy), hits.features_for(low));
        assert_eq!(hits.features_for(high).len(), b);
        assert_eq!(hits.union().len(), usize::from(a + b > 0));
    }
}

#[test]
fn dynamic_visibility_is_rechecked_at_the_same_zoom() {
    use ml_style_vm::{GlobalState, style::CompiledLayers};
    let (layers, issues) = CompiledLayers::compile(&json!({"state":{"vis":{"default":"none"}},"layers":[
        {"id":"a","type":"line","source":"s","filter":["has","k"],"layout":{"visibility":["global-state","vis"]}}
    ]}));
    assert!(issues.is_empty(), "{issues:?}");
    let groups = layers.filter_groups();
    let group = groups[0].as_ref().unwrap();
    let input = [Properties::Object(std::sync::Arc::new([("k".into(), Value::Null)].into_iter().collect()))];
    let env = Environment::at_zoom(12.);
    let visible = env.clone().with_global_state(GlobalState::from_values(&json!({"vis":"visible"})).unwrap());
    for (e, n) in [(&env, 0), (&visible, 1), (&env, 0)] {
        let hits = group.evaluate_many(e, &input, |p| (p, GeometryType::LineString));
        assert_eq!(hits.features_for(group).len(), n);
    }
}
