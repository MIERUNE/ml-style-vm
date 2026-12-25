//! MapLibre Style Spec expression conformance tests.
use ml_style_vm::GeometryType;
use ml_style_vm::{self as ex, compile_property_expression};
use serde_json::{Value, json};

const ROOT_KEY: &str = "layers[0].paint.some-property";
/// Use the filter compiler for fixtures declaring a filter result.
const FILTER_ROOT_KEY: &str = "layers[0].filter";
const DECIMAL_SIGNIFICANT_FIGURES: i32 = 6;

#[test]
fn upstream_expressions() {
    check_expressions(|id, expected, actual| eprintln!("{id} expected {expected}, got {actual}"));
}

// Integration tests link the library without cfg(test), so disabling std
// exercises the same floating-point backend as a no_std consumer.
#[cfg(not(feature = "std"))]
#[test]
fn zoom_math_matches_libm() {
    for (op, reference) in [("sin", libm::sin as fn(f64) -> f64), ("cos", libm::cos), ("ln", libm::log)] {
        let expr = ex::compile_expression(&json!([op, ["zoom"]]), &json!({"type":"number"}), None).unwrap();
        for zoom in [0.125, 0.247, 1.0, 3.25, 7.75, 12.5, 16.3, 22.0] {
            let actual = expr.try_evaluate(&ex::EvalContext::at_zoom(zoom)).unwrap().as_f64().unwrap();
            assert_eq!(actual.to_bits(), reference(zoom).to_bits(), "{op}({zoom})");
        }
    }
}

// Include the Wasm-specific numeric sort and mixed string labels.
#[cfg(target_arch = "wasm32")]
#[path = "match_labels.rs"]
mod match_labels;

// Node calls this export on the same test binary. Report the failing fixture
// before a Rust assertion traps, since wasm32-unknown-unknown has no stderr.
#[cfg(target_arch = "wasm32")]
#[unsafe(no_mangle)]
pub extern "C" fn run_expressions() -> usize {
    #[link(wasm_import_module = "env")]
    unsafe extern "C" {
        fn mismatch(ptr: *const u8, len: usize);
    }
    match_labels::match_reports_the_first_invalid_branch();
    match_labels::interleaved_match_labels_keep_their_original_arms();
    match_labels::match_preserves_arm_mapping_after_sorting();
    match_labels::match_sorts_large_groups_and_reports_the_earliest_duplicate();
    check_expressions(|id, _, _| {
        // SAFETY: the host reads this UTF-8 slice synchronously and never retains it.
        unsafe { mismatch(id.as_ptr(), id.len()) }
    })
}

/// Compare both Wasm builds through the public API, including hue wrap,
/// missing hue, transparent stops and the OKLab conversion through OKLCH.
#[cfg(target_arch = "wasm32")]
#[unsafe(no_mangle)]
pub extern "C" fn run_color_samples() {
    use ml_style_vm::color::{Color, ColorSpace};
    #[link(wasm_import_module = "env")]
    unsafe extern "C" {
        safe fn color_sample(r: f64, g: f64, b: f64, a: f64);
    }
    for space in [ColorSpace::Hcl, ColorSpace::Oklch, ColorSpace::Oklab, ColorSpace::Lab] {
        for (from, to) in [
            ("#f00", "#0f0"),
            ("#0f0", "#00f"),
            ("#00f", "#f00"),
            ("#eee", "#fe427880"),
            ("#f000", "#52bb8a"),
            ("#000", "#fff"),
            ("#010203", "#101112"),
            ("oklch(65% 0.4 270)", "oklch(70% 0.4 30)"),
        ] {
            let (from, to) = (Color::parse(from).unwrap(), Color::parse(to).unwrap());
            for i in 0..=4096 {
                let color = Color::interpolate(&from, &to, i as f64 / 4096.0, space);
                // Display P3 also observes channels clipped by rgba().
                for [r, g, b, a] in [color.rgba(), color.display_p3()] {
                    color_sample(r, g, b, a);
                }
            }
        }
    }
}

/// Compile, evaluate, and explicitly drop worst-case MAX_JSON_DEPTH (128)
/// nested expressions (`all`, `any`, `case`, `let`, `format`) to verify
/// headroom under wasm32's ~1 MiB call stack.
#[cfg(target_arch = "wasm32")]
#[unsafe(no_mangle)]
pub extern "C" fn run_stack_headroom() -> usize {
    check_stack_headroom()
}

#[test]
fn worst_case_depth_expressions_compile_evaluate_and_drop() {
    #[cfg(not(target_arch = "wasm32"))]
    std::thread::Builder::new()
        .stack_size(if cfg!(debug_assertions) { 8 << 20 } else { 1 << 20 })
        .spawn(|| {
            assert_eq!(check_stack_headroom(), 6);
        })
        .unwrap()
        .join()
        .unwrap();
    #[cfg(target_arch = "wasm32")]
    assert_eq!(check_stack_headroom(), 6);
}

fn check_stack_headroom() -> usize {
    const MAX_DEPTH: usize = 128;

    let nested_bool = |op: &str, neutral: bool| {
        let mut expr = json!(["has", "x"]);
        for _ in 1..MAX_DEPTH {
            expr = json!([op, neutral, expr]);
        }
        expr
    };
    let nested_case = {
        let mut expr = json!(["zoom"]);
        for _ in 1..MAX_DEPTH {
            expr = json!(["case", ["has", "x"], expr, 0]);
        }
        expr
    };
    let nested_let = {
        // Level 1: outer let; levels 2..=126: chained lets whose binding
        // `["+", ["var", ...], 1]` reaches depth 128 at level 126.
        let steps = MAX_DEPTH - 3;
        let mut body = json!(["var", format!("v{steps}")]);
        for i in (1..=steps).rev() {
            body = json!(["let", format!("v{i}"), ["+", ["var", format!("v{}", i - 1)], 1], body]);
        }
        json!(["let", "v0", ["zoom"], body])
    };
    let nested_format = {
        // Base `["format", ["get", "s"], {}]` is depth 2; each outer
        // `["format", ["to-string", inner], {}]` adds 2 levels -> 2 + 63*2 = 128.
        let mut expr = json!(["format", ["get", "s"], {}]);
        for _ in 0..(MAX_DEPTH - 2) / 2 {
            expr = json!(["format", ["to-string", expr], {}]);
        }
        expr
    };

    let props = fixture_object(&json!({"x": 1, "s": "ok"})).unwrap();
    let feature = ex::Feature::new(ex::Properties::Object(props));
    let ctx = ex::EvalContext::at_zoom(4.0).with_feature(&feature);

    type Check = fn(&ex::Value) -> bool;
    let cases: [(&str, Value, Value, Check); 5] = [
        ("all", nested_bool("all", true), json!({"type": "boolean"}), |v| matches!(v, ex::Value::Bool(true))),
        ("any", nested_bool("any", false), json!({"type": "boolean"}), |v| matches!(v, ex::Value::Bool(true))),
        ("case", nested_case, json!({"type": "number"}), |v| v.as_f64() == Some(4.0)),
        ("let", nested_let, json!({"type": "number"}), |v| v.as_f64() == Some(4.0 + (MAX_DEPTH - 3) as f64)),
        ("format", nested_format, json!({"type": "formatted"}), |v| v.to_js_string() == "ok"),
    ];

    let mut checked = 0;
    for (name, input, spec, check) in cases {
        let compiled = ex::compile_expression(&input, &spec, None)
            .unwrap_or_else(|e| panic!("stack headroom compile failed for {name}: {e:?}"));
        let value =
            compiled.try_evaluate(&ctx).unwrap_or_else(|e| panic!("stack headroom evaluate failed for {name}: {e:?}"));
        assert!(check(&value), "unexpected stack headroom result for {name}: {value:?}");
        // Drop the deeply nested AST and JSON explicitly to exercise recursive Drop paths.
        drop(value);
        drop(compiled);
        drop(input);
        checked += 1;
    }

    // Exercise full JSON text parsing, style compilation, evaluation and drop at the 127-container limit.
    let style_with_expr = |levels: usize| {
        let mut expr = String::new();
        for _ in 0..levels {
            expr.push_str(r#"["+",1,"#);
        }
        expr.push_str(r#"["number",["get","x"],0]"#);
        for _ in 0..levels {
            expr.push(']');
        }
        format!(
            r#"{{"version":8,"sources":{{"s":{{"type":"geojson","data":{{"type":"FeatureCollection","features":[]}}}}}},"layers":[{{"id":"a","type":"line","source":"s","paint":{{"line-width":{expr}}}}}]}}"#
        )
    };
    // Enclosing root(1) -> layers(2) -> layer(3) -> paint(4) plus 121 `+` arrays and 2-level `["number",["get","x"],0]` = 127 containers.
    let style_127 = style_with_expr(121);
    let doc = ex::style::Style::parse_str(&style_127).expect("depth-127 style text should parse on 1 MiB stack");
    let width = doc.layers()[0].paint("line-width").evaluate(&ctx);
    assert_eq!(width.as_f64(), Some(122.0));
    drop(width);
    drop(doc);
    assert!(ex::style::Style::parse_str(&style_with_expr(122)).is_err());
    checked += 1;
    checked
}

fn check_expressions(mut mismatch: impl FnMut(&str, &Value, &Value)) -> usize {
    let fixtures: Value = serde_json::from_str(include_str!("expressions.json")).unwrap();
    let mut failed = Vec::new();
    let cases = fixtures.as_object().unwrap();
    assert!(!cases.is_empty());
    for (id, fixture) in cases {
        let actual = evaluate_fixture(fixture);
        let expected = &fixture["expected"];
        if !deep_equal(&actual["compiled"], &expected["compiled"])
            || !deep_equal(&actual["outputs"], &expected["outputs"])
        {
            mismatch(id, expected, &actual);
            failed.push(id.as_str());
        }
    }
    let mut known: Vec<&str> = serde_json::from_str(include_str!("known-failures.json")).unwrap();
    failed.sort_unstable();
    known.sort_unstable();
    assert_eq!(failed, known);
    cases.len()
}

fn compile_fixture(fixture: &Value) -> (Result<ex::Expression, ex::ParseErrors>, &'static str) {
    let expression = &fixture["expression"];
    let state = fixture.get("globalState").map(ex::GlobalState::from_values).transpose().unwrap();
    let state = state.as_ref();
    if fixture["propertySpec"]["type"] == "filter" {
        (ex::compile_filter_expression(expression, state), FILTER_ROOT_KEY)
    } else {
        let mut spec = fixture["propertySpec"].as_object().cloned().unwrap_or_default();
        spec.entry("property-type").or_insert(json!("data-driven"));
        spec.entry("expression").or_insert(json!({"interpolated": true, "parameters": ["zoom", "feature"]}));
        (compile_property_expression(expression, &Value::Object(spec), state), ROOT_KEY)
    }
}

fn evaluate_fixture(fixture: &Value) -> Value {
    let (compiled, root_key) = compile_fixture(fixture);
    let expr = match compiled {
        Ok(expr) => expr,
        Err(errors) => {
            let errors: Vec<_> = errors.iter().map(|e| json!({"key": e.path, "error": e.message})).collect();
            return json!({"compiled": {"result": "error", "errors": errors}});
        }
    };
    #[cfg(feature = "archive")]
    let expr = {
        let archive = expr.to_archive().unwrap_or_else(|e| panic!("{e}: {}", fixture["expression"]));
        let binary = ex::archive::Archive::from_bytes(&archive.to_bytes().unwrap()).unwrap();
        let binary = ex::Expression::from_archive(binary).unwrap();
        for input in items(&fixture["inputs"]) {
            let eval = |e| evaluate_input(e, input, root_key, expr.type_name() == "color");
            let expected = eval(&expr);
            assert_eq!(expected, eval(&binary));
        }
        binary
    };
    let result_type = expr.type_name();
    let outputs: Vec<_> =
        items(&fixture["inputs"]).map(|input| evaluate_input(&expr, input, root_key, result_type == "color")).collect();
    json!({
        "compiled": {
            "result": "success",
            "isFeatureConstant": expr.is_feature_constant(),
            "isZoomConstant": expr.is_zoom_constant(),
            "type": result_type,
        },
        "outputs": outputs,
    })
}

fn items(value: &Value) -> impl Iterator<Item = &Value> {
    value.as_array().into_iter().flatten()
}

// Each fixture input is a [globals, feature] pair. Preserve absent inputs
// such as a missing image list or an unspecified zoom (NaN).
fn evaluate_input(expr: &ex::Expression, input: &Value, root_key: &str, is_color: bool) -> Value {
    with_input(input, |ctx, shape| {
        let result = match shape {
            Some(s) => expr.try_evaluate_spatial(&ctx, &s.row()),
            None => expr.try_evaluate(&ctx),
        };
        match result {
            // The fixture format uses RGBA tuples only for declared color results.
            Ok(ex::Value::Color(color)) if is_color => json!(color.premultiplied_rgba()),
            Ok(value) => value.to_json(),
            Err(error) => json!({"error": format!("{root_key}{}: {}", error.path, error.message)}),
        }
    })
}

fn with_input<T>(input: &Value, evaluate: impl FnOnce(ex::EvalContext, Option<&Shape>) -> T) -> T {
    let (globals, data) = (&input[0], &input[1]);
    let canonical = globals["canonicalID"].as_object().map(|tile| ex::CanonicalTileId {
        z: tile["z"].as_u64().unwrap_or_default() as u8,
        x: tile["x"].as_u64().unwrap_or_default() as u32,
        y: tile["y"].as_u64().unwrap_or_default() as u32,
    });
    let (feature, shape) = fixture_feature(data, canonical);
    let feature_state = fixture_object(&data["featureState"]);
    let images: Option<Vec<String>> = globals["availableImages"]
        .as_array()
        .map(|names| names.iter().filter_map(Value::as_str).map(String::from).collect());

    let mut ctx = ex::EvalContext::default().with_feature(&feature);
    ctx.set_zoom(globals["zoom"].as_f64().unwrap_or(f64::NAN));
    let mut camera = ctx
        .globals()
        .clone()
        .with_pitch(globals["pitch"].as_f64().unwrap_or_default())
        .with_bearing(globals["bearing"].as_f64().unwrap_or_default());
    if let Some(distance) = globals["distanceFromCamera"].as_f64() {
        camera = camera.with_distance_from_camera(distance);
    }
    ctx.set_globals(camera);
    ctx.heatmap_density = globals["heatmapDensity"].as_f64();
    ctx.elevation = globals["elevation"].as_f64();
    ctx.line_progress = globals["lineProgress"].as_f64();

    ctx.set_feature_state(feature_state.as_deref());

    if let Some(images) = images.as_deref() {
        ctx = ctx.with_available_images(images);
    }

    evaluate(ctx, shape.as_ref())
}

#[test]
fn fixture_programs_agree_when_inputs_change() {
    use ex::plan::PropertyPlan;
    let fixtures: Value = serde_json::from_str(include_str!("expressions.json")).unwrap();
    let changed = fixture_object(&json!({"active":true,"offset":7})).unwrap();
    let images = ["default".to_owned()];
    let table = ex::TagTable::new(vec!["x".into()], vec![ex::Value::Number(3.)], vec![0, 0]);
    let tagged = ex::Feature::new(ex::Properties::tags(table.into(), 0..2)).with_geometry_type(GeometryType::Point);
    let plain = ex::EvalContext::at_zoom(8.).with_feature(&tagged);
    for (id, fixture) in fixtures.as_object().unwrap() {
        let (Ok(expr), _) = compile_fixture(fixture) else { continue };
        let property = ex::PropertyValue::from(expr);
        let expr = property.as_expression().unwrap();
        let mut scan = expr.scan();
        let mut fixed_scan = property.scan();
        let plan = PropertyPlan::new([&property]);
        for input in items(&fixture["inputs"]) {
            with_input(input, |original, shape| {
                let mut altered = ex::EvalContext::at_zoom(8.);
                altered.set_feature(original.feature());
                altered.set_feature_state(changed.as_ref());
                altered = altered.with_available_images(&images);

                altered.line_progress = Some(0.75);
                // Revisit identical tags at the prepared zoom after changing only
                // context inputs. A cache keyed solely by the tags would miss this.
                let other =
                    ex::EvalContext::at_zoom(8.).with_feature_and_state(&tagged, &changed).with_image_lookup(&|_| true);
                for (ctx, geometry) in [
                    (&original, shape),
                    (&altered, shape),
                    (&plain, None),
                    (&other, None),
                    (&plain, None),
                    (&original, shape),
                ] {
                    if let Some(shape) = geometry {
                        let row = shape.row();
                        let raw = expr.try_evaluate_spatial(ctx, &row).map(|v| v.to_json());
                        for result in [scan.try_evaluate_spatial(ctx, &row), fixed_scan.try_evaluate_spatial(ctx, &row)]
                        {
                            assert_eq!(result.map(|v| v.to_json()), raw, "{id}");
                        }
                        let expected = property.evaluate_spatial(ctx, &row).to_json();
                        assert_eq!(fixed_scan.evaluate_spatial(ctx, &row).to_json(), expected, "{id}");
                        let mut batch = plan.scan(ctx.environment());
                        batch.heatmap_density = ctx.heatmap_density;
                        batch.line_progress = ctx.line_progress;
                        batch.elevation = ctx.elevation;
                        batch.accumulated = ctx.accumulated.clone();
                        assert_eq!(
                            batch
                                .evaluate_spatial(
                                    ctx.feature().unwrap(),
                                    Some(ctx.feature_state().unwrap_or(&ex::Object::default())),
                                    &row
                                )
                                .unwrap()[0]
                                .to_json(),
                            expected,
                            "{id}"
                        );
                        continue;
                    }
                    let raw = expr.try_evaluate(ctx).map(|v| v.to_json());
                    #[cfg(feature = "internal-testing")]
                    assert_eq!(expr.evaluate_tree(ctx).map(|v| v.to_json()), raw, "{id}");
                    for result in [scan.try_evaluate(ctx), fixed_scan.try_evaluate(ctx)] {
                        assert_eq!(result.map(|v| v.to_json()), raw, "{id}");
                    }
                    let expected = property.evaluate(ctx);
                    let mut batch = plan.scan(ctx.environment());

                    batch.heatmap_density = ctx.heatmap_density;
                    batch.line_progress = ctx.line_progress;
                    batch.elevation = ctx.elevation;
                    batch.accumulated = ctx.accumulated.clone();
                    if expr.needs_geometry() {
                        assert!(matches!(
                            batch.evaluate_with_state(ctx.feature(), ctx.feature_state()),
                            Err(ex::plan::ScanError::MissingEvaluator)
                        ));
                        assert_eq!(fixed_scan.evaluate(ctx).to_json(), expected.to_json(), "{id}");
                        continue;
                    }
                    for value in [
                        fixed_scan.evaluate(ctx),
                        batch.evaluate_with_state(ctx.feature(), ctx.feature_state()).unwrap()[0].clone(),
                    ] {
                        assert_eq!(value.to_json(), expected.to_json(), "{id}");
                    }
                }
            });
        }
    }
}

fn fixture_object(value: &Value) -> Option<std::sync::Arc<ex::Object>> {
    match ex::Value::from_json(value) {
        ex::Value::Object(object) => Some(object),
        _ => None,
    }
}

fn fixture_feature(data: &Value, canonical: Option<ex::CanonicalTileId>) -> (ex::Feature, Option<Shape>) {
    let mut shape = None;
    let mut feature = {
        let mut input =
            ex::Feature::new(ex::Properties::Object(fixture_object(&data["properties"]).unwrap_or_default()));
        input.id = data.get("id").map(ex::Value::from_json);
        input
    };
    let geometry = &data["geometry"];
    let Some(kind) = geometry["type"].as_str() else { return (feature, None) };

    // The upstream harness keeps the GeoJSON name without a tile ID, including
    // the Multi prefix. No fixture reads the type of such a feature, and
    // features store only the base types of the vector tile specification.
    match canonical {
        None => feature.geometry_type = Some(base_type(kind)),
        Some(tile) => {
            if let Some(coordinates) = geometry.get("coordinates") {
                let (base_type, parts) = tile_geometry(tile, kind, coordinates);
                feature.geometry_type = Some(base_type);
                shape = Some(Shape::new(&feature, tile, parts));
            }
        }
    }
    (feature, shape)
}

fn base_type(kind: &str) -> ex::GeometryType {
    match kind {
        "Point" | "MultiPoint" => ex::GeometryType::Point,
        "LineString" | "MultiLineString" => ex::GeometryType::LineString,
        "Polygon" | "MultiPolygon" => ex::GeometryType::Polygon,
        _ => ex::GeometryType::Unknown,
    }
}

fn tile_geometry(tile: ex::CanonicalTileId, kind: &str, coordinates: &Value) -> (ex::GeometryType, Vec<Vec<[f64; 2]>>) {
    let point = |coordinate: &Value| {
        let longitude = coordinate[0].as_f64().unwrap_or_default();
        let latitude = coordinate[1].as_f64().unwrap_or_default();
        tile_point(tile, longitude, latitude)
    };
    let line = |path: &Value| items(path).map(point).collect::<Vec<_>>();
    let lines = |paths: &Value| items(paths).map(line).collect::<Vec<_>>();
    let parts = match kind {
        "Point" => vec![vec![point(coordinates)]],
        "MultiPoint" => items(coordinates).map(|p| vec![point(p)]).collect(),
        "LineString" => vec![line(coordinates)],
        "MultiLineString" | "Polygon" => lines(coordinates),
        "MultiPolygon" => items(coordinates).flat_map(lines).collect(),
        _ => Vec::new(),
    };
    (base_type(kind), parts)
}

#[path = "support/project.rs"]
mod project;
use project::tile_point;

/// Match the fixture runner's recursive comparison at six significant figures.
fn deep_equal(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Number(x), Value::Number(y)) => {
            strip_precision(x.as_f64().unwrap()) == strip_precision(y.as_f64().unwrap())
        }
        (Value::Array(x), Value::Array(y)) => x.len() == y.len() && x.iter().zip(y).all(|(a, b)| deep_equal(a, b)),
        (Value::Object(x), Value::Object(y)) => {
            x.len() == y.len() && x.iter().all(|(k, v)| y.get(k).is_some_and(|w| deep_equal(v, w)))
        }
        _ => a == b,
    }
}

fn strip_precision(x: f64) -> f64 {
    if x == 0.0 {
        return x;
    }
    // Use floating-point exponentiation to reproduce the fixture runner's Math.pow calculation.
    let m = 10f64.powf((DECIMAL_SIGNIFICANT_FIGURES - x.abs().log10().ceil() as i32).max(0) as f64);
    let first = (x * m).floor() / m;
    (first * m).floor() / m
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn precision() {
        assert!(deep_equal(&json!([1.0000001, {"a": 2}]), &json!([1.0000004, {"a": 2.0}])));
        assert!(!deep_equal(&json!(1.0001), &json!(1.0003)));
        assert!(!deep_equal(&json!({"a": 1}), &json!({"a": 1, "b": 2})));
    }

    #[test]
    fn string_ordering_uses_utf16_for_supplementary_characters() {
        let expression =
            ex::compile_expression(&json!(["<", ["get", "a"], ["get", "b"]]), &json!({"type":"boolean"}), None)
                .unwrap();
        for (a, b, expected) in
            [("street-10", "street-2", true), ("\u{10000}", "\u{E000}", true), ("x\u{E000}", "x\u{10000}", false)]
        {
            let ex::Value::Object(props) = ex::Value::from_json(&json!({"a":a,"b":b})) else { unreachable!() };
            let feature = ex::Feature::new(ex::Properties::Object(props));
            let ctx = ex::EvalContext::default().with_feature(&feature);
            assert!(matches!(expression.try_evaluate(&ctx), Ok(ex::Value::Bool(result)) if result == expected));
        }
    }
}

#[test]
fn bundled_expression_names_are_registered() {
    let spec: Value = serde_json::from_str(include_str!("../reference/v8.json")).unwrap();
    let operators = spec["expression_name"]["values"].as_object().unwrap();
    assert!(!operators.is_empty());
    for name in operators.keys() {
        assert!(ex::is_expression(&json!([name])), "unregistered expression {name}");
    }
}

#[path = "support/spatial.rs"]
mod spatial;
use spatial::Shape;
