#![no_main]
//! Differential fuzzing of the paths that evaluate many features or rewrite styles.
//! The tree evaluator is the reference. Each JSON input is used as a filter, as
//! line paint values and as a property expression.

#[cfg(not(fuzz_raw))]
mod mutator;

use ml_style_vm::{
    EvalContext, Expression, Feature, GeometryType, Properties, TagTable, Value,
    analysis::Dependencies,
    analysis::PropertyKeys,
    color::Color,
    compile_filter, compile_property_expression,
    plan::{FilterBatch, FilterPlan, FilterSet, ScanError},
    spatial::{DistanceTarget, SpatialError, SpatialEvaluator, SpatialRow, WithinTarget},
    style::{Style, optimize},
};
use serde_json::{Value as Json, json};
use std::sync::{Arc, LazyLock};
use std::time::{Duration, Instant};

const SLOW: Duration = Duration::from_secs(1);
const ZOOMS: [f64; 5] = [0., 2., 7.999999999999999, 8., 14.5];

static PROPS: LazyLock<Json> =
    LazyLock::new(|| json!({"x": 2, "y": -0.0, "class": "road", "name": "ab", "v": "1", "b": true, "n": null}));
static FEATURES: LazyLock<Vec<Feature>> = LazyLock::new(features);

// Every property set appears as an object and as tags. A second table holds the
// same values in a different order, so equal indices mean different values.
fn features() -> Vec<Feature> {
    let Value::Object(object) = Value::from_json(&PROPS) else { unreachable!() };
    let entries: Vec<(&String, &Json)> = PROPS.as_object().unwrap().iter().collect();
    let table = |rotate: usize| {
        let mut values: Vec<Value> = entries.iter().map(|(_, v)| Value::from_json(v)).collect();
        values.rotate_left(rotate);
        let n = values.len() as u32;
        let tags = (0..n).flat_map(|k| [k, (k + n - rotate as u32) % n]).collect();
        Arc::new(TagTable::new(entries.iter().map(|(k, _)| Arc::from(k.as_str())).collect(), values, tags))
    };
    let tables = [table(0), table(3)];
    let mut out = Vec::new();
    for ty in [GeometryType::Point, GeometryType::LineString, GeometryType::Polygon] {
        out.push(Feature::new(Properties::Object(object.clone())).with_geometry_type(ty));
        for t in &tables {
            let end = entries.len() as u32 * 2;
            out.push(Feature::new(Properties::tags(t.clone(), 0..end)).with_geometry_type(ty));
            // Only the first two keys, then no properties at all.
            out.push(Feature::new(Properties::tags(t.clone(), 0..4)).with_geometry_type(ty));
            out.push(Feature::new(Properties::tags(t.clone(), 0..0)).with_geometry_type(ty));
        }
    }
    out
}

fn timed<T>(what: &str, f: impl FnOnce() -> T) -> T {
    let start = Instant::now();
    let r = f();
    assert!(start.elapsed() < SLOW, "{what} took {:?}", start.elapsed());
    r
}

#[derive(Debug, PartialEq)]
enum Outcome {
    Null,
    Boolean(bool),
    Number(u64),
    Color([u64; 4]),
    Other(String),
    Error,
}

// Keep signed zero and NaN payloads distinct without formatting every numeric paint value.
fn bits(v: &Value) -> Outcome {
    match v {
        Value::Null => Outcome::Null,
        Value::Bool(b) => Outcome::Boolean(*b),
        Value::Number(n) => Outcome::Number(n.to_bits()),
        Value::Color(c) => {
            // Transparent and out-of-gamut colors may retain additional channels.
            let [r, g, b, a] = c.premultiplied_rgba();
            if a != 0. && **c == Color::premultiplied(r, g, b, a) {
                return Outcome::Color([r, g, b, a].map(f64::to_bits));
            }
            Outcome::Other(format!("{v:?}"))
        }
        _ => Outcome::Other(format!("{v:?}")),
    }
}

fn outcome(e: &Expression, feature: &Feature, z: f64) -> Outcome {
    let ctx = EvalContext::at_zoom(z).with_feature(feature);
    match e.evaluate_tree(&ctx) {
        Ok(v) => bits(&v),
        Err(_) => Outcome::Error,
    }
}

// Features are built in blocks of the same length per geometry type, with the
// same properties at the same position in each block.
const PER_GEOMETRY: usize = 7;

// The static analyses must agree with what evaluation actually observes.
fn check_analysis(e: &Expression, features: &[Feature], filter: bool) -> Vec<[Outcome; ZOOMS.len()]> {
    let results: Vec<_> = features.iter().map(|f| ZOOMS.map(|z| outcome(e, f, z))).collect();
    let deps = e.dependencies();
    for (zi, z) in ZOOMS.iter().enumerate() {
        let column: Vec<&Outcome> = results.iter().map(|r| &r[zi]).collect();
        if e.is_feature_constant() {
            assert!(column.iter().all(|r| *r == column[0]), "feature-constant varies at z={z}: {column:?}");
        }
        if !deps.intersects(Dependencies::FEATURE_PROPERTIES) {
            for block in column.chunks(PER_GEOMETRY) {
                assert!(block.iter().all(|r| *r == block[0]), "reads no properties but varies at z={z}: {block:?}");
            }
        }
        if !deps.intersects(Dependencies::GEOMETRY_TYPE) && !deps.intersects(Dependencies::GEOMETRY) {
            for i in 0..PER_GEOMETRY {
                let mut same = column.iter().skip(i).step_by(PER_GEOMETRY);
                assert!(same.all(|r| *r == column[i]), "reads no geometry type but varies at z={z}: {column:?}");
            }
        }
    }
    if e.is_zoom_constant() || !deps.intersects(Dependencies::ZOOM) {
        for (f, r) in features.iter().zip(&results) {
            assert!(r.iter().all(|x| *x == r[0]), "zoom-constant varies: {r:?} {f:?}");
        }
    }
    if let PropertyKeys::Known(keys) = e.property_keys() {
        let kept: serde_json::Map<String, Json> = PROPS
            .as_object()
            .unwrap()
            .iter()
            .filter(|(k, _)| keys.contains(*k))
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        let Value::Object(kept) = Value::from_json(&Json::Object(kept)) else { unreachable!() };
        for (f, r) in features.iter().zip(&results).step_by(PER_GEOMETRY) {
            let reduced = {
                let mut input = Feature::new(Properties::Object(kept.clone()));
                input.geometry_type = f.geometry_type;
                input
            };
            let got = ZOOMS.map(|z| outcome(e, &reduced, z));
            assert_eq!(&got, r, "unlisted properties change the result; keys={keys:?}");
        }
    }
    if filter {
        let constraints = e.filter_constraints(0.0..24.0);
        for (zi, &z) in ZOOMS.iter().enumerate() {
            let mut matched = features
                .iter()
                .zip(&results)
                .filter(|(_, r)| r[zi] == Outcome::Boolean(true))
                .map(|(f, _)| f)
                .peekable();
            if matched.peek().is_none() {
                continue;
            }
            assert!(
                constraints.zoom_ranges().iter().any(|r| r.contains(&z)),
                "matched at z={z} outside {:?}",
                constraints.zoom_ranges()
            );
            for f in matched {
                for key in PROPS.as_object().unwrap().keys().map(String::as_str).chain(["absent"]) {
                    let Some(allowed) = constraints.property_values(key) else { continue };
                    let actual = f.properties.get(key).map(|v| v.to_value()).unwrap_or(Value::Null);
                    assert!(
                        allowed.iter().any(|v| v.strict_eq(&actual)),
                        "{key}={actual:?} matched outside {allowed:?}"
                    );
                }
            }
        }
    }
    results
}

// The reference tree has no provider. Reproduce its runtime failure only
// when a spatial operator is reached so guards and defaults still get tested.
struct Unavailable;
impl SpatialEvaluator for Unavailable {
    fn within(&self, _: usize, _: &WithinTarget) -> Result<bool, SpatialError> {
        Err(SpatialError::PreparationFailed)
    }
    fn distance(&self, _: usize, _: &DistanceTarget) -> Result<f64, SpatialError> {
        Err(SpatialError::PreparationFailed)
    }
}

fn check_filter(input: &Json, features: &[Feature]) {
    const FILTERS: usize = 4;
    let Ok(filter) = timed("compiling a filter", || compile_filter(input, None)) else { return };
    let reference = check_analysis(&filter, features, true);
    static FIXED: LazyLock<[Json; 3]> =
        LazyLock::new(|| [json!(["has", "x"]), json!(["==", ["get", "class"], "road"]), json!(["<", ["zoom"], 8])]);
    let [has, class, zoom] = FIXED.each_ref().map(|f| Arc::new(compile_filter(f, None).unwrap()));
    let filters: [_; FILTERS] = [Arc::new(filter), has, class, zoom];
    let filter = &filters[0];
    let batches = FilterBatch::compile(&filters.each_ref().map(Arc::as_ref));
    let plan = FilterPlan::new(&filters);
    let mut many = vec![true; features.len() * filters.len()];
    let mut scanned = vec![false; many.len()];
    for (zi, z) in ZOOMS.into_iter().enumerate() {
        let mut ctx = EvalContext::at_zoom(z);
        let mut scan = plan.scan(&ml_style_vm::Environment::at_zoom(z));
        let mut expression = filter.scan();
        // Start with opposite values so missing writes show up even on reused buffers.
        many.fill(true);
        scanned.fill(false);
        let empty = ml_style_vm::Object::default();
        let planned = timed("evaluate_many", || plan.evaluate_many(&ctx, features, &mut many));
        let spatial = filter.dependencies().contains(Dependencies::GEOMETRY);
        let result = scan.evaluate_many(features, &mut scanned);
        let stateful = filter.dependencies().contains(Dependencies::FEATURE_STATE);
        if stateful || spatial {
            let error = if stateful { ScanError::FeatureStateRequired } else { ScanError::MissingEvaluator };
            assert_eq!(planned, Err(error));
            assert_eq!(result, Err(error));
            assert!(many.iter().all(|&x| x) && scanned.iter().all(|&x| !x));
        } else {
            planned.unwrap();
            result.unwrap();
            assert_eq!(scanned, many, "scan.evaluate_many z={z}");
        }
        for (fi, (feature, row)) in features.iter().zip(many.chunks_exact(filters.len())).enumerate() {
            ctx.set_feature(feature);
            let mut expected = [false; FILTERS];
            expected[0] = reference[fi][zi] == Outcome::Boolean(true);
            for (slot, f) in expected[1..].iter_mut().zip(&filters[1..]) {
                *slot = matches!(f.evaluate_tree(&ctx), Ok(Value::Bool(true)));
            }
            let public = matches!(timed("evaluating a filter", || filter.evaluate(&ctx)), Value::Bool(true));
            assert_eq!(public, expected[0], "evaluate z={z} {feature:?}");

            let mut single = [false; FILTERS];
            let planned = plan.evaluate(&ctx, &mut single);
            let mut local = [true; FILTERS];
            let result = scan.evaluate(feature, &mut local);
            if spatial {
                assert_eq!(planned, Err(ScanError::MissingEvaluator));
                assert_eq!(result, Err(ScanError::MissingEvaluator));
                let row = SpatialRow::new(fi, &Unavailable);
                ctx.set_feature_state(&empty);
                plan.evaluate_spatial(&ctx, &row, &mut single).unwrap();
                scan.evaluate_spatial(feature, Some(&empty), &row, &mut local).unwrap();
            } else {
                planned.unwrap();
                result.unwrap();
                if !stateful {
                    assert_eq!(row, &expected[..], "evaluate_many z={z} {feature:?}");
                }
            }
            assert_eq!(single, expected, "plan.evaluate z={z} {feature:?}");
            assert_eq!(local, expected, "plan scan z={z} {feature:?}");
            assert_eq!(matches!(expression.evaluate(&ctx), Value::Bool(true)), expected[0]);
            for (range, batch) in &batches {
                let result = batch.evaluate(z, feature.geometry_type.unwrap(), &feature.properties);
                let mut all = FilterSet::default();
                for (i, slot) in range.clone().zip(batch.slots()) {
                    all.insert(slot);
                    if let Some(b) = result.get(slot) {
                        assert_eq!(b, expected[i], "batch slot {i} z={z} {feature:?}");
                    }
                }
                if let Some(indices) = result.matching_indices() {
                    let want = &expected[range.clone()];
                    let matches = want.iter().enumerate().filter_map(|(i, &b)| b.then_some(i));
                    assert!(indices.eq(matches), "matching_indices z={z} expected {want:?}");
                    assert_eq!(result.may_match(&all), want.contains(&true), "may_match z={z}");
                } else {
                    assert!(result.may_match(&all), "may_match without indices z={z}");
                }
            }
        }
    }
}

const PAINT: [&str; 6] = ["line-opacity", "line-width", "line-gap-width", "line-offset", "line-blur", "line-color"];

fn line_style(input: &Json) -> Json {
    // Use the input for every line paint property, and as a wrapped number and color.
    let paint = |value: &Json| {
        let mut p = serde_json::Map::new();
        for key in PAINT {
            p.insert(key.into(), value.clone());
        }
        Json::Object(p)
    };
    static TEMPLATE: LazyLock<Json> = LazyLock::new(|| {
        json!({
            "version": 8, "sources": {"s": {"type": "vector"}}, "layers": [
                {"id": "a", "type": "line", "source": "s", "source-layer": "l"},
                {"id": "b", "type": "line", "source": "s", "source-layer": "l"},
            ]
        })
    });
    // Move both paint maps into the document without serializing their subtrees again.
    let mut style = TEMPLATE.clone();
    style["layers"][0]["paint"] = paint(input);
    let mut colored = paint(&json!(["number", input, 1]));
    colored["line-color"] = json!(["to-color", input, "red"]);
    style["layers"][1]["paint"] = colored;
    style
}

fn check_line(doc: &Style, optimized: Option<&Style>, features: &[Feature]) {
    if let Some(other) = optimized {
        assert_eq!(other.layers().len(), doc.layers().len());
    }
    for (i, layer) in doc.layers().iter().enumerate() {
        use ml_style_vm::style::Paint::*;
        let original = PAINT.map(|key| layer.paint(key));
        let rewritten = optimized.map(|other| PAINT.map(|key| other.layers()[i].paint(key)));
        // Reuse a scalar result only when both properties point to the very
        // same expression (including its default). Check every output slot.
        let sources: [usize; PAINT.len()] = std::array::from_fn(|j| {
            let Some(expr) = original[j].as_expression() else { return j };
            if let Some(first) =
                original[..j].iter().position(|p| p.as_expression().is_some_and(|e| std::ptr::eq(e, expr)))
            {
                return first;
            }
            check_analysis(expr, features, false);
            j
        });
        let mut expected = [const { Outcome::Null }; PAINT.len()];
        let plan =
            layer.try_property_plan([LineOpacity, LineWidth, LineGapWidth, LineOffset, LineBlur, LineColor]).ok();
        let spatial = plan.as_ref().is_some_and(|p| p.dependencies().contains(Dependencies::GEOMETRY));
        for z in ZOOMS {
            let mut scan = plan.as_ref().map(|p| p.scan(&ml_style_vm::Environment::at_zoom(z)));
            let empty = ml_style_vm::Object::default();
            for (index, feature) in features.iter().enumerate() {
                let ctx = EvalContext::at_zoom(z).with_feature(feature);
                let row = scan.as_mut().map(|s| {
                    if spatial {
                        assert!(matches!(s.evaluate(feature), Err(ScanError::MissingEvaluator)));
                        s.evaluate_spatial(feature, Some(&empty), &SpatialRow::new(index, &Unavailable)).unwrap()
                    } else {
                        s.evaluate(feature).unwrap()
                    }
                });
                if let Some(values) = row {
                    assert_eq!(values.len(), PAINT.len());
                }
                for (j, key) in PAINT.iter().enumerate() {
                    if sources[j] == j {
                        expected[j] = bits(&original[j].evaluate(&ctx));
                    }
                    let want = &expected[sources[j]];
                    if let Some(values) = row {
                        assert_eq!(&bits(&values[j]), want, "scan layer {i} {key} z={z} {feature:?}");
                    }
                    if let Some(props) = &rewritten {
                        assert_eq!(
                            &bits(&props[j].evaluate(&ctx)),
                            want,
                            "optimized layer {i} {key} z={z} {feature:?}"
                        );
                    }
                }
            }
        }
    }
}

fn check_style(style: Json, features: &[Feature]) {
    let mut optimized = style.clone();
    timed("optimizing", || optimize(&mut optimized));
    // Compare the actual output, including signed zero and object key order.
    // A no-op still exercises idempotence, analysis and every property scan.
    let once = serde_json::to_vec(&optimized).unwrap();
    let changed = once != serde_json::to_vec(&style).unwrap();
    let original = timed("compiling a style", || Style::parse_lenient(style));
    let rewritten = changed.then(|| timed("compiling an optimized style", || Style::parse_lenient(optimized.clone())));
    optimize(&mut optimized);
    assert!(once == serde_json::to_vec(&optimized).unwrap(), "optimize is not idempotent");
    check_line(&original, rewritten.as_ref(), features);
}

fn check_properties(input: &Json) {
    static SPECS: LazyLock<[Json; 4]> = LazyLock::new(|| {
        [
            json!({"type": "number", "property-type": "data-driven", "expression": {"interpolated": true, "parameters": ["zoom", "feature"]}}),
            json!({"type": "color", "property-type": "data-driven", "expression": {"interpolated": true, "parameters": ["zoom", "feature"]}}),
            json!({"type": "formatted", "property-type": "data-driven", "tokens": true, "expression": {"interpolated": false, "parameters": ["zoom", "feature"]}}),
            json!({"type": "array", "value": "number", "property-type": "data-constant", "expression": {"interpolated": false, "parameters": ["zoom"]}}),
        ]
    });
    for spec in SPECS.iter() {
        let _ = timed("compiling a property", || compile_property_expression(input, spec, None));
    }
}

/// # Safety
/// libFuzzer supplies a readable buffer of `size` bytes for this call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn LLVMFuzzerTestOneInput(data: *const u8, size: usize) -> i32 {
    if size == 0 {
        return -1;
    }
    let bytes = unsafe { std::slice::from_raw_parts(data, size) };
    let Ok(input) = serde_json::from_slice::<Json>(bytes) else { return -1 };
    check_properties(&input);
    check_filter(&input, &FEATURES);
    check_style(line_style(&input), &FEATURES);
    0
}
