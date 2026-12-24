use ml_style_vm::{
    Environment, EvalContext, Feature, compile_expression,
    plan::{LayerPlan, ScanError},
    spatial::{DistanceTarget, SpatialError, SpatialEvaluator, SpatialRow, WithinTarget},
    style::CompiledLayers,
};
use serde_json::json;
use std::cell::Cell;
#[derive(Default)]
struct Local(Cell<usize>);
impl SpatialEvaluator for Local {
    fn within(&self, i: usize, _: &WithinTarget) -> Result<bool, SpatialError> {
        self.0.set(self.0.get() + 1);
        if i == 98 { Err(SpatialError::PreparationFailed) } else { Ok(i == 4) }
    }
    fn distance(&self, i: usize, _: &DistanceTarget) -> Result<f64, SpatialError> {
        match i {
            98 => Err(SpatialError::PreparationFailed),
            99 => Err(SpatialError::MissingPoint),
            100 => Ok(f64::NAN),
            _ => Ok(i as f64),
        }
    }
}
fn poly() -> serde_json::Value {
    json!(["within",{"type":"Polygon","coordinates":[[[-2,-2],[2,-2],[2,2],[-2,2],[-2,-2]]]}])
}
fn meters() -> serde_json::Value {
    json!(["distance",{"type":"Point","coordinates":[0,0]}])
}
#[test]
fn guards_and_missing_inputs() {
    let guard = compile_expression(&json!(["all", ["has", "no"], poly()]), &json!({"type":"boolean"}), None).unwrap();
    let expr = compile_expression(&poly(), &json!({"type":"boolean"}), None).unwrap();
    let distance =
        compile_expression(&json!(["+", 1, meters()]), &json!({"type":"number","default":-7}), None).unwrap();
    let f = Feature::default();
    let c = EvalContext::new(&f);
    let host = Local::default();
    let row = |index| SpatialRow::new(index, &host);
    assert!(!guard.try_evaluate_spatial(&c, &row(98)).unwrap().is_truthy());
    assert_eq!(host.0.get(), 0);
    assert!(expr.try_evaluate(&c).is_err());
    assert!(distance.try_evaluate(&c).is_err());
    assert!(expr.try_evaluate_spatial(&c, &row(98)).is_err());
    assert!(!expr.try_evaluate_spatial(&c, &row(100)).unwrap().is_truthy());
    assert!(distance.try_evaluate_spatial(&c, &row(100)).unwrap().as_f64().unwrap().is_nan());
    assert!(distance.try_evaluate_spatial(&c, &row(99)).unwrap_err().message.contains("missing a point"));
    assert_eq!(distance.evaluate_spatial(&c, &row(99)).as_f64(), Some(-7.));
    let chosen = row(4);
    let ctx = c;
    assert!(expr.try_evaluate_spatial(&ctx, &chosen).unwrap().is_truthy());
    assert!(expr.try_evaluate(&ctx.clone().with_feature(&f)).is_err());
    #[cfg(feature = "archive")]
    {
        let restored = ml_style_vm::Expression::from_archive(expr.to_archive().unwrap()).unwrap();
        assert!(restored.try_evaluate_spatial(&ctx, &chosen).unwrap().is_truthy());
    }
}
#[test]
fn row_order_and_reuse() {
    let layers = CompiledLayers::compile(&json!({"layers":[{"id":"a","type":"circle","source":"s","filter":poly()},
 {"id":"b","type":"circle","source":"s","filter":["<",meters(),6]}]}))
    .0;
    let p = LayerPlan::filters_only(&layers);
    let host = Local::default();
    let env = Environment::at_zoom(3.);
    let mut scan = p.scan(&env);
    let f = Feature::default();
    assert!(matches!(
        scan.evaluate_many(std::slice::from_ref(&f), |_, _, _| panic!()),
        Err(ScanError::MissingEvaluator)
    ));
    let mut hits = vec![];
    scan.evaluate_many_spatial(&host, &[(5, &f), (4, &f), (7, &f), (4, &f)], |i, l, _| hits.push((i, l))).unwrap();
    assert_eq!(hits, [(5, 1), (4, 0), (4, 1), (4, 0), (4, 1)]);
}

#[test]
fn short_circuiting_can_hide_an_error_even_when_the_moved_term_cannot_fail() {
    let spec = json!({"type":"boolean","default":false});
    let f = Feature::default();
    let c = EvalContext::new(&f);
    let host = Local::default();
    let row = SpatialRow::new(98, &host);
    for (left, right) in [
        (json!(["any", poly(), true]), json!(["any", true, poly()])),
        (json!(["!", ["all", poly(), false]]), json!(["!", ["all", false, poly()]])),
    ] {
        let a = compile_expression(&left, &spec, None).unwrap();
        let b = compile_expression(&right, &spec, None).unwrap();
        assert!(a.try_evaluate_spatial(&c, &row).is_err());
        assert!(!a.evaluate_spatial(&c, &row).is_truthy());
        let calls = host.0.get();
        assert!(b.try_evaluate_spatial(&c, &row).unwrap().is_truthy());
        assert_eq!(calls, host.0.get());
    }
}

#[test]
fn spatial_paint_uses_original_rows_when_attribute_filters_reuse_matches() {
    use ml_style_vm::style::Paint;
    let layers = CompiledLayers::compile(&json!({"layers":[
      {"id":"dots","source":"s","type":"circle","filter":["==",["get","k"],"ok"],
       "paint":{"circle-radius":meters(),"circle-opacity":["case",poly(),0.3,0.8]}}
    ]}))
    .0;
    let plan = LayerPlan::new(&layers, [Paint::CircleRadius, Paint::CircleOpacity]).unwrap();
    let local = Local::default();
    let table = std::sync::Arc::new(ml_style_vm::TagTable::new(
        vec!["k".into()],
        vec![ml_style_vm::Value::from("ok")],
        vec![0, 0],
    ));
    let f = Feature::new(ml_style_vm::Properties::tags(table, 0..2));
    let rows: Vec<_> = (0..40001).rev().map(|i| (i % 9, &f)).collect();
    let env = Environment::at_zoom(8.25).with_filter_zoom(8.);
    let mut scan = plan.scan(&env);
    let mut count = 0;
    scan.evaluate_many_spatial(&local, &rows, |idx, layer, values| {
        assert_eq!(idx, rows[count].0);
        assert_eq!(layer, 0);
        assert_eq!(values[0].as_f64(), Some(idx as f64));
        assert_eq!(values[1].as_f64(), Some(if idx == 4 { 0.3 } else { 0.8 }));
        count += 1;
    })
    .unwrap();
    assert_eq!(count, rows.len());
}

#[test]
fn decision_paths_use_the_same_row_and_bound_state() {
    use ml_style_vm::{GlobalState, plan::FilterPlan};
    use std::sync::Arc;

    let globals = GlobalState::from_values(&json!({"limit":5})).unwrap();
    let expr = Arc::new(
        compile_expression(
            &json!(["<", meters(), ["number", ["global-state", "limit"]]]),
            &json!({"type":"boolean"}),
            Some(&globals),
        )
        .unwrap(),
    );
    let plan = FilterPlan::new(std::slice::from_ref(&expr));
    let host = Local::default();
    let env = Environment::at_zoom(3.2).with_filter_zoom(3.);
    let f = Feature::default();
    let ctx = env.context().with_feature(&f);
    let mut scan = plan.scan(&env);
    for index in [4, 5, 4] {
        let row = SpatialRow::new(index, &host);
        let expected = index < 5;
        assert_eq!(expr.try_evaluate_spatial(&ctx, &row).unwrap().is_truthy(), expected);
        let mut out = [!expected];
        plan.evaluate_spatial(&ctx, &row, &mut out).unwrap();
        assert_eq!(out, [expected]);
        out[0] = !expected;
        scan.evaluate_spatial(&f, None, &row, &mut out).unwrap();
        assert_eq!(out, [expected]);
    }
}

#[test]
fn host_can_cache_targets_and_inspect_their_geometry() {
    use ml_style_vm::spatial::GeometryRef;
    use std::{cell::RefCell, collections::HashSet};

    #[derive(Default)]
    struct Cache {
        within: RefCell<HashSet<WithinTarget>>,
        distance: RefCell<HashSet<DistanceTarget>>,
    }

    impl SpatialEvaluator for Cache {
        fn within(&self, _: usize, t: &WithinTarget) -> Result<bool, SpatialError> {
            let mut polygons = t.polygons();
            assert_eq!(polygons.len(), 1);
            let Some(GeometryRef::Polygon(p)) = polygons.next() else { panic!() };
            assert_eq!(p.rings().next().unwrap()[0], [-2., -2.]);
            self.within.borrow_mut().insert(t.clone());
            Ok(true)
        }
        fn distance(&self, _: usize, t: &DistanceTarget) -> Result<f64, SpatialError> {
            let mut parts = t.geometries();
            assert_eq!(parts.len(), 3);
            assert!(matches!(parts.next(), Some(GeometryRef::Point([1., 2.]))));
            assert!(matches!(parts.next(),Some(GeometryRef::LineString(l)) if l==[[3.,4.],[5.,6.]]));
            assert!(
                matches!(parts.next(),Some(GeometryRef::Polygon(p)) if p.rings().len()==1 && p.rings().next().unwrap()[1]==[2.,0.])
            );
            self.distance.borrow_mut().insert(t.clone());
            Ok(42.)
        }
    }
    let input = json!(["distance",{"type":"FeatureCollection","features":[
        {"type":"Feature","geometry":{"type":"Point","coordinates":[1,2]}},
        {"type":"Feature","geometry":{"type":"LineString","coordinates":[[3,4],[5,6]]}},
        {"type":"Feature","geometry":{"type":"Polygon","coordinates":[[[0,0],[2,0],[1,1],[0,0]]]}}
    ]}]);
    let host = Cache::default();
    let f = Feature::default();
    let ctx = EvalContext::new(&f);
    let a = compile_expression(&poly(), &json!({"type":"boolean"}), None).unwrap();
    let b = compile_expression(&input, &json!({"type":"number"}), None).unwrap();
    for index in [0, 1] {
        let row = SpatialRow::new(index, &host);
        assert!(a.try_evaluate_spatial(&ctx, &row).unwrap().is_truthy());
        assert_eq!(b.try_evaluate_spatial(&ctx, &row).unwrap().as_f64(), Some(42.));
    }
    assert_eq!(host.within.borrow().len(), 1);
    assert_eq!(host.distance.borrow().len(), 1);
}

#[test]
fn spatial_paint_can_read_state_without_leaking_it_to_other_rows() {
    use ml_style_vm::{Object, Value, style::Paint};
    let (layers, diagnostics) = CompiledLayers::compile(&json!({"layers":[{
        "id":"dots","type":"circle","source":"s","paint":{
            "circle-radius":["case",poly(),["number",["feature-state","radius"],3],1]
        }
    }]}));
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    let plan = LayerPlan::new(&layers, [Paint::CircleRadius]).unwrap();
    let env = Environment::at_zoom(5.);
    let mut scan = plan.scan(&env);
    let f = Feature::default();
    let host = Local::default();
    let row = SpatialRow::new(4, &host);
    assert_eq!(scan.evaluate_many_spatial(&host, &[(4, &f)], |_, _, _| panic!()), Err(ScanError::FeatureStateRequired));
    assert_eq!(scan.evaluate_spatial(&f, None, &row, |_, _| panic!()), Err(ScanError::FeatureStateRequired));
    let mut state = Object::default();
    state.insert("radius".into(), Value::Number(9.));
    let mut values = Vec::new();
    for (index, s) in [(4, &state), (4, &Object::default()), (5, &state)] {
        scan.evaluate_spatial(&f, Some(s), &SpatialRow::new(index, &host), |_, v| values.push(v[0].as_f64().unwrap()))
            .unwrap();
    }
    assert_eq!(values, [9., 3., 1.]);
}

#[test]
fn missing_host_precedes_dispatch_and_leaves_outputs_untouched() {
    use ml_style_vm::{Object, plan::FilterPlan, style::Paint};
    use std::sync::Arc;

    let env = Environment::at_zoom(9.);
    let f = Feature::default();
    let state = Object::default();
    let ctx = env.context().with_feature(&f);
    let guarded = json!(["all", ["has", "never"], poly()]);
    let filters = [json!(false), guarded]
        .map(|input| Arc::new(compile_expression(&input, &json!({"type":"boolean"}), None).unwrap()));
    let plan = FilterPlan::new(&filters);
    let mut scan = plan.scan(&env);
    let mut out = [true; 2];
    let rows = std::slice::from_ref(&f);
    let missing = Err(ScanError::MissingEvaluator);
    assert_eq!(plan.evaluate(&ctx, &mut out), missing);
    assert_eq!(plan.evaluate_many(&ctx, rows, &mut out), missing);
    assert_eq!(scan.evaluate(&f, &mut out), missing);
    assert_eq!(scan.evaluate_with_state(&f, &state, &mut out), missing);
    assert_eq!(scan.evaluate_many(rows, &mut out), missing);
    assert_eq!(scan.evaluate_many(&[], &mut []), missing);
    assert_eq!(out, [true; 2]);

    let host = Local::default();
    let row = SpatialRow::new(98, &host);
    scan.evaluate_spatial(&f, None, &row, &mut out).unwrap();
    assert_eq!(out, [false; 2]);
    assert_eq!(host.0.get(), 0);

    let (layers, diagnostics) = CompiledLayers::compile(&json!({"layers":[{
        "id":"points","type":"circle","source":"s","paint":{"circle-radius":meters()}
    }]}));
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    let props = layers[0].try_property_plan([Paint::CircleRadius]).unwrap();
    let mut scan = props.scan(&env);
    assert!(matches!(scan.evaluate(None), Err(ScanError::MissingEvaluator)));
    assert!(matches!(scan.evaluate(&f), Err(ScanError::MissingEvaluator)));
    assert!(matches!(scan.evaluate_with_state(&f, &state), Err(ScanError::MissingEvaluator)));
    let values = scan.evaluate_spatial(&f, None, &SpatialRow::new(7, &host)).unwrap();
    assert_eq!(values[0].as_f64(), Some(7.));
}

#[test]
fn spatial_scans_require_state_only_when_read_and_do_not_reuse_it() {
    use ml_style_vm::{Object, Value, plan::FilterPlan, style::Paint};
    use std::sync::Arc;
    let env = Environment::at_zoom(3.);
    let host = Local::default();
    let row = SpatialRow::new(4, &host);
    let f = Feature::default();
    let filter = json!(["all", poly(), ["==", ["feature-state", "visible"], true]]);
    let plan = FilterPlan::new(&[Arc::new(compile_expression(&filter, &json!({"type":"boolean"}), None).unwrap())]);
    let mut filters = plan.scan(&env);
    let (layers, diagnostics) = CompiledLayers::compile(&json!({"layers":[{
        "id":"points","type":"circle","source":"s","paint":{"circle-radius":["case",filter,8,1]}
    }]}));
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    let props = layers[0].try_property_plan([Paint::CircleRadius]).unwrap();
    let mut props = props.scan(&env);
    let mut out = [true];
    assert_eq!(
        plan.evaluate_spatial(&env.context().with_feature(&f), &row, &mut out),
        Err(ScanError::FeatureStateRequired)
    );
    // As with LayerScan, a mixed plan must switch to single-row evaluation first.
    let err = Err(ScanError::FeatureStateRequired);
    assert_eq!(plan.evaluate_many(&env.context(), std::slice::from_ref(&f), &mut out), err);
    assert_eq!(filters.evaluate_many(std::slice::from_ref(&f), &mut out), err);
    assert_eq!(filters.evaluate(&f, &mut out), Err(ScanError::MissingEvaluator));
    assert_eq!(filters.evaluate_spatial(&f, None, &row, &mut out), Err(ScanError::FeatureStateRequired));
    assert!(matches!(props.evaluate_spatial(&f, None, &row), Err(ScanError::FeatureStateRequired)));
    assert_eq!(host.0.get(), 0);
    assert!(out[0]);
    let visible = Object::from_iter([("visible".into(), Value::Bool(true))]);
    for (state, hit) in [(&visible, true), (&Object::default(), false), (&visible, true)] {
        let ctx = env.context().with_feature_and_state(&f, state);
        plan.evaluate_spatial(&ctx, &row, &mut out).unwrap();
        assert_eq!(out, [hit]);
        out[0] = !hit;
        filters.evaluate_spatial(&f, Some(state), &row, &mut out).unwrap();
        assert_eq!(out, [hit]);
        let values = props.evaluate_spatial(&f, Some(state), &row).unwrap();
        assert_eq!(values[0].as_f64(), Some(if hit { 8. } else { 1. }));
    }
}

#[test]
fn property_scan_requires_a_host_even_after_a_valid_spatial_row() {
    use ml_style_vm::{plan::ScanError, style::Paint};
    let layers = CompiledLayers::compile(&json!({"layers":[
        {"id":"dots","source":"s","type":"circle","paint":{"circle-radius":meters()}}
    ]}))
    .0;
    let plan = layers[0].property_plan([Paint::CircleRadius]);
    let env = Environment::at_zoom(4.);
    let mut scan = plan.scan(&env);
    let host = Local::default();
    let f = Feature::default();
    assert!(matches!(scan.evaluate(None), Err(ScanError::MissingEvaluator)));
    for index in [4, 5, 4] {
        assert!(matches!(scan.evaluate(&f), Err(ScanError::MissingEvaluator)));
        let values = scan.evaluate_spatial(&f, None, &SpatialRow::new(index, &host)).unwrap();
        assert_eq!(values[0].as_f64(), Some(index as f64));
        assert!(matches!(
            scan.evaluate_with_state(&f, &ml_style_vm::Object::default()),
            Err(ScanError::MissingEvaluator)
        ));
    }
}
