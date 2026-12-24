//! Scans and plans may memoize results by MVT property tags. Features that
//! share the same tags but differ in an input outside the properties must not
//! reuse each other's results.
use ml_style_vm::{
    EvalContext, Expression, Feature, GeometryType, GlobalState, Properties, TagTable, Value, compile_expression,
    plan::FilterPlan,
    style::{CompiledLayers, Paint},
};
use serde_json::{Value as J, json};
use std::sync::Arc;

/// Every feature has the same tags. Only id and geometry type vary.
fn features() -> Vec<Feature> {
    let keys: Vec<Arc<str>> = vec!["k".into(), "n".into(), "s".into()];
    let values = [json!("a"), json!(3), json!("7")].iter().map(Value::from_json).collect();
    let table = Arc::new(TagTable::new(keys, values, vec![0, 0, 1, 1, 2, 2]));
    let types = [GeometryType::Point, GeometryType::LineString, GeometryType::Polygon];
    (0..12)
        .map(|i| {
            let f = Feature::new(Properties::tags(table.clone(), 0..6)).with_geometry_type(types[i % 3]);
            if i % 4 == 3 { f } else { f.with_id(Value::from_json(&json!(i % 4))) }
        })
        .collect()
}

/// Inputs outside the feature properties, visited in an order that revisits earlier values.
fn contexts() -> Vec<(f64, J)> {
    let mut out = Vec::new();
    for zoom in [3., 3., 7., 3.] {
        for g in ["a", "b", "a"] {
            out.push((zoom, json!({"g": g, "w": if g == "a" { 2 } else { 5 }})));
        }
    }
    out
}

fn ctx<'a>(zoom: f64, state: &J, feature: &'a Feature) -> EvalContext<'a> {
    EvalContext::at_zoom(zoom).with_feature(feature).with_global_state(GlobalState::from_values(state).unwrap())
}

fn expressions() -> Vec<(J, J)> {
    let num = json!({"type": "number", "default": -1});
    let boolean = json!({"type": "boolean", "default": false});
    let string = json!({"type": "string", "default": ""});
    vec![
        (json!(["all", ["==", ["get", "k"], "a"], ["==", ["id"], 1]]), boolean.clone()),
        (json!(["case", ["==", ["get", "k"], "a"], ["to-number", ["id"], -2], 0]), num.clone()),
        (json!(["==", ["get", "k"], ["global-state", "g"]]), boolean.clone()),
        (json!(["*", ["get", "n"], ["number", ["global-state", "w"], 1]]), num.clone()),
        (json!(["step", ["zoom"], ["get", "n"], 5, ["*", 2, ["get", "n"]]]), num.clone()),
        (json!(["match", ["geometry-type"], "Point", ["get", "n"], "LineString", 10, 20]), num.clone()),
        (json!(["==", ["geometry-type"], "Polygon"]), boolean.clone()),
        (json!(["case", ["has", "$id"], 1, 0]), num.clone()),
        (json!(["concat", ["get", "k"], ["to-string", ["id"]], ["global-state", "g"]]), string.clone()),
        (json!(["match", ["get", "k"], "a", ["global-state", "g"], "z"]), string),
        (json!(["+", ["length", ["get", "k"]], ["to-number", ["get", "s"]], ["zoom"]]), num),
        (json!(["any", ["==", ["id"], 2], ["==", ["global-state", "g"], "b"]]), boolean),
    ]
}

/// A fresh compilation evaluated once, so nothing can be reused.
fn reference(json: &J, spec: &J, ctx: &EvalContext) -> J {
    compile_expression(json, spec, None).unwrap().evaluate(ctx).to_json()
}

#[test]
fn expression_scans_do_not_reuse_results_across_non_property_inputs() {
    let features = features();
    for (json, spec) in expressions() {
        let expr = compile_expression(&json, &spec, None).unwrap();
        let mut scan = expr.scan();
        for (zoom, state) in contexts() {
            for f in &features {
                let ctx = ctx(zoom, &state, f);
                let expected = reference(&json, &spec, &ctx);
                assert_eq!(expr.evaluate(&ctx).to_json(), expected, "{json} at {zoom} {state} {f:?}");
                assert_eq!(scan.evaluate(&ctx).to_json(), expected, "scan {json} at {zoom} {state} {f:?}");
            }
        }
    }
}

#[test]
fn filter_plans_do_not_reuse_results_across_non_property_inputs() {
    let features = features();
    let spec = json!({"type": "boolean", "default": false});
    let filters: Vec<J> = expressions().into_iter().filter(|(_, s)| *s == spec).map(|(j, _)| j).collect();
    let compiled: Vec<Arc<Expression>> =
        filters.iter().map(|j| Arc::new(compile_expression(j, &spec, None).unwrap())).collect();
    for plan_zoom in [3., 7.] {
        let plan = FilterPlan::new(&compiled);
        let n = plan.filter_count();
        for (_, state) in contexts() {
            let ctx0 = ctx(plan_zoom, &state, &features[0]);
            let mut scan = plan.scan(ctx0.environment());
            let expected: Vec<bool> = features
                .iter()
                .flat_map(|f| filters.iter().map(|j| reference(j, &spec, &ctx(plan_zoom, &state, f)) == json!(true)))
                .collect();

            let mut many = vec![false; n * features.len()];
            plan.evaluate_many(&ctx0, &features, &mut many).unwrap();
            assert_eq!(many, expected, "evaluate_many at {plan_zoom} {state}");

            for (i, f) in features.iter().enumerate() {
                let ctx = ctx(plan_zoom, &state, f);
                let mut one = vec![false; n];
                plan.evaluate(&ctx, &mut one).unwrap();
                assert_eq!(one, expected[i * n..][..n], "evaluate at {plan_zoom} {state} {f:?}");
                scan.evaluate(f, &mut one).unwrap();
                assert_eq!(one, expected[i * n..][..n], "scan at {plan_zoom} {state} {f:?}");
            }
        }
    }
}

fn line_style(paint: J) -> J {
    json!({
        "version": 8,
        "state": {"g": {"default": "a"}, "w": {"default": 2}},
        "sources": {"s": {"type": "vector", "tiles": ["https://example.com/{z}/{x}/{y}.pbf"]}},
        "layers": [{"id": "l", "type": "line", "source": "s", "source-layer": "x", "paint": paint}]
    })
}

#[test]
fn layer_scans_do_not_reuse_results_across_non_property_inputs() {
    let features = features();
    let keys = [
        Paint::LineOpacity,
        Paint::LineWidth,
        Paint::LineGapWidth,
        Paint::LineOffset,
        Paint::LineBlur,
        Paint::LineColor,
    ];
    let base = json!({
        "line-width": ["get", "n"], "line-opacity": 1, "line-gap-width": 0, "line-offset": 0, "line-blur": 0,
        "line-color": ["match", ["get", "k"], "a", "red", "blue"]
    });
    // Each variant makes one output depend on an input that MVT tags do not carry.
    let variants = [
        json!({"line-opacity": ["case", ["==", ["id"], 1], 0.5, 1]}),
        json!({"line-width": ["*", ["get", "n"], ["number", ["global-state", "w"], 1]]}),
        json!({"line-blur": ["case", ["==", ["get", "k"], ["global-state", "g"]], 1, 0]}),
        json!({"line-gap-width": ["step", ["zoom"], ["get", "n"], 5, ["*", 2, ["get", "n"]]]}),
        json!({"line-offset": ["match", ["geometry-type"], "LineString", ["get", "n"], 0]}),
        json!({"line-color": ["case", ["==", ["id"], 2], "red", "green"]}),
        json!({"line-color": ["case", ["==", ["global-state", "g"], "b"], "blue", "green"]}),
        json!({"line-color": ["match", ["geometry-type"], "Polygon", "blue", "green"]}),
    ];
    for variant in variants {
        let mut paint = base.clone();
        for (k, v) in variant.as_object().unwrap() {
            paint[k] = v.clone();
        }
        let style = line_style(paint);
        for dynamic in [false, true] {
            let compile = || CompiledLayers::compile(&style).0;
            let layers = compile();
            let layer = &layers[0];
            let properties = layer.try_property_plan(keys).unwrap();
            for (zoom, state) in contexts() {
                let state = if dynamic { state } else { json!({}) };
                let mut scan = properties.scan(ctx(zoom, &state, &features[0]).environment());
                for f in &features {
                    let ctx = ctx(zoom, &state, f);
                    let fresh = compile();
                    let want: Vec<J> = keys.iter().map(|&k| fresh[0].paint(k).evaluate(&ctx).to_json()).collect();
                    let at = format!("{variant} dynamic={dynamic} at {zoom} {state} {f:?}");
                    let got: Vec<J> = scan.evaluate(f).unwrap().iter().map(Value::to_json).collect();
                    assert_eq!(got, want, "property scan {at}");
                }
            }
        }
    }
    // Keep the test meaningful if eligibility changes.
}
