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
    plan::{FilterBatch, FilterPlan, FilterSet},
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
fn check_analysis(e: &Expression, features: &[Feature], filter: bool) {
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
            let matched: Vec<&Feature> = features
                .iter()
                .zip(&results)
                .filter(|(_, r)| r[zi] == Outcome::Boolean(true))
                .map(|(f, _)| f)
                .collect();
            if matched.is_empty() {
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
}

fn check_filter(input: &Json, features: &[Feature]) {
    let Ok(filter) = timed("compiling a filter", || compile_filter(input, None)) else { return };
    let filter = Arc::new(filter);
    check_analysis(&filter, features, true);
    let fixed = [json!(["has", "x"]), json!(["==", ["get", "class"], "road"]), json!(["<", ["zoom"], 8])];
    let mut filters = vec![filter.clone()];
    filters.extend(fixed.iter().map(|f| Arc::new(compile_filter(f, None).unwrap())));
    let refs: Vec<&_> = filters.iter().map(Arc::as_ref).collect();
    let batches = FilterBatch::compile(&refs);
    let plan = FilterPlan::new(&filters);
    for z in ZOOMS {
        let mut ctx = EvalContext::at_zoom(z);
        let mut scan = plan.scan(&ml_style_vm::Environment::at_zoom(z));
        let mut expression = filter.scan();
        let mut many = vec![true; features.len() * filters.len()];
        timed("evaluate_many", || plan.evaluate_many(&ctx, features, &mut many));
        let mut scanned = vec![false; many.len()];
        scan.evaluate_many(features, &mut scanned);
        assert_eq!(scanned, many, "scan.evaluate_many z={z}");
        for (feature, row) in features.iter().zip(many.chunks_exact(filters.len())) {
            ctx.set_feature(feature);
            let expected: Vec<bool> =
                filters.iter().map(|f| matches!(f.evaluate_tree(&ctx), Ok(Value::Bool(true)))).collect();
            let public = matches!(timed("evaluating a filter", || filter.evaluate(&ctx)), Value::Bool(true));
            assert_eq!(public, expected[0], "evaluate z={z} {feature:?}");
            assert_eq!(row, &expected[..], "evaluate_many z={z} {feature:?}");
            let mut single = vec![false; filters.len()];
            plan.evaluate(&ctx, &mut single);
            assert_eq!(single, expected, "plan.evaluate z={z} {feature:?}");
            let mut local = vec![true; filters.len()];
            scan.evaluate(feature, &mut local);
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
                    let want: Vec<_> =
                        expected[range.clone()].iter().enumerate().filter_map(|(i, &b)| b.then_some(i)).collect();
                    assert_eq!(indices.collect::<Vec<_>>(), want, "matching_indices z={z}");
                    assert_eq!(result.may_match(&all), !want.is_empty(), "may_match z={z}");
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
    let as_number = json!(["number", input, 1]);
    let as_color = json!(["to-color", input, "red"]);
    let mut colored = paint(&as_number);
    colored["line-color"] = as_color;
    json!({"version": 8, "sources": {"s": {"type": "vector"}}, "layers": [
        {"id": "a", "type": "line", "source": "s", "source-layer": "l", "paint": paint(input)},
        {"id": "b", "type": "line", "source": "s", "source-layer": "l", "paint": colored},
    ]})
}

fn check_line(doc: &Style, optimized: &Style, features: &[Feature]) {
    assert_eq!(optimized.layers().len(), doc.layers().len());
    let mut checked = Vec::new();
    for (i, layer) in doc.layers().iter().enumerate() {
        use ml_style_vm::style::Paint::*;
        let original = PAINT.map(|key| layer.paint(key));
        let rewritten = PAINT.map(|key| optimized.layers()[i].paint(key));
        // The style compiler can share one expression across several properties.
        for e in original.iter().filter_map(|p| p.as_expression()) {
            if !checked.iter().any(|&other| std::ptr::eq(e, other)) {
                check_analysis(e, features, false);
                checked.push(e);
            }
        }
        let plan = layer.try_property_plan([LineOpacity, LineWidth, LineGapWidth, LineOffset, LineBlur, LineColor]).ok();
        for z in ZOOMS {
            let mut scan = plan.as_ref().map(|p| p.scan(&ml_style_vm::Environment::at_zoom(z)));
            for feature in features {
                let ctx = EvalContext::at_zoom(z).with_feature(feature);
                let row = scan.as_mut().map(|s| s.evaluate(feature));
                if let Some(values) = row {
                    assert_eq!(values.len(), PAINT.len());
                }
                for (j, key) in PAINT.iter().enumerate() {
                    let want = bits(&original[j].evaluate(&ctx));
                    if let Some(values) = row {
                        assert_eq!(bits(&values[j]), want, "scan layer {i} {key} z={z} {feature:?}");
                    }
                    assert_eq!(bits(&rewritten[j].evaluate(&ctx)), want, "optimized layer {i} {key} z={z} {feature:?}");
                }
            }
        }
    }
}

fn check_optimizer(mut optimized: Json, original: &Style, features: &[Feature]) {
    timed("optimizing", || optimize(&mut optimized));
    let mut again = optimized.clone();
    optimize(&mut again);
    assert_eq!(again, optimized, "optimize is not idempotent");
    let doc = timed("compiling an optimized style", || Style::parse_lenient(optimized));
    check_line(original, &doc, features);
}

fn check_properties(input: &Json) {
    for spec in [
        json!({"type": "number", "property-type": "data-driven", "expression": {"interpolated": true, "parameters": ["zoom", "feature"]}}),
        json!({"type": "color", "property-type": "data-driven", "expression": {"interpolated": true, "parameters": ["zoom", "feature"]}}),
        json!({"type": "formatted", "property-type": "data-driven", "tokens": true, "expression": {"interpolated": false, "parameters": ["zoom", "feature"]}}),
        json!({"type": "array", "value": "number", "property-type": "data-constant", "expression": {"interpolated": false, "parameters": ["zoom"]}}),
    ] {
        let _ = timed("compiling a property", || compile_property_expression(input, &spec, None));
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
    let style = line_style(&input);
    let doc = timed("compiling a style", || Style::parse_lenient(style.clone()));
    check_optimizer(style, &doc, &FEATURES);
    0
}
