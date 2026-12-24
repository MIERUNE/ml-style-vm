use ml_style_vm::{
    EvalContext,
    plan::LayerPlan,
    style::{CompiledLayers, Paint},
};
use serde_json::json;

#[test]
fn filters_only_keeps_unfiltered_layers_and_duplicate_filter_slots() {
    let layers = CompiledLayers::compile(&json!({"layers":[
        {"id":"first","type":"line","filter":["<",["zoom"],12]},
        {"id":"always","type":"fill"},
        {"id":"last","ref":"first"}
    ]}))
    .0;
    let plan = LayerPlan::filters_only(&layers);
    assert_eq!(plan.layer_count(), 3);
    let features = [ml_style_vm::Feature::default(), ml_style_vm::Feature::default()];
    for (zoom, expected) in [(11., vec![0, 1, 2]), (12., vec![1])] {
        let mut hits = vec![Vec::new(); features.len()];
        plan.scan(&ml_style_vm::Environment::at_zoom(15.).with_filter_zoom(zoom))
            .evaluate_many(&features, |feature, layer, values| {
                assert!(values.is_empty());
                hits[feature].push(layer);
            })
            .unwrap();
        assert_eq!(hits, vec![expected; features.len()]);
    }
}

#[test]
fn tile_filter_and_display_paint_use_independent_zooms() {
    let style = json!({"version":8,"layers":[
        {"id":"roads","type":"line","source":"roads",
         "filter":["step",["zoom"],false,12,true],
         "paint":{"line-width":["interpolate",["linear"],["zoom"],10,2,14,10]}}
    ]});
    let layers = CompiledLayers::compile(&style).0;
    assert!(layers[0].filter().is_some());
    let plan = LayerPlan::new(&layers, [Paint::LineWidth]).unwrap();

    let feature = ml_style_vm::Feature::default();
    let mut ctx = EvalContext::default().with_feature(&feature);
    for (display, tile, expected) in
        [(11., 12., Some(4.)), (13., 11., None), (13., 12., Some(8.)), (11., 12., Some(4.))]
    {
        ctx.set_zoom(display);
        let mut results = Vec::new();
        let mut scan = plan.scan(&ctx.environment().clone().with_filter_zoom(tile));
        scan.evaluate(&feature, |_, values| results.push(values[0].as_f64().unwrap())).unwrap();
        assert_eq!(results, expected.as_slice());
        // An unused image lookup must not affect either zoom.
        for bulk_ctx in [&ctx, &EvalContext::at_zoom(display).with_image_lookup(&|_| false)] {
            let mut bulk = vec![];
            plan.scan(&bulk_ctx.environment().clone().with_filter_zoom(tile))
                .evaluate_many(std::slice::from_ref(&feature), |i, layer, row| {
                    assert_eq!((i, layer), (0, 0));
                    bulk.push(row[0].as_f64().unwrap());
                })
                .unwrap();
            assert_eq!(bulk, results);
        }
        assert_eq!(ctx.globals().zoom, display);
        results.clear();
        plan.scan(ctx.environment()).evaluate(&feature, |_, values| results.push(values[0].as_f64().unwrap())).unwrap();
        assert_eq!(results, if display >= 12. { vec![8.] } else { vec![] });
    }
}

#[test]
fn mixed_selection_preserves_order_and_rebinds_tags_with_or_without_sharing() {
    use ml_style_vm::{
        Feature, Properties, TagTable, Value,
        style::{Layout, Property, Style},
    };
    use std::sync::Arc;
    let doc = Style::parse_lenient(json!({"version":8,"layers":[
        {"id":"points","type":"circle","source":"points",
         "layout":{"circle-sort-key":["number",["get","rank"]]},
         "paint":{"circle-radius":["number",["get","radius"]]}}
    ]}));
    let layer = &doc.layers()[0];
    let paint = Property::Paint(Paint::CircleRadius);
    let layout = Property::Layout(Layout::CircleSortKey);
    for selection in [vec![paint, layout], vec![paint, layout, paint]] {
        let plan = layer.try_property_plan(selection.clone()).unwrap();
        let mut scan = plan.scan(&ml_style_vm::Environment::at_zoom(12.));
        for (radius, rank) in [(2., 7.), (4., 8.), (2., 7.)] {
            let table = Arc::new(TagTable::new(
                vec!["radius".into(), "rank".into()],
                vec![Value::Number(radius), Value::Number(rank)],
                vec![0, 0, 1, 1, 0, 1, 1, 0],
            ));
            for (start, r, k) in [(0, radius, rank), (4, rank, radius), (0, radius, rank)] {
                let feature = Feature::new(Properties::tags(table.clone(), start..start + 4));
                let row = scan.evaluate(&feature).unwrap();
                assert_eq!(row.len(), selection.len());
                for (v, want) in row.iter().zip([r, k, r]) {
                    assert_eq!(v.as_f64(), Some(want));
                }
            }
        }
    }
}

#[test]
fn bulk_indices_survive_chunk_boundaries_and_switches_to_single_evaluation() {
    use ml_style_vm::{Feature, Properties, TagTable, Value};
    use std::sync::Arc;
    let style = json!({"layers":[
        {"id":"a","type":"line","filter":["==",["get","k"],1],"paint":{"line-width":3}},
        {"id":"b","type":"line","filter":["==",["get","k"],2],"paint":{"line-width":4}},
        {"id":"c","type":"line","paint":{"line-width":5}}
    ]});
    let layers = CompiledLayers::compile(&style).0;
    let plan = LayerPlan::new(&layers, [Paint::LineWidth]).unwrap();
    let mut scan = plan.scan(&ml_style_vm::Environment::at_zoom(12.));
    let table = Arc::new(TagTable::new(vec!["k".into()], vec![Value::Number(1.), Value::Number(2.)], vec![0, 0, 0, 1]));
    let features: Vec<_> = (0..16387)
        .map(|i| {
            let start = 2 * (i % 2);
            Feature::new(Properties::tags(table.clone(), start..start + 2))
        })
        .collect();

    scan.evaluate_many(&[], |_, _, _| panic!()).unwrap();
    let mut count = 0;
    scan.evaluate_many(&features, |i, layer, values| {
        assert_eq!(i, count / 2);
        assert_eq!(layer, if count % 2 == 0 { i % 2 } else { 2 });
        assert_eq!(values[0].as_f64(), Some(3. + layer as f64));
        count += 1;
    })
    .unwrap();
    assert_eq!(count, features.len() * 2);
    let mut ids = vec![];
    scan.evaluate(&features[1], |layer, _| ids.push(layer)).unwrap();
    assert_eq!(ids, [1, 2]);
}

#[test]
fn state_is_local_to_one_feature() {
    use ml_style_vm::{Feature, Object, Value};
    let style =
        json!({"layers":[{"id":"a","type":"line","paint":{"line-width":["number",["feature-state","width"],2]}}]});
    let layers = CompiledLayers::compile(&style).0;
    let plan = LayerPlan::new(&layers, [Paint::LineWidth]).unwrap();
    let mut scan = plan.scan(&ml_style_vm::Environment::default());
    let f = Feature::default();
    let state = Object::from_iter([("width".into(), Value::Number(7.))]);

    let mut widths = vec![];
    scan.evaluate_with_state(&f, &state, |_, v| widths.push(v[0].as_f64())).unwrap();

    scan.evaluate(&f, |_, v| widths.push(v[0].as_f64())).unwrap();
    scan.evaluate_with_state(&f, None, |_, v| widths.push(v[0].as_f64())).unwrap();
    assert_eq!(widths, [Some(7.), Some(2.), Some(2.)]);
}

#[test]
fn bulk_rejects_stateful_outputs_before_visiting() {
    use ml_style_vm::{Environment, Feature, plan::ScanError};
    let style =
        json!({"layers":[{"id":"a","type":"line","paint":{"line-width":["number",["feature-state","width"],2]}}]});
    let layers = CompiledLayers::compile(&style).0;
    let plan = LayerPlan::new(&layers, [Paint::LineWidth]).unwrap();
    let mut scan = plan.scan(&Environment::default());
    let err = scan.evaluate_many(&[Feature::default()], |_, _, _| panic!()).unwrap_err();
    assert_eq!(err, ScanError::FeatureStateRequired);
    assert!(err.to_string().contains("evaluate_with_state"));
}

#[test]
fn wide_scan_keeps_shared_and_unfiltered_layers_in_input_order() {
    use ml_style_vm::{Feature, Properties, TagTable, Value};
    use std::sync::Arc;
    let layers: Vec<_> = (0..137)
        .map(|i| {
            let mut layer = json!({"id":i.to_string(),"type":"line","paint":{"line-width":i+1}});
            if i % 31 != 0 {
                layer["filter"] = json!(["==", ["get", "k"], i % 19]);
            }
            layer
        })
        .collect();
    let style = json!({"layers":layers});
    let layers = CompiledLayers::compile(&style).0;
    let plan = LayerPlan::new(&layers, [Paint::LineWidth]).unwrap();
    let mut scan = plan.scan(&ml_style_vm::Environment::at_zoom(12.));
    let table = Arc::new(TagTable::new(
        vec!["k".into()],
        (0..20).map(|i| Value::Number(i as f64)).collect(),
        (0..20).flat_map(|i| [0, i]).collect(),
    ));
    let features: Vec<_> = (0..2001)
        .map(|i| {
            let start = 2 * (i % 20);
            Feature::new(Properties::tags(table.clone(), start..start + 2))
        })
        .collect();

    let mut actual = Vec::new();
    scan.evaluate_many(&features, |i, l, v| actual.push((i, l, v[0].as_f64().unwrap()))).unwrap();
    let expected: Vec<_> = (0..features.len())
        .flat_map(|i| {
            (0..layers.len()).filter(move |l| l % 31 == 0 || l % 19 == i % 20).map(move |l| (i, l, (l + 1) as f64))
        })
        .collect();
    assert_eq!(actual, expected);
    for (i, feature) in features.iter().enumerate().take(20) {
        let mut one = vec![];
        scan.evaluate(feature, |l, _| one.push(l)).unwrap();
        assert!(one.into_iter().eq(expected.iter().filter(|e| e.0 == i).map(|e| e.1)));
    }
}

#[test]
fn short_filters_reuse_only_decisions_and_resume_at_dictionary_changes() {
    use ml_style_vm::{Feature, Properties, TagTable, Value};
    use std::sync::Arc;

    // More distinct pairs than the cache has slots. Repeat in reverse order
    // with varying paint inputs, then reuse the same indices in a new table.
    let mut batch = Vec::new();
    for reverse in [false, true] {
        let mut tags = Vec::new();
        for i in (0..2048).chain((0..2048).rev()) {
            let w = tags.len() as u32 / 12 % 7;
            tags.extend([0, 0, 1, i % 64, 2, i / 64, 1, u32::MAX, u32::MAX, 1, 3, w]);
        }
        let table = Arc::new(TagTable::new(
            vec!["a".into(), "a".into(), "b".into(), "w".into()],
            (0..64).map(|i| Value::Number(if reverse { 63. - i as f64 } else { i as f64 })).collect(),
            tags,
        ));
        for i in 0..4096 {
            batch.push(Feature::new(Properties::tags(table.clone(), 12 * i..12 * i + 12)));
        }
        batch.push(Feature::default());
    }

    let filters = [
        json!(["step", ["zoom"], ["<", ["get", "a"], 24], 11, ["==", ["get", "a"], 7]]),
        json!(["==", ["get", "b"], 23]),
        json!(["!", ["has", "a"]]),
        json!([">", ["get", "a"], 40]),
    ];
    for n in 1..=4 {
        let definitions: Vec<_> = filters[..n]
            .iter()
            .enumerate()
            .map(|(i, filter)| {
                json!({
                    "id":i.to_string(), "type":"line","source":"s","filter":filter,
                    "paint":{"line-width":["step",["zoom"],0,12,["number",["get","w"],9]]}
                })
            })
            .collect();
        let style = json!({"layers":definitions});
        let layers = CompiledLayers::compile(&style).0;
        assert!(layers.iter().all(|l| l.filter().is_some()));
        let plan = LayerPlan::new(&layers, [Paint::LineWidth]).unwrap();
        for zoom in [10., 11.] {
            let mut scan = plan.scan(&ml_style_vm::Environment::at_zoom(12.).with_filter_zoom(zoom));
            let mut expected = Vec::new();
            for (i, f) in batch.iter().enumerate() {
                scan.evaluate(f, |l, v| expected.push((i, l, v[0].as_f64()))).unwrap();
            }
            let mut actual = Vec::new();
            scan.evaluate_many(&batch, |i, l, v| actual.push((i, l, v[0].as_f64()))).unwrap();
            assert_eq!(actual, expected);
        }
    }
}

#[test]
fn single_filter_visits_hits_in_order_across_words_and_chunks() {
    use ml_style_vm::{Feature, Value};
    let style = json!({"layers":[{"id":"a","type":"line","filter":["==",["id"],1]}]});
    let layers = CompiledLayers::compile(&style).0;
    let plan = LayerPlan::new(&layers, [Paint::LineWidth]).unwrap();
    let mut scan = plan.scan(&ml_style_vm::Environment::default());
    let mut features = vec![Feature::default(); 32779];
    for hits in [vec![], vec![0, 1, 7, 8, 15, 16, 32767, 32768, 32778], (0..features.len()).collect()] {
        for &i in &hits {
            features[i].id = Some(Value::Number(1.));
        }
        let mut actual = Vec::new();
        scan.evaluate_many(&features, |i, _, _| actual.push(i)).unwrap();
        assert_eq!(actual, hits);
    }
}

#[test]
fn sample_inputs_are_not_layer_outputs() {
    use ml_style_vm::plan::LayerPlanErrorKind;
    for (ty, key, operator) in
        [("line", Paint::LineGradient, "line-progress"), ("heatmap", Paint::HeatmapColor, "heatmap-density")]
    {
        let style = json!({"layers":[{"id":"gradient","type":ty, "paint":{
           (ml_style_vm::style::Key::name(key)):["interpolate", ["linear"], [operator],0,"red",1,"blue"]
        }}]});
        let layers = CompiledLayers::compile(&style).0;
        let err = LayerPlan::new(&layers, [key]).err().unwrap();
        assert_eq!(err.kind, LayerPlanErrorKind::SampleInput);
        assert_eq!(err.layer_id, "gradient");
        let message = err.to_string();
        assert!(message.contains("gradient") && message.contains(ml_style_vm::style::Key::name(key)));
    }
}

#[test]
fn spatial_scan_preflights_the_whole_batch_and_uses_host_tiles() {
    use ml_style_vm::{CanonicalTileId, Environment, Feature, GeometryType, plan::ScanError};
    let style = json!({"layers":[{"id":"a","type":"circle","filter":["within",
        {"type":"Polygon","coordinates":[[[-5,-5],[5,-5],[5,5],[-5,5],[-5,-5]]]}]}]});
    let layers = CompiledLayers::compile(&style).0;
    let plan = LayerPlan::new(&layers, [Paint::CircleRadius]).unwrap();
    let mut scan = plan.scan(&Environment::default());
    let world = CanonicalTileId { z: 0, x: 0, y: 0 };
    let point = Feature::default().with_geometry_type(GeometryType::Point);
    let geom = vec![vec![[4096., 4096.]]];
    let features = [point.clone(), point];
    let err = scan.evaluate_many(&features, |_, _, _| panic!()).unwrap_err();
    assert_eq!(err, ScanError::MissingEvaluator);
    assert!(err.to_string().contains("host"));

    use ml_style_vm::spatial::{DistanceTarget, SpatialError, SpatialEvaluator, WithinTarget};
    struct Tiles([Shape; 2]);
    impl SpatialEvaluator for Tiles {
        fn within(&self, i: usize, t: &WithinTarget) -> Result<bool, SpatialError> {
            self.0[i].within(0, t)
        }
        fn distance(&self, i: usize, t: &DistanceTarget) -> Result<f64, SpatialError> {
            self.0[i].distance(0, t)
        }
    }
    for (tile, expected) in [(world, vec![0, 1]), (CanonicalTileId { z: 1, x: 0, y: 0 }, vec![0])] {
        let host = Tiles([Shape::new(&features[0], world, geom.clone()), Shape::new(&features[1], tile, geom.clone())]);
        let mut hits = vec![];
        scan.evaluate_many_spatial(&host, &[(0, &features[0]), (1, &features[1])], |i, _, _| hits.push(i)).unwrap();
        assert_eq!(hits, expected);
        let mut single = vec![];
        scan.evaluate_spatial(&features[0], None, &host.0[0].row(), |l, _| single.push(l)).unwrap();
        assert_eq!(single, [0]);
    }
    assert_eq!(scan.evaluate(&features[1], |_, _| panic!()), Err(ScanError::MissingEvaluator));
}

#[test]
fn layer_scan_owns_its_environment_across_tiles() {
    use ml_style_vm::{Environment, Feature, GlobalState, Properties, TagTable, Value};
    use std::sync::Arc;
    let style = json!({"layers":(0..8).map(|i|json!({"id":i.to_string(),"type":"line",
        "filter":["==",["get","k"],["global-state","accept"]],
        "paint":{"line-width":["step",["zoom"],["+",1,["number",["global-state","width"]]],2,["+",2,["number",["global-state","width"]]]]}})).collect::<Vec<_>>()});
    let layers = CompiledLayers::compile(&style).0;
    let plan = LayerPlan::new(&layers, [Paint::LineWidth]).unwrap();
    let mut env =
        Environment::at_zoom(1.).with_global_state(GlobalState::from_values(&json!({"accept":"a","width":3})).unwrap());
    let mut first = plan.scan(&env);
    env.globals.global_state = Some(GlobalState::from_values(&json!({"accept":"b","width":7})).unwrap());
    // The two scans have identical zooms, so zoom alone cannot isolate cached rows.
    let mut second = plan.scan(&env);
    env.globals.zoom = 2.;
    let mut zoomed = plan.scan(&env);
    for reverse in [false, true, false] {
        let mut values = vec![Value::from("a"), Value::from("b")];
        if reverse {
            values.reverse();
        }
        let table = Arc::new(TagTable::new(vec!["k".into()], values, vec![0, 0, 0, 1]));
        let features: Vec<_> = (0..64)
            .map(|i| {
                let start = 2 * (i % 2);
                Feature::new(Properties::tags(table.clone(), start..start + 2))
            })
            .collect();
        for (scan, parity, width) in [(&mut first, 0, 4.), (&mut second, 1, 8.), (&mut zoomed, 1, 9.)] {
            let mut count = 0;
            scan.evaluate_many(&features, |i, _, row| {
                assert_eq!(i % 2, parity ^ usize::from(reverse));
                assert_eq!(row[0].as_f64(), Some(width));
                count += 1;
            })
            .unwrap();
            assert_eq!(count, 256);
        }
    }
}

#[path = "support/spatial.rs"]
mod spatial;
use spatial::Shape;
