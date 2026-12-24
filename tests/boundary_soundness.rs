//! Sampled IEEE-754 boundary & soundness verification for `Ranges::build`,
//! `FilterConstraints`, and `Dependencies` non-interference.

use ml_style_vm::{
    CanonicalTileId, Environment, EvalContext, Expression, Feature, GeometryType, GlobalState, Globals, Object,
    Properties, RuntimeError, TagTable, Value,
    analysis::{Dependencies as D, PropertyKeys},
    compile_expression, compile_filter,
    plan::FilterPlan,
};
use serde_json::{Value as J, json};
use std::sync::Arc;

#[cfg(feature = "internal-testing")]
use ml_style_vm::plan::{FilterBatch, FilterSet};

const SUBNORMAL: f64 = f64::from_bits(1);

fn edge_floats(stops: &[f64]) -> Vec<f64> {
    let mut vals = vec![
        f64::NAN,
        f64::NEG_INFINITY,
        f64::MIN,
        -1e100,
        -10.0,
        -1.0,
        -f64::MIN_POSITIVE.next_up(),
        -f64::MIN_POSITIVE,
        -f64::MIN_POSITIVE.next_down(),
        -SUBNORMAL,
        -0.0,
        0.0,
        SUBNORMAL,
        f64::MIN_POSITIVE.next_down(),
        f64::MIN_POSITIVE,
        f64::MIN_POSITIVE.next_up(),
        1.0,
        8.0,
        10.0,
        1e100,
        f64::MAX,
        f64::INFINITY,
    ];
    for &s in stops {
        vals.push(s.next_down());
        vals.push(s);
        vals.push(s.next_up());
    }
    vals
}

fn edge_tag_values(stops: &[f64]) -> Vec<Option<Value>> {
    let mut out: Vec<Option<Value>> = vec![
        None,
        Some(Value::Null),
        Some(Value::Bool(false)),
        Some(Value::Bool(true)),
        Some(Value::from("")),
        Some(Value::from("0")),
        Some(Value::from("-0")),
        Some(Value::from("1")),
        Some(Value::from("NaN")),
        Some(Value::from("road")),
        Some(Value::Array(Arc::from([Value::Number(0.0)]))),
        Some(Value::Object(Arc::new(Object::default()))),
    ];
    for n in edge_floats(stops) {
        out.push(Some(Value::Number(n)));
    }
    out
}

fn make_feature_variants(key: &str, value: Option<&Value>) -> [Feature; 2] {
    let obj = match value {
        Some(v) => {
            let mut m = Object::default();
            m.insert(Arc::from(key), v.clone());
            Arc::new(m)
        }
        None => Arc::new(Object::default()),
    };
    let object_feature = Feature::new(Properties::Object(obj)).with_geometry_type(GeometryType::Point);
    let tag_feature = match value {
        Some(v) => {
            let table = Arc::new(TagTable::new(vec![Arc::from(key)], vec![v.clone()], vec![0, 0]));
            Feature::new(Properties::tags(table, 0..2)).with_geometry_type(GeometryType::Point)
        }
        None => {
            let table = Arc::new(TagTable::new(vec![Arc::from(key)], vec![], vec![]));
            Feature::new(Properties::tags(table, 0..0)).with_geometry_type(GeometryType::Point)
        }
    };
    [object_feature, tag_feature]
}

fn verify_filter_plan_equivalence(filters: &[Arc<Expression>], zooms: &[f64], values: &[Option<Value>]) {
    let plan = FilterPlan::new(filters);
    let n = filters.len();
    #[cfg(feature = "internal-testing")]
    let batches = {
        let refs: Vec<&Expression> = filters.iter().map(Arc::as_ref).collect();
        FilterBatch::compile(&refs)
    };

    let features: Vec<Feature> = values.iter().flat_map(|v| make_feature_variants("x", v.as_ref())).collect();

    for &z in zooms {
        let ctx_base = EvalContext::at_zoom(z);
        let mut many = vec![true; features.len() * n];
        plan.evaluate_many(&ctx_base, &features, &mut many).unwrap();

        let mut scan = plan.scan(&Environment::at_zoom(z));
        let mut scanned_many = vec![false; features.len() * n];
        scan.evaluate_many(&features, &mut scanned_many).unwrap();
        assert_eq!(scanned_many, many, "scan.evaluate_many mismatch at z={z:?}");

        for (fi, (feature, row)) in features.iter().zip(many.chunks_exact(n)).enumerate() {
            let ctx = EvalContext::at_zoom(z).with_feature(feature);
            let expected: Vec<bool> = filters
                .iter()
                .map(|f| {
                    let scalar = matches!(f.evaluate(&ctx), Value::Bool(true));
                    #[cfg(feature = "internal-testing")]
                    {
                        let tree = matches!(f.evaluate_tree(&ctx), Ok(Value::Bool(true)));
                        assert_eq!(scalar, tree, "scalar vs tree mismatch at z={z:?} feature#{fi}");
                    }
                    scalar
                })
                .collect();

            assert_eq!(row, expected.as_slice(), "plan.evaluate_many mismatch at z={z:?} feature#{fi}");

            let mut single = vec![false; n];
            plan.evaluate(&ctx, &mut single).unwrap();
            assert_eq!(single, expected, "plan.evaluate mismatch at z={z:?} feature#{fi}");

            let mut local = vec![true; n];
            scan.evaluate(feature, &mut local).unwrap();
            assert_eq!(local, expected, "scan.evaluate mismatch at z={z:?} feature#{fi}");

            #[cfg(feature = "internal-testing")]
            for (range, batch) in &batches {
                let result = batch.evaluate(z, feature.geometry_type.unwrap(), &feature.properties);
                let mut all = FilterSet::default();
                for (i, slot) in range.clone().zip(batch.slots()) {
                    all.insert(slot);
                    if let Some(b) = result.get(slot) {
                        assert_eq!(b, expected[i], "FilterBatch slot {i} mismatch at z={z:?} feature#{fi}");
                    }
                }
                if let Some(indices) = result.matching_indices() {
                    let want: Vec<usize> =
                        expected[range.clone()].iter().enumerate().filter_map(|(i, &b)| b.then_some(i)).collect();
                    assert_eq!(indices.collect::<Vec<_>>(), want, "FilterBatch indices at z={z:?} feature#{fi}");
                    assert_eq!(result.may_match(&all), !want.is_empty());
                } else {
                    assert!(result.may_match(&all));
                }
            }
        }
    }
}

#[test]
fn ranges_table_matches_scalar_evaluation_at_all_ieee754_boundaries() {
    // Exercise the extremal cuts covered by the Kani harnesses against the real VM.
    let stops =
        [f64::MIN, -1.0, -f64::MIN_POSITIVE, -SUBNORMAL, -0.0, 0.0, SUBNORMAL, f64::MIN_POSITIVE, 1.0, 8.0, f64::MAX];
    let ops = ["<", "<=", ">", ">=", "==", "!="];

    // Plan A: modern expression comparisons on ["get", "x"] around zero, subnormals, and normal stops.
    // Combining >3 cuts on a single numeric slot triggers `Ranges::build` (`Insn::Ranges`).
    let mut expr_filters = Vec::new();
    for &stop in &stops {
        for &op in &ops {
            expr_filters.push(Arc::new(compile_filter(&json!([op, ["get", "x"], stop]), None).unwrap()));
            expr_filters.push(Arc::new(compile_filter(&json!([op, stop, ["get", "x"]]), None).unwrap()));
        }
    }
    // Add negated and compound range predicates on the same slot.
    expr_filters.push(Arc::new(
        compile_filter(&json!(["all", [">=", ["get", "x"], -f64::MIN_POSITIVE], ["<=", ["get", "x"], 0.0]]), None)
            .unwrap(),
    ));
    expr_filters.push(Arc::new(
        compile_filter(&json!(["!", ["all", [">", ["get", "x"], 0.0], ["<", ["get", "x"], 1.0]]]), None).unwrap(),
    ));
    expr_filters.push(Arc::new(
        compile_filter(&json!(["any", ["==", ["get", "x"], 0.0], ["<", ["get", "x"], -1.0]]), None).unwrap(),
    ));

    let values = edge_tag_values(&stops);
    verify_filter_plan_equivalence(&expr_filters, &[0.0, 8.0], &values);

    // Plan B: legacy filter numeric comparisons around exact boundary stops.
    let mut legacy_filters = Vec::new();
    for &stop in &[-1.0, 0.0, f64::MIN_POSITIVE, 1.0, 8.0] {
        for &op in &ops {
            legacy_filters.push(Arc::new(compile_filter(&json!([op, "x", stop]), None).unwrap()));
        }
    }
    verify_filter_plan_equivalence(&legacy_filters, &[4.0], &values);

    // Plan C: zoom-based range comparisons across edge zooms including NaN, ±Inf, -0.0, subnormals.
    let zoom_stops = [-0.0, 0.0, SUBNORMAL, f64::MIN_POSITIVE, 4.0, 8.0, 12.0, f64::MAX];
    let mut zoom_filters = Vec::new();
    for &stop in &zoom_stops {
        for &op in &ops {
            zoom_filters.push(Arc::new(compile_filter(&json!([op, ["zoom"], stop]), None).unwrap()));
        }
    }
    let zooms = edge_floats(&zoom_stops);
    verify_filter_plan_equivalence(&zoom_filters, &zooms, &[None, Some(Value::Number(0.0))]);
}

#[test]
fn filter_constraints_soundness_at_all_ieee754_boundaries_and_tags() {
    let stops = [
        f64::MIN,
        -1e100,
        -1.0,
        -f64::MIN_POSITIVE,
        -SUBNORMAL,
        -0.0,
        0.0,
        SUBNORMAL,
        f64::MIN_POSITIVE,
        1.0,
        8.0,
        1e100,
        f64::MAX,
    ];
    let ops = ["<", "<=", ">", ">=", "==", "!="];

    let mut filter_jsons = Vec::new();
    for &stop in &stops {
        for &op in &ops {
            filter_jsons.push(json!([op, ["get", "x"], stop]));
            filter_jsons.push(json!([op, stop, ["get", "x"]]));
            filter_jsons.push(json!(["!", [op, ["get", "x"], stop]]));
            filter_jsons.push(json!([op, "x", stop]));
            filter_jsons.push(json!(["none", [op, "x", stop]]));
        }
    }
    // Zoom comparisons, steps, match, in, has, case, let, and De Morgan combinations.
    for &zstop in &[-0.0, 0.0, SUBNORMAL, f64::MIN_POSITIVE, 4.0, 8.0, 12.0, 24.0, f64::MAX] {
        for &op in &ops {
            filter_jsons.push(json!([op, ["zoom"], zstop]));
            filter_jsons.push(json!(["!", [op, ["zoom"], zstop]]));
        }
    }
    filter_jsons.extend([
        json!(["has", "x"]),
        json!(["!", ["has", "x"]]),
        json!(["!has", "x"]),
        json!(["==", ["get", "x"], null]),
        json!(["!=", ["get", "x"], null]),
        json!(["==", ["get", "x"], false]),
        json!(["==", ["get", "x"], true]),
        json!(["==", ["get", "x"], "0"]),
        json!(["in", ["get", "x"], ["literal", [null, false, 0.0, 1.0, "0"]]]),
        json!(["!", ["in", ["get", "x"], ["literal", [null, false, 0.0, 1.0, "0"]]]]),
        json!(["in", "x", 0.0, 1.0, "0"]),
        json!(["!in", "x", 0.0, 1.0, "0"]),
        json!(["match", ["get", "x"], [0.0, 1.0], true, false]),
        json!(["match", ["get", "x"], [0.0, 1.0], false, true]),
        json!(["match", ["get", "x"], ["0", "road"], true, false]),
        json!(["step", ["zoom"], false, 0.0, ["<=", ["get", "x"], 0.0], 8.0, [">", ["get", "x"], 0.0], 12.0, true]),
        json!(["case", [">=", ["get", "x"], 0.0], ["<", ["zoom"], 8.0], ["==", ["get", "x"], null]]),
        json!([
            "let",
            "v",
            ["get", "x"],
            ["all", [">=", ["var", "v"], -f64::MIN_POSITIVE], ["<=", ["var", "v"], f64::MIN_POSITIVE]]
        ]),
        json!(["all", [">=", ["get", "x"], 0.0], ["<=", ["get", "x"], 0.0]]),
        json!(["all", [">", ["get", "x"], -SUBNORMAL], ["<", ["get", "x"], SUBNORMAL]]),
        json!(["any", ["==", ["get", "x"], 0.0], ["==", ["get", "x"], null], ["<", ["zoom"], 4.0]]),
        json!(["!", ["any", ["<", ["get", "x"], 0.0], [">", ["get", "x"], 8.0]]]),
    ]);

    let tag_values = edge_tag_values(&stops);
    let zooms = [
        f64::NAN,
        f64::NEG_INFINITY,
        -10.0,
        -0.0,
        0.0,
        SUBNORMAL,
        f64::MIN_POSITIVE.next_down(),
        f64::MIN_POSITIVE,
        f64::MIN_POSITIVE.next_up(),
        4.0_f64.next_down(),
        4.0,
        4.0_f64.next_up(),
        8.0_f64.next_down(),
        8.0,
        8.0_f64.next_up(),
        12.0_f64.next_down(),
        12.0,
        24.0_f64.next_down(),
        24.0,
        f64::INFINITY,
    ];
    let domain = 0.0..24.0;

    for raw in &filter_jsons {
        let filter = compile_filter(raw, None).unwrap_or_else(|e| panic!("compile {raw}: {e:?}"));
        let constraints = filter.filter_constraints(domain.clone());

        for val in &tag_values {
            let variants = make_feature_variants("x", val.as_ref());
            for feature in &variants {
                for &z in &zooms {
                    let ctx = EvalContext::at_zoom(z).with_feature(feature);
                    if filter.evaluate(&ctx).is_truthy() && (!z.is_finite() || domain.contains(&z)) {
                        assert!(
                            constraints.may_match(z, &feature.properties),
                            "FilterConstraints unsound (may_match=false): filter={raw}, x={val:?}, z={z:?}, constraints={constraints:?}"
                        );
                        if z.is_finite() {
                            assert!(
                                constraints.property_allows("x", val.as_ref()),
                                "FilterConstraints unsound (property_allows=false): filter={raw}, x={val:?}, z={z:?}, constraints={constraints:?}"
                            );
                            assert!(
                                constraints.zoom_ranges().iter().any(|r| r.contains(&z)),
                                "FilterConstraints unsound (zoom outside zoom_ranges): filter={raw}, z={z:?}, ranges={:?}",
                                constraints.zoom_ranges()
                            );
                            assert!(
                                !constraints.is_impossible(),
                                "FilterConstraints unsound (is_impossible=true): filter={raw}, x={val:?}, z={z:?}"
                            );
                        }
                    }
                }
            }
        }
    }
}

#[test]
fn step_and_interpolate_stop_boundary_equivalence() {
    let stops = [-1.0, 0.0, f64::MIN_POSITIVE, 1.0, 8.0];
    let expressions = [
        json!(["step", ["number", ["get", "x"], 0], 10, -1.0, 20, 0.0, 30, f64::MIN_POSITIVE, 40, 1.0, 50, 8.0, 60]),
        json!(["interpolate", ["linear"], ["number", ["get", "x"], 0], -1.0, 0, 0.0, 10, 1.0, 20, 8.0, 100]),
        json!(["interpolate", ["exponential", 2], ["zoom"], 0.0, 1, 8.0, 16, 12.0, 64]),
        json!(["step", ["zoom"], 1, 0.0, 2, f64::MIN_POSITIVE, 3, 8.0, 4]),
    ];

    let test_floats = edge_floats(&stops);
    for raw in &expressions {
        let compiled = compile_expression(raw, &json!({"type": "number"}), None).unwrap();
        let mut scan = compiled.scan();
        for &n in &test_floats {
            let mut props = Object::default();
            props.insert(Arc::from("x"), Value::Number(n));
            let feature = Feature::new(Properties::Object(Arc::new(props)));
            let ctx = EvalContext::at_zoom(n).with_feature(&feature);
            let direct = compiled.try_evaluate(&ctx);
            let scanned = scan.try_evaluate(&ctx);
            assert!(
                results_bit_equal(&direct, &scanned),
                "scan vs direct mismatch on {raw} at {n:?}: {direct:?} vs {scanned:?}"
            );
            #[cfg(feature = "internal-testing")]
            {
                let tree = compiled.evaluate_tree(&ctx);
                assert!(
                    results_bit_equal(&direct, &tree),
                    "VM vs tree mismatch on {raw} at {n:?}: {direct:?} vs {tree:?}"
                );
            }
        }
    }
}

fn f64_bit_eq(a: f64, b: f64) -> bool {
    // IEEE 754: NaN payloads can differ across operations, so treat any two NaNs as equal,
    // while keeping -0.0 and +0.0 distinct via `to_bits()`.
    (a.is_nan() && b.is_nan()) || a.to_bits() == b.to_bits()
}

fn color_bit_eq(a: &ml_style_vm::color::Color, b: &ml_style_vm::color::Color) -> bool {
    let ca = a.premultiplied_rgba();
    let cb = b.premultiplied_rgba();
    let ra = a.rgba();
    let rb = b.rgba();
    ca.iter().zip(cb.iter()).all(|(&x, &y)| f64_bit_eq(x, y))
        && ra.iter().zip(rb.iter()).all(|(&x, &y)| f64_bit_eq(x, y))
        && a.to_css_string() == b.to_css_string()
}

fn values_bit_equal(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Null, Value::Null) => true,
        (Value::Bool(x), Value::Bool(y)) => x == y,
        (Value::Number(x), Value::Number(y)) => f64_bit_eq(*x, *y),
        (Value::String(x), Value::String(y)) => x == y,
        (Value::Color(x), Value::Color(y)) => color_bit_eq(x, y),
        (Value::Collator(x), Value::Collator(y)) => format!("{x:?}") == format!("{y:?}"),
        (Value::Formatted(x), Value::Formatted(y)) => {
            x.sections.len() == y.sections.len()
                && x.sections.iter().zip(&y.sections).all(|(sa, sb)| {
                    sa.text == sb.text
                        && sa.image == sb.image
                        && match (sa.scale, sb.scale) {
                            (Some(p), Some(q)) => f64_bit_eq(p, q),
                            (None, None) => true,
                            _ => false,
                        }
                        && sa.font_stack == sb.font_stack
                        && match (&sa.text_color, &sb.text_color) {
                            (Some(p), Some(q)) => color_bit_eq(p, q),
                            (None, None) => true,
                            _ => false,
                        }
                        && sa.vertical_align == sb.vertical_align
                })
        }
        (Value::Padding(x), Value::Padding(y)) => x.iter().zip(y.iter()).all(|(&p, &q)| f64_bit_eq(p, q)),
        (Value::NumberArray(x), Value::NumberArray(y)) => {
            x.len() == y.len() && x.iter().zip(y.iter()).all(|(&p, &q)| f64_bit_eq(p, q))
        }
        (Value::ColorArray(x), Value::ColorArray(y)) => {
            x.len() == y.len() && x.iter().zip(y.iter()).all(|(p, q)| color_bit_eq(p, q))
        }
        (Value::VariableAnchorOffsetCollection(x), Value::VariableAnchorOffsetCollection(y))
        | (Value::Array(x), Value::Array(y)) => {
            x.len() == y.len() && x.iter().zip(y.iter()).all(|(p, q)| values_bit_equal(p, q))
        }
        (Value::ResolvedImage(x), Value::ResolvedImage(y)) => x == y,
        (Value::ProjectionDefinition(x), Value::ProjectionDefinition(y)) => {
            x.from == y.from && x.to == y.to && f64_bit_eq(x.transition, y.transition)
        }
        (Value::Object(x), Value::Object(y)) => {
            x.len() == y.len() && x.iter().all(|(k, v)| y.get(k).is_some_and(|w| values_bit_equal(v, w)))
        }
        _ => false,
    }
}

fn results_bit_equal(a: &Result<Value, RuntimeError>, b: &Result<Value, RuntimeError>) -> bool {
    match (a, b) {
        (Ok(x), Ok(y)) => values_bit_equal(x, y),
        (Err(x), Err(y)) => x.message == y.message && x.path == y.path,
        _ => false,
    }
}

const ALL_DEPS: [D; 16] = [
    D::FEATURE_PROPERTIES,
    D::FEATURE_ID,
    D::FEATURE_STATE,
    D::GEOMETRY_TYPE,
    D::GEOMETRY,
    D::ZOOM,
    D::GLOBAL_STATE,
    D::LINE_PROGRESS,
    D::HEATMAP_DENSITY,
    D::ELEVATION,
    D::ACCUMULATED,
    D::AVAILABLE_IMAGES,
    D::SUPPORTED_SCRIPT,
    D::PITCH,
    D::BEARING,
    D::DISTANCE_FROM_CAMERA,
];

struct NonInterferenceHarness {
    props_a: Arc<Object>,
    props_b: Arc<Object>,
    state_a: Arc<Object>,
    state_b: Arc<Object>,
    global_a: GlobalState,
    global_b: GlobalState,
    images_a: Vec<String>,
    images_b: Vec<String>,
}

impl NonInterferenceHarness {
    fn new() -> Self {
        let obj = |j: J| match Value::from_json(&j) {
            Value::Object(o) => o,
            _ => unreachable!(),
        };
        Self {
            props_a: obj(json!({"x": 1.5, "y": "road", "flag": true, "z": null, "extra": 10})),
            props_b: obj(json!({"x": -9.25, "y": "water", "flag": false, "other": 42})),
            state_a: obj(json!({"hover": true, "level": 2})),
            state_b: obj(json!({"hover": false, "level": 99, "extra": "yes"})),
            global_a: GlobalState::from_values(&json!({"theme": "light", "scale": 1.5, "enabled": true})).unwrap(),
            global_b: GlobalState::from_values(&json!({"theme": "dark", "scale": 4.0, "enabled": false})).unwrap(),
            images_a: vec!["pin".into(), "icon-a".into()],
            images_b: vec!["icon-b".into()],
        }
    }

    /// Evaluate `expr` where every bit in `perturbed` uses variant B and all other bits use variant A.
    fn eval_with_mask(&self, expr: &Expression, perturbed: D) -> Result<Value, RuntimeError> {
        let p = |bit: D| perturbed.contains(bit);

        let props = if p(D::FEATURE_PROPERTIES) { self.props_b.clone() } else { self.props_a.clone() };
        let mut feature = Feature::new(Properties::Object(props));
        feature.id = Some(if p(D::FEATURE_ID) { Value::from("feat-99") } else { Value::Number(10.0) });
        feature.geometry_type = Some(if p(D::GEOMETRY_TYPE) { GeometryType::Polygon } else { GeometryType::Point });
        let geom = if p(D::GEOMETRY) {
            vec![vec![[0.0, 0.0], [8192.0, 0.0], [8192.0, 8192.0], [0.0, 0.0]]]
        } else {
            vec![vec![[4096.0, 4096.0]]]
        };

        let globals = Globals::at_zoom(if p(D::ZOOM) { 15.75 } else { 4.25 })
            .with_pitch(if p(D::PITCH) { 55.0 } else { 10.0 })
            .with_bearing(if p(D::BEARING) { 135.0 } else { -20.0 })
            .with_distance_from_camera(if p(D::DISTANCE_FROM_CAMERA) { 2.5 } else { 0.5 })
            .with_global_state(if p(D::GLOBAL_STATE) { self.global_b.clone() } else { self.global_a.clone() });

        let script_fn: &(dyn Fn(&str) -> bool + Sync) = if p(D::SUPPORTED_SCRIPT) { &|_| false } else { &|_| true };
        let env = Environment::new(globals)
            .with_available_images(if p(D::AVAILABLE_IMAGES) { &self.images_b } else { &self.images_a })
            .with_supported_script(script_fn);

        let mut ctx = EvalContext::from(&env).with_feature(&feature);
        ctx.set_feature_state(Some(if p(D::FEATURE_STATE) { self.state_b.as_ref() } else { self.state_a.as_ref() }));
        let shape = Shape::new(
            &feature,
            if p(D::GEOMETRY) { CanonicalTileId { z: 5, x: 10, y: 12 } } else { CanonicalTileId { z: 3, x: 4, y: 2 } },
            geom,
        );
        ctx.line_progress = Some(if p(D::LINE_PROGRESS) { 0.875 } else { 0.25 });
        ctx.heatmap_density = Some(if p(D::HEATMAP_DENSITY) { 0.9 } else { 0.1 });
        ctx.elevation = Some(if p(D::ELEVATION) { 850.0 } else { 12.5 });
        ctx.accumulated = Some(if p(D::ACCUMULATED) { Value::Number(42.0) } else { Value::Number(3.0) });

        expr.try_evaluate_spatial(&ctx, &shape.row())
    }

    fn assert_non_interference(&self, expr: &Expression, label: &str) {
        let deps = expr.dependencies();
        let baseline = self.eval_with_mask(expr, D::default());

        // 1. Perturb every input bit NOT in `deps` simultaneously.
        let mut all_unreported = D::default();
        for bit in ALL_DEPS {
            if !deps.contains(bit) {
                all_unreported = all_unreported | bit;
            }
        }
        let simultaneous = self.eval_with_mask(expr, all_unreported);
        assert!(
            results_bit_equal(&baseline, &simultaneous),
            "Dependencies non-interference failed (simultaneous) on {label}: deps={deps:?}, baseline={baseline:?}, perturbed={simultaneous:?}"
        );

        // 2. Perturb each unreported input bit individually (prevents masking by cancellation).
        for bit in ALL_DEPS {
            if !deps.contains(bit) {
                let single = self.eval_with_mask(expr, bit);
                assert!(
                    results_bit_equal(&baseline, &single),
                    "Dependencies non-interference failed on bit {bit:?} for {label}: deps={deps:?}, baseline={baseline:?}, perturbed={single:?}"
                );
            }
        }

        // 3. PropertyKeys non-interference: if known keys are reported, mutating unlisted keys
        //    cannot alter evaluation output.
        if let PropertyKeys::Known(keys) = expr.property_keys() {
            let mut stripped = Object::default();
            for (k, v) in self.props_a.iter() {
                if keys.contains(k.as_ref()) {
                    stripped.insert(k.clone(), v.clone());
                }
            }
            stripped.insert(Arc::from("__unlisted_sentinel__"), Value::Number(999.0));
            let feat_full =
                Feature::new(Properties::Object(self.props_a.clone())).with_geometry_type(GeometryType::Point);
            let feat_stripped =
                Feature::new(Properties::Object(Arc::new(stripped))).with_geometry_type(GeometryType::Point);
            let ctx_a = EvalContext::at_zoom(4.25).with_feature(&feat_full);
            let ctx_b = EvalContext::at_zoom(4.25).with_feature(&feat_stripped);
            assert!(
                {
                    let shape = Shape {
                        kind: Some(GeometryType::Point),
                        tile: CanonicalTileId { z: 0, x: 0, y: 0 },
                        paths: vec![vec![[4096., 4096.]]],
                    };
                    results_bit_equal(
                        &expr.try_evaluate_spatial(&ctx_a, &shape.row()),
                        &expr.try_evaluate_spatial(&ctx_b, &shape.row()),
                    )
                },
                "PropertyKeys non-interference failed on {label}: keys={keys:?}"
            );
        }

        // 4. Feature-state key non-interference: if known keys are reported, mutating unlisted
        //    feature-state keys cannot alter evaluation output.
        if let PropertyKeys::Known(keys) = expr.feature_state_keys() {
            let mut stripped = Object::default();
            for (k, v) in self.state_a.iter() {
                if keys.contains(k.as_ref()) {
                    stripped.insert(k.clone(), v.clone());
                }
            }
            stripped.insert(Arc::from("__unlisted_state_sentinel__"), Value::Number(999.0));
            let feature =
                Feature::new(Properties::Object(self.props_a.clone())).with_geometry_type(GeometryType::Point);
            let mut ctx_a = EvalContext::at_zoom(4.25).with_feature(&feature);
            ctx_a.set_feature_state(Some(self.state_a.as_ref()));
            let mut ctx_b = EvalContext::at_zoom(4.25).with_feature(&feature);
            ctx_b.set_feature_state(Some(&stripped));
            assert!(
                {
                    let shape = Shape {
                        kind: Some(GeometryType::Point),
                        tile: CanonicalTileId { z: 0, x: 0, y: 0 },
                        paths: vec![vec![[4096., 4096.]]],
                    };
                    results_bit_equal(
                        &expr.try_evaluate_spatial(&ctx_a, &shape.row()),
                        &expr.try_evaluate_spatial(&ctx_b, &shape.row()),
                    )
                },
                "feature_state_keys non-interference failed on {label}: keys={keys:?}"
            );
        }
    }
}

#[test]
fn dependencies_non_interference_across_all_upstream_fixtures() {
    let harness = NonInterferenceHarness::new();
    let fixtures: J = serde_json::from_str(include_str!("expressions.json")).unwrap();
    let mut checked = 0usize;
    for (id, fixture) in fixtures.as_object().unwrap() {
        let expression = &fixture["expression"];
        let state = fixture.get("globalState").map(GlobalState::from_values).transpose().unwrap();
        let compiled = if fixture["propertySpec"]["type"] == "filter" {
            ml_style_vm::compile_filter_expression(expression, state.as_ref())
        } else {
            let mut spec = fixture["propertySpec"].as_object().cloned().unwrap_or_default();
            spec.entry("property-type").or_insert(json!("data-driven"));
            spec.entry("expression").or_insert(json!({"interpolated": true, "parameters": ["zoom", "feature"]}));
            ml_style_vm::compile_property_expression(expression, &J::Object(spec), state.as_ref())
        };
        let Ok(expr) = compiled else { continue };
        harness.assert_non_interference(&expr, id);
        checked += 1;
    }
    assert!(checked > 400, "expected >400 compiled fixtures, got {checked}");
}

#[cfg(not(target_arch = "wasm32"))]
mod proptest_non_interference {
    use super::*;
    use proptest::prelude::*;

    fn leaf_expr() -> impl Strategy<Value = J> {
        let poly = json!({"type": "Polygon", "coordinates": [[[0, 0], [1, 0], [1, 1], [0, 0]]]});
        prop_oneof![
            Just(json!(1.0)),
            Just(json!("road")),
            Just(json!(true)),
            Just(json!(null)),
            Just(json!(["get", "x"])),
            Just(json!(["get", "y"])),
            Just(json!(["has", "x"])),
            Just(json!(["has", "missing"])),
            Just(json!(["properties"])),
            Just(json!(["id"])),
            Just(json!(["feature-state", "hover"])),
            Just(json!(["feature-state", "level"])),
            Just(json!(["geometry-type"])),
            Just(json!(["within", poly.clone()])),
            Just(json!(["distance", poly])),
            Just(json!(["zoom"])),
            Just(json!(["global-state", "theme"])),
            Just(json!(["global-state", "scale"])),
            Just(json!(["line-progress"])),
            Just(json!(["heatmap-density"])),
            Just(json!(["elevation"])),
            Just(json!(["accumulated"])),
            Just(json!(["image", "pin"])),
            Just(json!(["is-supported-script", "abc"])),
            Just(json!(["pitch"])),
            Just(json!(["bearing"])),
            Just(json!(["distance-from-camera"])),
        ]
    }

    fn arb_expr() -> impl Strategy<Value = J> {
        leaf_expr().prop_recursive(4, 32, 4, |inner| {
            prop_oneof![
                (inner.clone(), inner.clone()).prop_map(|(a, b)| json!(["==", a, b])),
                (inner.clone(), inner.clone()).prop_map(|(a, b)| json!(["coalesce", a, b, 0])),
                (inner.clone(), inner.clone()).prop_map(|(a, b)| json!([
                    "+",
                    ["to-number", a, 0],
                    ["to-number", b, 1]
                ])),
                (inner.clone(), inner.clone()).prop_map(|(a, b)| json!([
                    "concat",
                    ["to-string", a],
                    "|",
                    ["to-string", b]
                ])),
                (inner.clone(), inner.clone(), inner.clone()).prop_map(|(c, a, b)| json!([
                    "case",
                    ["to-boolean", c],
                    a,
                    b
                ])),
                (inner.clone(), inner.clone()).prop_map(|(a, b)| json!(["all", ["to-boolean", a], ["to-boolean", b]])),
                (inner.clone(), inner.clone()).prop_map(|(a, b)| json!(["any", ["to-boolean", a], ["to-boolean", b]])),
                inner.clone().prop_map(|a| json!(["!", ["to-boolean", a]])),
                (inner.clone(), inner.clone()).prop_map(|(v, body)| json!([
                    "let",
                    "tmp",
                    v,
                    ["coalesce", ["var", "tmp"], body]
                ])),
                (inner.clone(), inner.clone(), inner.clone()).prop_map(|(input, a, b)| {
                    json!(["match", ["to-string", input], ["road", "light", "true"], a, b])
                }),
                (inner.clone(), inner.clone(), inner.clone())
                    .prop_map(|(input, a, b)| { json!(["step", ["to-number", input, 0], a, 5.0, b]) }),
                inner.clone().prop_map(|a| json!(["format", ["to-string", a], {}])),
                inner.clone().prop_map(|a| json!(["to-color", a, "red"])),
                inner.prop_map(|a| json!(["interpolate", ["linear"], ["to-number", a, 0], 0, 1, 10, 20])),
            ]
        })
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(256))]

        #[test]
        fn generated_expressions_satisfy_dependencies_non_interference(raw in arb_expr()) {
            let harness = NonInterferenceHarness::new();
            let Ok(expr) = compile_expression(&raw, &J::Null, None) else { return Ok(()) };
            harness.assert_non_interference(&expr, &raw.to_string());
        }
    }
}

#[path = "support/spatial.rs"]
mod spatial;
use spatial::Shape;
