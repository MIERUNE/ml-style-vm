//! Typed expression differential proptest.
//!
//! Generates well-typed and edge-case MapLibre expressions across number, string,
//! boolean, color, array, formatted, and image families, then checks:
//! 1. Internal VM equivalence (`evaluate_tree` vs compiled bytecode `try_evaluate`,
//!    bound vs runtime `global-state` overrides).
//! 2. Upstream `@maplibre/maplibre-gl-style-spec` agreement through a persistent
//!    JSON-Lines Node oracle (`examples/expression_replay/oracle.mjs`) when `ML_STYLE_SPEC`
//!    is set, shrinking any discrepancy to a minimal JSON counterexample.
use ml_style_vm::{
    EvalContext, Feature, GeometryType, GlobalState, Object, Properties, Value, compile_expression,
    compile_property_expression,
};
use proptest::prelude::*;
use serde_json::{Value as J, json};
use std::sync::{Arc, Mutex, OnceLock};

// Share the replay protocol and reduction logic while keeping the property tests' numeric bound.
#[path = "../examples/expression_replay/diff.rs"]
mod diff;
#[path = "../examples/expression_replay/known.rs"]
mod known;
#[path = "../examples/expression_replay/style.rs"]
mod style;
#[path = "../examples/expression_replay/wire.rs"]
mod wire;

// Preserve the property suite's tolerance across platform math libraries.
// The replay CLI uses its tighter 4/64 ULP bounds for numerical investigations.
fn close(x: f64, y: f64, _: bool) -> bool {
    (x - y).abs() <= 1e-9 * x.abs().max(y.abs()).max(1.)
}

fn oracle() -> Option<&'static Mutex<diff::Oracle>> {
    static INSTANCE: OnceLock<Option<Mutex<diff::Oracle>>> = OnceLock::new();
    INSTANCE
        .get_or_init(|| {
            std::env::var_os("ML_STYLE_SPEC").map(|dir| {
                let mut oracle = diff::Oracle::start(std::path::Path::new(&dir)).expect("start Style Spec oracle");
                oracle.numbers = close;
                Mutex::new(oracle)
            })
        })
        .as_ref()
}

// ---------------------------------------------------------------------------
// Typed recursive expression generators
// ---------------------------------------------------------------------------

fn prop_key() -> impl Strategy<Value = &'static str> {
    prop_oneof![
        Just("n"),
        Just("neg0"),
        Just("s"),
        Just("b"),
        Just("c"),
        Just("arr"),
        Just("obj"),
        Just("missing"),
        Just("mix"),
    ]
}

fn state_key() -> impl Strategy<Value = &'static str> {
    prop_oneof![Just("g_num"), Just("g_str"), Just("g_bool"), Just("g_col"), Just("g_null")]
}

fn fstate_key() -> impl Strategy<Value = &'static str> {
    prop_oneof![Just("hover"), Just("score"), Just("tag")]
}

fn num_lit() -> impl Strategy<Value = J> {
    prop_oneof![
        Just(json!(0)),
        Just(json!(-0.5)),
        Just(json!(0.5)),
        Just(json!(-1.5)),
        Just(json!(1.5)),
        Just(json!(-1)),
        Just(json!(1)),
        Just(json!(2)),
        Just(json!(-2.5)),
        Just(json!(10.0)),
        Just(json!(255)),
        Just(json!(1e10)),
    ]
}

fn str_lit() -> impl Strategy<Value = J> {
    prop_oneof![
        Just(json!("")),
        Just(json!("   ")),
        Just(json!("\t\n")),
        Just(json!("0")),
        Just(json!("-0")),
        Just(json!("0x10")),
        Just(json!("1e3")),
        Just(json!("NaN")),
        Just(json!("Infinity")),
        Just(json!("-Infinity")),
        Just(json!(" 42 ")),
        Just(json!("1.5")),
        Just(json!("road")),
        Just(json!("rail")),
        Just(json!("RED")),
        Just(json!("#00ff00")),
        Just(json!("東京")),
        Just(json!("😀a")),
        Just(json!("e\u{0301}")),
        Just(json!("Straße")),
        Just(json!("a,b,c")),
        Just(json!("icon-a")),
        Just(json!("missing-icon")),
    ]
}

fn color_lit() -> impl Strategy<Value = J> {
    prop_oneof![
        Just(json!("red")),
        Just(json!("blue")),
        Just(json!("#000000")),
        Just(json!("#ffffff")),
        Just(json!("#808080")),
        Just(json!("#00ff00")),
        Just(json!("rgba(10, 20, 30, 0.5)")),
        Just(json!("transparent")),
        Just(json!("hsla(120, 50%, 50%, 0.5)")),
    ]
}

fn dynamic_value() -> impl Strategy<Value = J> {
    prop_oneof![
        prop_key().prop_map(|k| json!(["get", k])),
        state_key().prop_map(|k| json!(["global-state", k])),
        fstate_key().prop_map(|k| json!(["feature-state", k])),
        Just(json!(["get", "k", ["object", ["get", "obj"], ["literal", {}]]])),
        Just(json!(["id"])),
        Just(json!(["geometry-type"])),
    ]
}

fn num_expr() -> impl Strategy<Value = J> {
    let leaf = prop_oneof![
        num_lit(),
        Just(json!(["-", 0])),
        Just(json!(["*", -1, 0])),
        Just(json!(["/", 0, 0])),
        Just(json!(["/", 1, 0])),
        Just(json!(["/", -1, 0])),
        // Dynamic non-constant-foldable NaN, ±Inf, -0 (computed from feature property `n` = 0 in case 0)
        Just(json!(["/", ["number", ["get", "n"], 0], ["number", ["get", "n"], 0]])),
        Just(json!(["/", 1, ["number", ["get", "n"], 0]])),
        Just(json!(["/", -1, ["number", ["get", "n"], 0]])),
        Just(json!(["-", ["number", ["get", "n"], 0]])),
        dynamic_value().prop_map(|v| json!(["to-number", v, 0])),
        dynamic_value().prop_map(|v| json!(["to-number", v])),
        str_lit().prop_map(|s| json!(["to-number", s, -99])),
        prop_key().prop_map(|k| json!(["number", ["get", k], 1.5])),
        Just(json!(["length", ["to-string", ["get", "s"]]])),
        Just(json!(["length", ["array", ["get", "arr"], ["literal", [1, 2]]]])),
        (str_lit(), num_lit()).prop_map(|(needle, from)| json!([
            "index-of",
            needle,
            ["to-string", ["get", "s"]],
            from
        ])),
        (num_lit(), num_lit())
            .prop_map(|(needle, from)| { json!(["index-of", needle, ["literal", [0, 1, 2, 1, -0.5]], from]) }),
        Just(json!(["e"])),
        Just(json!(["pi"])),
        Just(json!(["ln2"])),
    ];
    leaf.prop_recursive(3, 28, 3, |inner| {
        prop_oneof![
            (inner.clone(), inner.clone()).prop_map(|(a, b)| json!(["+", a, b])),
            (inner.clone(), inner.clone()).prop_map(|(a, b)| json!(["-", a, b])),
            inner.clone().prop_map(|a| json!(["-", a])),
            (inner.clone(), inner.clone()).prop_map(|(a, b)| json!(["*", a, b])),
            (inner.clone(), inner.clone()).prop_map(|(a, b)| json!(["/", a, b])),
            (inner.clone(), inner.clone()).prop_map(|(a, b)| json!(["%", a, b])),
            (inner.clone(), inner.clone()).prop_map(|(a, b)| json!(["^", a, b])),
            (inner.clone(), inner.clone()).prop_map(|(a, b)| json!(["min", a, b])),
            (inner.clone(), inner.clone()).prop_map(|(a, b)| json!(["max", a, b])),
            inner.clone().prop_map(|a| json!(["abs", a])),
            inner.clone().prop_map(|a| json!(["round", a])),
            inner.clone().prop_map(|a| json!(["floor", a])),
            inner.clone().prop_map(|a| json!(["ceil", a])),
            inner.clone().prop_map(|a| json!(["sqrt", a])),
            inner.clone().prop_map(|a| json!(["ln", a])),
            inner.clone().prop_map(|a| json!(["log2", a])),
            inner.clone().prop_map(|a| json!(["log10", a])),
            inner.clone().prop_map(|a| json!(["sin", a])),
            inner.clone().prop_map(|a| json!(["cos", a])),
            inner.clone().prop_map(|a| json!(["tan", a])),
            inner.clone().prop_map(|a| json!(["asin", a])),
            inner.clone().prop_map(|a| json!(["acos", a])),
            inner.clone().prop_map(|a| json!(["atan", a])),
            (inner.clone(), inner.clone(), inner.clone()).prop_map(|(x, a, b)| json!(["step", x, a, 1, b])),
            (inner.clone(), inner.clone(), inner.clone()).prop_map(|(x, a, b)| json!([
                "interpolate",
                ["linear"],
                x,
                0,
                a,
                10,
                b
            ])),
            (inner.clone(), inner.clone(), inner.clone(), prop_oneof![Just(0.5), Just(1.0), Just(1.5), Just(2.0)])
                .prop_map(|(x, a, b, base)| json!(["interpolate", ["exponential", base], x, 0, a, 10, b])),
            (inner.clone(), inner.clone(), inner.clone()).prop_map(|(x, a, b)| json!([
                "interpolate",
                ["cubic-bezier", 0.25, 0.1, 0.25, 1.0],
                x,
                0,
                a,
                10,
                b
            ])),
            (inner.clone(), inner.clone()).prop_map(|(a, b)| json!([
                "case",
                ["boolean", ["feature-state", "hover"], false],
                a,
                b
            ])),
            (inner.clone(), inner.clone()).prop_map(|(a, b)| json!([
                "match",
                ["to-string", ["get", "s"]],
                "road",
                a,
                "rail",
                b,
                3
            ])),
            (inner.clone(), inner.clone(), inner.clone()).prop_map(|(x, a, b)| json!([
                "match",
                x,
                0,
                a,
                [1, 2],
                b,
                -1
            ])),
            (inner.clone(), inner.clone()).prop_map(|(a, b)| json!(["let", "t", a, ["+", ["var", "t"], b]])),
            inner.clone().prop_map(|a| json!(["coalesce", ["number", ["get", "missing"]], a])),
            inner.clone().prop_map(|i| json!(["number", ["at", i, ["literal", [10, 20, 30]]], -1])),
            inner.prop_map(|from| json!(["index-of", "a", ["to-string", ["get", "s"]], from])),
        ]
    })
}

/// Non-transcendental numeric expressions whose decimal stringification is exact across
/// `libm` and V8 (avoids 1-ULP differences in `tan`/`atan`/`acos` when converted via `to-string`).
fn exact_num_expr() -> impl Strategy<Value = J> {
    prop_oneof![
        num_lit(),
        Just(json!(["-", 0])),
        Just(json!(["*", -1, 0])),
        Just(json!(["/", ["number", ["get", "n"], 0], ["number", ["get", "n"], 0]])),
        Just(json!(["/", 1, ["number", ["get", "n"], 0]])),
        Just(json!(["/", -1, ["number", ["get", "n"], 0]])),
        Just(json!(["-", ["number", ["get", "n"], 0]])),
        dynamic_value().prop_map(|v| json!(["to-number", v, 0])),
        prop_key().prop_map(|k| json!(["number", ["get", k], 1.5])),
        Just(json!(["length", ["to-string", ["get", "s"]]])),
        num_lit().prop_map(|x| json!(["round", x])),
        num_lit().prop_map(|x| json!(["floor", x])),
        num_lit().prop_map(|x| json!(["ceil", x])),
    ]
}

fn str_expr() -> impl Strategy<Value = J> {
    let leaf = prop_oneof![
        str_lit(),
        dynamic_value().prop_map(|v| json!(["to-string", v])),
        exact_num_expr().prop_map(|n| json!(["to-string", n])),
        dynamic_value().prop_map(|v| json!(["typeof", v])),
        prop_key().prop_map(|k| json!(["string", ["get", k], "fallback"])),
        (prop_oneof![Just(","), Just("a"), Just("😀")], 0..4i32)
            .prop_map(|(d, idx)| { json!(["string", ["at", idx, ["split", ["to-string", ["get", "s"]], d]], "oob"]) }),
        (exact_num_expr(), prop_oneof![Just(0), Just(1), Just(2)]).prop_map(|(n, max_frac)| {
            json!(["number-format", n, {"locale": "en-US", "min-fraction-digits": 0, "max-fraction-digits": max_frac}])
        }),
    ];
    leaf.prop_recursive(3, 24, 3, |inner| {
        prop_oneof![
            (inner.clone(), inner.clone()).prop_map(|(a, b)| json!(["concat", a, b])),
            (exact_num_expr(), inner.clone()).prop_map(|(a, b)| json!(["concat", a, b])),
            inner.clone().prop_map(|a| json!(["upcase", a])),
            inner.clone().prop_map(|a| json!(["downcase", a])),
            (inner.clone(), num_expr()).prop_map(|(a, i)| json!(["slice", a, i])),
            (inner.clone(), num_expr(), num_expr()).prop_map(|(a, i, j)| json!(["slice", a, i, j])),
            (inner.clone(), inner.clone()).prop_map(|(a, b)| json!(["case", ["has", "s"], a, b])),
            (inner.clone(), inner.clone()).prop_map(|(a, b)| json!([
                "match",
                ["to-string", ["get", "s"]],
                ["road", "rail"],
                a,
                b
            ])),
        ]
    })
}

fn string_comparison(op: &'static str) -> impl Strategy<Value = J> {
    // Locale-sensitive comparisons require ICU for JS parity. Still exercise
    // the fallback implementation in the offline VM/tree tests.
    let locale = cfg!(feature = "intl-collator") || std::env::var_os("ML_STYLE_SPEC").is_none();
    (str_lit(), prop_key(), any::<bool>(), any::<bool>()).prop_map(move |(s, k, cs, ds)| {
        let mut expr = json!([op, ["to-string", ["get", k]], s]);
        if locale {
            expr.as_array_mut().unwrap().push(json!(["collator", {"case-sensitive": cs, "diacritic-sensitive": ds}]));
        }
        expr
    })
}

fn bool_expr() -> impl Strategy<Value = J> {
    let leaf = prop_oneof![
        any::<bool>().prop_map(J::Bool),
        prop_key().prop_map(|k| json!(["has", k])),
        Just(json!(["has", "k", ["object", ["get", "obj"], ["literal", {}]]])),
        dynamic_value().prop_map(|v| json!(["to-boolean", v])),
        (dynamic_value(), dynamic_value()).prop_map(|(a, b)| json!(["==", a, b])),
        (dynamic_value(), dynamic_value()).prop_map(|(a, b)| json!(["!=", a, b])),
        string_comparison("=="),
        string_comparison("<"),
        (num_lit(), prop_key()).prop_map(|(n, k)| json!(["<", ["to-number", ["get", k], 0], n])),
        (num_lit(), prop_key()).prop_map(|(n, k)| json!([">=", ["to-number", ["get", k], 0], n])),
        (prop_oneof![Just("=="), Just("!="), Just("<"), Just("<="), Just(">"), Just(">=")], num_expr(), num_expr())
            .prop_map(|(op, a, b)| json!([op, a, b])),
        (str_lit(), prop_key()).prop_map(|(s, k)| json!(["<", ["to-string", ["get", k]], s])),
        (str_lit(), prop_key()).prop_map(|(s, k)| json!(["in", s, ["to-string", ["get", k]]])),
        prop_key().prop_map(|k| json!(["in", ["get", k], ["literal", ["road", 0, 1, true, null]]])),
        num_expr().prop_map(|n| json!(["in", n, ["literal", [0, 1, -0.5, 2]]])),
    ];
    leaf.prop_recursive(3, 24, 3, |inner| {
        prop_oneof![
            inner.clone().prop_map(|a| json!(["!", a])),
            (inner.clone(), inner.clone()).prop_map(|(a, b)| json!(["all", a, b])),
            (inner.clone(), inner.clone()).prop_map(|(a, b)| json!(["any", a, b])),
            (inner.clone(), inner.clone(), inner.clone()).prop_map(|(c, a, b)| json!(["case", c, a, b])),
        ]
    })
}

fn color_expr() -> impl Strategy<Value = J> {
    let leaf = prop_oneof![
        color_lit(),
        (num_expr(), num_lit(), num_lit()).prop_map(|(r, g, b)| json!(["rgb", r, g, b])),
        (num_lit(), num_lit(), num_lit(), num_expr()).prop_map(|(r, g, b, a)| json!(["rgba", r, g, b, a])),
        prop_key().prop_map(|k| json!(["to-color", ["get", k], "blue"])),
    ];
    leaf.prop_recursive(2, 18, 3, |inner| {
        prop_oneof![
            (inner.clone(), inner.clone())
                .prop_map(|(a, b)| { json!(["interpolate", ["linear"], ["zoom"], 0, a, 10, b]) }),
            (inner.clone(), inner.clone())
                .prop_map(|(a, b)| { json!(["interpolate", ["exponential", 1.5], ["zoom"], 0, a, 10, b]) }),
            (inner.clone(), inner.clone()).prop_map(|(a, b)| {
                json!(["interpolate", ["cubic-bezier", 0.25, 0.1, 0.25, 1.0], ["zoom"], 0, a, 10, b])
            }),
            (num_expr(), inner.clone(), inner.clone())
                .prop_map(|(x, a, b)| { json!(["interpolate-lab", ["linear"], x, 0, a, 10, b]) }),
            (num_expr(), inner.clone(), inner.clone())
                .prop_map(|(x, a, b)| { json!(["interpolate-hcl", ["linear"], x, 0, a, 10, b]) }),
            (inner.clone(), inner.clone()).prop_map(|(a, b)| json!(["step", ["zoom"], a, 5, b])),
            (inner.clone(), inner.clone()).prop_map(|(a, b)| json!([
                "case",
                ["boolean", ["feature-state", "hover"], false],
                a,
                b
            ])),
            (inner.clone(), inner.clone()).prop_map(|(a, b)| json!([
                "match",
                ["to-string", ["get", "s"]],
                "road",
                a,
                b
            ])),
        ]
    })
}

fn array_str_expr() -> impl Strategy<Value = J> {
    prop_oneof![
        (str_expr(), prop_oneof![Just(","), Just("a"), Just("road"), Just("😀")])
            .prop_map(|(s, d)| json!(["split", s, d])),
        (-2..5i32).prop_map(|i| json!(["slice", ["literal", ["a", "b", "c"]], i])),
        (-2..5i32, -2..6i32).prop_map(|(i, j)| json!(["slice", ["literal", ["a", "b", "c"]], i, j])),
    ]
}

fn array_num_expr() -> impl Strategy<Value = J> {
    prop_oneof![
        color_expr().prop_map(|c| json!(["to-rgba", c])),
        num_expr().prop_map(|i| json!(["slice", ["literal", [1, 2, 3, 4]], i])),
        (num_expr(), num_expr()).prop_map(|(i, j)| json!(["slice", ["literal", [1, 2, 3, 4]], i, j])),
    ]
}

fn formatted_expr() -> impl Strategy<Value = J> {
    prop_oneof![
        (str_expr(), color_expr()).prop_map(|(s, c)| json!(["format", s, {"text-color": c, "font-scale": 1.2}])),
        (str_expr(), str_lit()).prop_map(|(s, img)| { json!(["format", s, {}, ["image", img], {}]) }),
        str_expr().prop_map(|s| json!(["format", s, {"text-font": ["literal", ["Open Sans Regular"]]}])),
    ]
}

fn image_expr() -> impl Strategy<Value = J> {
    prop_oneof![
        str_expr().prop_map(|s| json!(["image", s])),
        (str_lit(), str_lit()).prop_map(|(a, b)| json!([
            "case",
            ["boolean", ["feature-state", "hover"], false],
            ["image", a],
            ["image", b]
        ])),
    ]
}

// ---------------------------------------------------------------------------
// Fixed test fixture inputs exercising edge values, states, and geometries
// ---------------------------------------------------------------------------

struct EvalCase {
    zoom: f64,
    feature_json: J,
    feature: Feature,
    feature_state_json: J,
    feature_state: Arc<Object>,
}

fn build_cases() -> Vec<EvalCase> {
    let raw = vec![
        (
            0.0,
            json!({
                "type": 1, "id": 1,
                "properties": {
                    "n": 0, "neg0": {"__special": "-0"}, "s": "road", "b": true,
                    "c": "red", "arr": [1, 2, 3], "obj": {"k": 1}, "mix": 1
                }
            }),
            json!({"hover": true, "score": 2.5, "tag": "road"}),
        ),
        (
            5.0,
            json!({
                "type": 2, "id": "id-2",
                "properties": {
                    "n": -2.5, "neg0": -0.5, "s": "😀a,b", "b": false,
                    "c": "#00ff00", "arr": [], "obj": {}, "mix": "0"
                }
            }),
            json!({"hover": false, "score": 0, "tag": ""}),
        ),
        (
            10.0,
            json!({
                "type": 3,
                "properties": {
                    "n": 10.5, "neg0": 0.5, "s": "Straße", "b": null,
                    "c": "not-a-color", "arr": ["a", "b"], "obj": {"k": "v"}, "mix": null
                }
            }),
            json!({}),
        ),
        (14.5, json!({"type": 1, "properties": {"s": "e\u{0301}", "c": "transparent"}}), json!({"hover": "yes"})),
    ];
    raw.into_iter()
        .map(|(zoom, feature_json, feature_state_json)| {
            let Value::Object(props) = wire::decode(&feature_json["properties"]) else { unreachable!() };
            let mut feature = Feature::new(Properties::Object(props))
                .with_geometry_type(GeometryType::from_mvt(feature_json["type"].as_u64().unwrap() as u32).unwrap());
            if let Some(id) = feature_json.get("id") {
                feature.id = Some(wire::decode(id));
            }
            let Value::Object(feature_state) = wire::decode(&feature_state_json) else { unreachable!() };
            EvalCase { zoom, feature_json, feature, feature_state_json, feature_state }
        })
        .collect()
}

fn default_global_state() -> (J, GlobalState) {
    let gs_json = json!({
        "g_num": 3.5,
        "g_str": "rail",
        "g_bool": true,
        "g_col": "#123456",
        "g_null": null
    });
    let gs = GlobalState::from_values(&gs_json).unwrap();
    (gs_json, gs)
}

fn check_expression(expr: &J, spec: &J) -> Result<(), TestCaseError> {
    let (gs_json, gs) = default_global_state();
    let cases = build_cases();
    let available_images = vec!["icon-a".to_owned()];

    let compiled_bound = compile_expression(expr, spec, Some(&gs));
    let compiled_unbound = compile_expression(expr, spec, None);

    if let Some(process) = oracle() {
        let req = json!({
            "expression": expr, "spec": spec, "globalState": gs_json,
            "cases": cases.iter().map(|c| json!({
                "zoom": c.zoom, "feature": c.feature_json,
                "featureState": c.feature_state_json, "availableImages": &available_images
            })).collect::<Vec<_>>(),
        });
        let mut js = process.lock().unwrap();
        if let diff::Comparison::Difference(d) = js.check(&req).expect("compare Style Spec response") {
            let report = known::classify(&mut js, &req, d, true).expect("reduce Style Spec discrepancy");
            prop_assert!(report.get("known").is_some(), "Style Spec discrepancy: {}", report);
        }
    }

    let bound = match compiled_bound {
        Ok(bound) => bound,
        Err(rust_err) => {
            prop_assert!(compiled_unbound.is_err(), "bound failed ({rust_err:?}) but unbound succeeded for {expr}");
            return Ok(());
        }
    };
    let unbound = compiled_unbound.expect("bound compiled so unbound must also compile");

    for (ci, c) in cases.iter().enumerate() {
        let ctx_bound = EvalContext::at_zoom(c.zoom)
            .with_feature_with_state(&c.feature, &c.feature_state)
            .with_available_images(&available_images);
        let ctx_unbound = ctx_bound.clone().with_global_state(gs.clone());

        // 1. Internal VM equivalence: compiled VM vs runtime-global-state vs tree evaluator.
        let vm_bound = bound.try_evaluate(&ctx_bound);
        let vm_unbound = unbound.try_evaluate(&ctx_unbound);
        match (&vm_bound, &vm_unbound) {
            (Ok(a), Ok(b)) => {
                let ea = wire::encode(a);
                let eb = wire::encode(b);
                prop_assert!(
                    diff::equivalent(&ea, &eb, false, close),
                    "bound vs unbound mismatch at case {ci}:\nexpr: {expr}\nbound: {ea:?}\nunbound: {eb:?}"
                );
            }
            (Err(_), Err(_)) => {}
            _ => {
                return Err(TestCaseError::fail(format!(
                    "bound vs unbound error mismatch at case {ci}:\nexpr: {expr}\nbound: {vm_bound:?}\nunbound: {vm_unbound:?}"
                )));
            }
        }

        #[cfg(feature = "internal-testing")]
        {
            let tree = bound.evaluate_tree(&ctx_bound);
            match (&vm_bound, &tree) {
                (Ok(a), Ok(b)) => {
                    let ea = wire::encode(a);
                    let eb = wire::encode(b);
                    prop_assert!(
                        diff::equivalent(&ea, &eb, false, close),
                        "VM vs tree mismatch at case {ci}:\nexpr: {expr}\nvm: {ea:?}\ntree: {eb:?}"
                    );
                }
                (Err(_), Err(_)) => {}
                _ => {
                    return Err(TestCaseError::fail(format!(
                        "VM vs tree error mismatch at case {ci}:\nexpr: {expr}\nvm: {vm_bound:?}\ntree: {tree:?}"
                    )));
                }
            }
        }
    }
    Ok(())
}

fn data_spec(ty: &str, default: J) -> J {
    json!({
        "type": ty,
        "default": default,
        "property-type": "data-driven",
        "expression": {
            "interpolated": matches!(ty, "number" | "color"),
            "parameters": ["zoom", "feature", "feature-state"]
        }
    })
}

fn array_spec(item_ty: &str, default: J) -> J {
    json!({
        "type": "array",
        "value": item_ty,
        "default": default,
        "property-type": "data-driven",
        "expression": {
            "interpolated": false,
            "parameters": ["zoom", "feature", "feature-state"]
        }
    })
}

#[test]
fn array_slice_at_integer_angle() {
    let spec = array_spec("number", json!([]));
    let angle = json!(["acos", ["cos", ["/", ["get", "n"], ["get", "n"]]]]);
    for start in [angle, json!(1_f64.next_down()), json!(1.)] {
        check_expression(&json!(["slice", ["literal", [1, 2, 3, 4]], start]), &spec).unwrap();
    }
}

#[test]
fn string_slice_at_integer_angle() {
    let spec = data_spec("string", json!(""));
    let expression = |start: J| json!(["upcase", ["slice", ["typeof", ["get", "n"]], start]]);
    let angle = json!(["acos", ["cos", ["get", "k", ["get", "obj"]]]]);
    check_expression(&expression(angle), &spec).unwrap();
    for (start, expected) in [(1_f64.next_down(), "NUMBER"), (1., "UMBER")] {
        let expr = expression(json!(start));
        check_expression(&expr, &spec).unwrap();
        let req = json!({"expression":expr, "spec":spec, "cases":[{"feature":{"properties":{"n":0}}}]});
        assert_eq!(wire::evaluate(&req).unwrap()["results"][0]["ok"]["v"], expected);
    }
}

#[test]
fn resolved_image_slice_at_odd_infinite_power() {
    let spec = data_spec("resolvedImage", json!(""));
    let expression = |end: J| json!(["slice", ["to-string", 0], -1, ["^", ["/", -1, 0], end]]);
    let angle = json!(["acos", ["cos", ["index-of", "   ", ["to-string", "s"], 0]]]);
    check_expression(&expression(angle), &spec).unwrap();
    // Require exact agreement on the two sides of the discontinuity.
    for exponent in [1_f64.next_down(), 1., 1_f64.next_up()] {
        let expr = expression(json!(exponent));
        check_expression(&expr, &spec).unwrap();
        let req = json!({"expression":expr, "spec":spec, "cases":[{}]});
        let result = wire::evaluate(&req).unwrap();
        let expected =
            if exponent == 1. { json!({"t":"null"}) } else { json!({"t":"image","name":"0","available":false}) };
        assert_eq!(result["results"][0]["ok"], expected);
    }
}

proptest! {
    #![proptest_config(ProptestConfig {
        failure_persistence: None,
        ..ProptestConfig::default()
    })]

    #[test]
    fn number_expressions_match_reference(expr in num_expr()) {
        check_expression(&expr, &data_spec("number", json!(0)))?;
    }

    #[test]
    fn string_expressions_match_reference(expr in str_expr()) {
        check_expression(&expr, &data_spec("string", json!("")))?;
    }

    #[test]
    fn boolean_expressions_match_reference(expr in bool_expr()) {
        check_expression(&expr, &data_spec("boolean", json!(false)))?;
    }

    #[test]
    fn color_expressions_match_reference(expr in color_expr()) {
        check_expression(&expr, &data_spec("color", json!("#000000")))?;
    }

    #[test]
    fn string_array_expressions_match_reference(expr in array_str_expr()) {
        check_expression(&expr, &array_spec("string", json!([])))?;
    }

    #[test]
    fn number_array_expressions_match_reference(expr in array_num_expr()) {
        check_expression(&expr, &array_spec("number", json!([])))?;
    }

    #[test]
    fn formatted_expressions_match_reference(expr in formatted_expr()) {
        check_expression(&expr, &data_spec("formatted", json!("")))?;
    }

    #[test]
    fn image_expressions_match_reference(expr in image_expr()) {
        check_expression(&expr, &data_spec("resolvedImage", json!("")))?;
    }

    #[test]
    fn spec_invariant_prototype_keys_and_type_names(key in adversarial_key()) {
        check_prototype_key_invariants(&key)?;
    }

    #[test]
    fn spec_invariant_totality_to_string_and_to_boolean(
        expr in prop_oneof![dynamic_value(), exact_num_expr(), str_expr(), bool_expr(), color_expr()]
    ) {
        check_totality_invariants(&expr)?;
    }

    #[test]
    fn spec_invariant_boolean_algebra_and_ordering(
        a in bool_expr(),
        b in bool_expr(),
        x in dynamic_value(),
        y in dynamic_value(),
        n1 in exact_num_expr(),
        n2 in exact_num_expr(),
    ) {
        check_boolean_and_ordering_invariants(&a, &b, &x, &y, &n1, &n2)?;
    }

    #[test]
    fn spec_invariant_string_and_array_sequences(
        a in str_expr(),
        b in str_expr(),
        needle in str_lit(),
        split_at in 0..8usize,
        delim in prop_oneof![Just(","), Just("a"), Just("😀"), Just("road")],
    ) {
        check_sequence_invariants(&a, &b, &needle, split_at, delim)?;
    }

    #[test]
    fn spec_invariant_numeric_bounds_and_interpolation(
        x in exact_num_expr(),
        a in exact_num_expr(),
        b in exact_num_expr(),
    ) {
        check_numeric_invariants(&x, &a, &b)?;
    }
}

fn adversarial_key() -> impl Strategy<Value = String> {
    prop_oneof![
        Just("toString".to_owned()),
        Just("constructor".to_owned()),
        Just("__proto__".to_owned()),
        Just("valueOf".to_owned()),
        Just("hasOwnProperty".to_owned()),
        Just("prototype".to_owned()),
        Just("string".to_owned()),
        Just("number".to_owned()),
        Just("boolean".to_owned()),
        Just("object".to_owned()),
        Just("butt".to_owned()),
        Just("round".to_owned()),
        Just("".to_owned()),
        Just("😀".to_owned()),
        "[a-zA-Z0-9_.-]{0,12}",
    ]
}

fn eval_vm_and_tree(expr: &J, spec: &J, ctx: &EvalContext) -> Result<Result<Value, String>, TestCaseError> {
    let compiled = compile_expression(expr, spec, None)
        .map_err(|e| TestCaseError::fail(format!("unexpected compile error for {expr}: {e:?}")))?;
    let vm = compiled.try_evaluate(ctx).map_err(|e| format!("{e:?}"));
    #[cfg(feature = "internal-testing")]
    {
        let tree = compiled.evaluate_tree(ctx).map_err(|e| format!("{e:?}"));
        match (&vm, &tree) {
            (Ok(a), Ok(b)) => {
                let ea = wire::encode(a);
                let eb = wire::encode(b);
                prop_assert!(
                    diff::equivalent(&ea, &eb, false, close),
                    "VM vs tree mismatch in invariant check:\nexpr: {expr}\nvm: {ea:?}\ntree: {eb:?}"
                );
            }
            (Err(_), Err(_)) => {}
            _ => {
                return Err(TestCaseError::fail(format!(
                    "VM vs tree error mismatch in invariant check:\nexpr: {expr}\nvm: {vm:?}\ntree: {tree:?}"
                )));
            }
        }
    }
    Ok(vm)
}

fn check_prototype_key_invariants(key: &str) -> Result<(), TestCaseError> {
    let empty_props = Properties::Object(Arc::new(Object::new()));
    let empty_feature = Feature::new(empty_props).with_geometry_type(GeometryType::Point);
    let empty_state = Arc::new(Object::new());
    let ctx = EvalContext::at_zoom(0.0).with_feature_with_state(&empty_feature, &empty_state);

    let bool_spec = data_spec("boolean", json!(false));
    let str_spec = data_spec("string", json!(""));

    // Empty object and empty feature/feature-state must never report any key as present.
    for expr in [json!(["has", key, ["literal", {}]]), json!(["has", key])] {
        let val = eval_vm_and_tree(&expr, &bool_spec, &ctx)?.expect("has must not error");
        prop_assert_eq!(wire::encode(&val), json!({"t":"bool","v":false}), "expr={}", expr);
    }
    for expr in [
        json!(["==", ["get", key, ["literal", {}]], null]),
        json!(["==", ["get", key], null]),
        json!(["==", ["feature-state", key], null]),
    ] {
        let val = eval_vm_and_tree(&expr, &bool_spec, &ctx)?.expect("null eq must not error");
        prop_assert_eq!(wire::encode(&val), json!({"t":"bool","v":true}), "expr={}", expr);
    }
    for expr in [
        json!(["to-string", ["get", key, ["literal", {}]]]),
        json!(["upcase", ["to-string", ["get", key, ["literal", {}]]]]),
        json!(["to-string", ["feature-state", key]]),
    ] {
        let val = eval_vm_and_tree(&expr, &str_spec, &ctx)?.expect("to-string on missing key must succeed");
        prop_assert_eq!(wire::encode(&val), json!({"t":"str","v":""}), "expr={}", expr);
    }

    // `["array", itemType, expr]` only accepts "string" | "number" | "boolean".
    // Style Spec 27.6.0 mistakenly accepts Object.prototype keys like "toString" via `!(type in types)`.
    let arr_assert = json!(["array", key, ["get", "arr"]]);
    let parsed_arr = compile_expression(&arr_assert, &json!({}), None);
    let valid_item_type = matches!(key, "string" | "number" | "boolean");
    prop_assert_eq!(parsed_arr.is_ok(), valid_item_type, "array assertion item type {:?} parse status mismatch", key);

    // Enum evaluation must reject keys outside the declared enum values (including "toString").
    let enum_spec = json!({
        "type": "enum",
        "values": { "butt": {}, "round": {} },
        "default": "butt",
        "property-type": "data-driven",
        "expression": { "interpolated": false, "parameters": ["zoom", "feature"] }
    });
    let mut props = Object::new();
    props.insert(Arc::<str>::from("s"), Value::from(key.to_owned()));
    let feature = Feature::new(Properties::Object(Arc::new(props))).with_geometry_type(GeometryType::Point);
    let fctx = EvalContext::at_zoom(0.0).with_feature(&feature);
    let compiled_enum = compile_property_expression(&json!(["get", "s"]), &enum_spec, None).unwrap();
    let eval_enum = compiled_enum.evaluate(&fctx);
    let expected_enum = if matches!(key, "butt" | "round") { key } else { "butt" };
    prop_assert_eq!(
        wire::encode(&eval_enum),
        json!({"t":"str","v":expected_enum}),
        "enum accepted invalid key {:?}",
        key
    );
    if !matches!(key, "butt" | "round") {
        prop_assert!(compiled_enum.try_evaluate(&fctx).is_err(), "try_evaluate must reject invalid enum key {:?}", key);
    }
    Ok(())
}

fn check_totality_invariants(expr: &J) -> Result<(), TestCaseError> {
    let cases = build_cases();
    let (_, gs) = default_global_state();
    let any_spec = json!({});
    let str_spec = data_spec("string", json!(""));
    let bool_spec = data_spec("boolean", json!(false));

    let Ok(base) = compile_expression(expr, &any_spec, Some(&gs)) else { return Ok(()) };
    let to_str = compile_expression(&json!(["to-string", expr]), &str_spec, Some(&gs))
        .map_err(|e| TestCaseError::fail(format!("to-string failed to compile for {expr}: {e:?}")))?;
    let to_bool = compile_expression(&json!(["to-boolean", expr]), &bool_spec, Some(&gs))
        .map_err(|e| TestCaseError::fail(format!("to-boolean failed to compile for {expr}: {e:?}")))?;
    let typeof_expr = compile_expression(&json!(["typeof", expr]), &str_spec, Some(&gs))
        .map_err(|e| TestCaseError::fail(format!("typeof failed to compile for {expr}: {e:?}")))?;

    for c in &cases {
        let ctx = EvalContext::at_zoom(c.zoom).with_feature_with_state(&c.feature, &c.feature_state);
        if base.try_evaluate(&ctx).is_ok() {
            let s = to_str
                .try_evaluate(&ctx)
                .map_err(|e| TestCaseError::fail(format!("to-string errored on valid expr {expr}: {e:?}")))?;
            prop_assert!(matches!(s, Value::String(_)), "to-string returned non-string {s:?} for {expr}");
            let b = to_bool
                .try_evaluate(&ctx)
                .map_err(|e| TestCaseError::fail(format!("to-boolean errored on valid expr {expr}: {e:?}")))?;
            prop_assert!(matches!(b, Value::Bool(_)), "to-boolean returned non-bool {b:?} for {expr}");
            let t = typeof_expr
                .try_evaluate(&ctx)
                .map_err(|e| TestCaseError::fail(format!("typeof errored on valid expr {expr}: {e:?}")))?;
            prop_assert!(
                matches!(&t, Value::String(s) if !s.is_empty()),
                "typeof returned unexpected {t:?} for {expr}"
            );
        }
    }
    Ok(())
}

fn check_boolean_and_ordering_invariants(a: &J, b: &J, x: &J, y: &J, n1: &J, n2: &J) -> Result<(), TestCaseError> {
    let cases = build_cases();
    let (_, gs) = default_global_state();
    let bool_spec = data_spec("boolean", json!(false));

    // Double negation & De Morgan on boolean expressions.
    let pairs = [
        (json!(["!", ["!", a]]), a.clone()),
        (json!(["!", ["all", a, b]]), json!(["any", ["!", a], ["!", b]])),
        (json!(["==", x, y]), json!(["!", ["!=", x, y]])),
        (json!(["==", x, y]), json!(["==", y, x])),
    ];
    for (lhs_j, rhs_j) in &pairs {
        let (Ok(lhs), Ok(rhs)) =
            (compile_expression(lhs_j, &bool_spec, Some(&gs)), compile_expression(rhs_j, &bool_spec, Some(&gs)))
        else {
            continue;
        };
        for c in &cases {
            let ctx = EvalContext::at_zoom(c.zoom).with_feature_with_state(&c.feature, &c.feature_state);
            match (lhs.try_evaluate(&ctx), rhs.try_evaluate(&ctx)) {
                (Ok(lv), Ok(rv)) => {
                    prop_assert_eq!(
                        wire::encode(&lv),
                        wire::encode(&rv),
                        "boolean law violated:\nlhs: {}\nrhs: {}",
                        lhs_j,
                        rhs_j
                    );
                }
                (Err(_), Err(_)) => {}
                (l, r) => {
                    return Err(TestCaseError::fail(format!(
                        "boolean law error mismatch:\nlhs: {lhs_j} -> {l:?}\nrhs: {rhs_j} -> {r:?}"
                    )));
                }
            }
        }
    }

    // Ordering laws on numeric expressions: (n1 <= n2) == (n1 < n2 || n1 == n2), antisymmetry of <.
    let (Ok(lt), Ok(gt), Ok(le), Ok(lt_or_eq)) = (
        compile_expression(&json!(["<", n1, n2]), &bool_spec, Some(&gs)),
        compile_expression(&json!(["<", n2, n1]), &bool_spec, Some(&gs)),
        compile_expression(&json!(["<=", n1, n2]), &bool_spec, Some(&gs)),
        compile_expression(&json!(["any", ["<", n1, n2], ["==", n1, n2]]), &bool_spec, Some(&gs)),
    ) else {
        return Ok(());
    };
    for c in &cases {
        let ctx = EvalContext::at_zoom(c.zoom).with_feature_with_state(&c.feature, &c.feature_state);
        if let (Ok(Value::Bool(l)), Ok(Value::Bool(g)), Ok(Value::Bool(le_v)), Ok(Value::Bool(loe_v))) =
            (lt.try_evaluate(&ctx), gt.try_evaluate(&ctx), le.try_evaluate(&ctx), lt_or_eq.try_evaluate(&ctx))
        {
            prop_assert!(!(l && g), "strict ordering not antisymmetric for n1={n1}, n2={n2}");
            prop_assert_eq!(le_v, loe_v, "<= vs (< || ==) mismatch for n1={}, n2={}", n1, n2);
        }
    }
    Ok(())
}

fn check_sequence_invariants(a: &J, b: &J, needle: &J, split_at: usize, delim: &str) -> Result<(), TestCaseError> {
    let cases = build_cases();
    let (_, gs) = default_global_state();
    let num_spec = data_spec("number", json!(0));
    let str_spec = data_spec("string", json!(""));
    let bool_spec = data_spec("boolean", json!(false));

    let Ok(ea) = compile_expression(a, &str_spec, Some(&gs)) else { return Ok(()) };
    let Ok(len_cat) = compile_expression(&json!(["length", ["concat", a, b]]), &num_spec, Some(&gs)) else {
        return Ok(());
    };
    let Ok(sum_len) = compile_expression(&json!(["+", ["length", a], ["length", b]]), &num_spec, Some(&gs)) else {
        return Ok(());
    };
    let Ok(slice_id) = compile_expression(&json!(["slice", a, 0]), &str_spec, Some(&gs)) else { return Ok(()) };
    let Ok(slice_part) =
        compile_expression(&json!(["concat", ["slice", a, 0, split_at], ["slice", a, split_at]]), &str_spec, Some(&gs))
    else {
        return Ok(());
    };
    let Ok(in_str) = compile_expression(&json!(["in", needle, a]), &bool_spec, Some(&gs)) else { return Ok(()) };
    let Ok(idx_str) = compile_expression(&json!([">=", ["index-of", needle, a], 0]), &bool_spec, Some(&gs)) else {
        return Ok(());
    };
    let Ok(split_len) = compile_expression(&json!(["length", ["split", a, delim]]), &num_spec, Some(&gs)) else {
        return Ok(());
    };
    let arr_lit = json!(["literal", ["", "road", "😀a", "0"]]);
    let Ok(in_arr) = compile_expression(&json!(["in", needle, arr_lit]), &bool_spec, Some(&gs)) else {
        return Ok(());
    };
    let Ok(idx_arr) = compile_expression(&json!([">=", ["index-of", needle, arr_lit], 0]), &bool_spec, Some(&gs))
    else {
        return Ok(());
    };

    for c in &cases {
        let ctx = EvalContext::at_zoom(c.zoom).with_feature_with_state(&c.feature, &c.feature_state);
        if let (Ok(Value::Number(lc)), Ok(Value::Number(sl))) = (len_cat.try_evaluate(&ctx), sum_len.try_evaluate(&ctx))
        {
            prop_assert_eq!(lc, sl, "length(concat(a, b)) != length(a) + length(b)");
        }
        if let Ok(Value::String(orig)) = ea.try_evaluate(&ctx) {
            if let Ok(Value::String(id)) = slice_id.try_evaluate(&ctx) {
                prop_assert_eq!(id.as_ref(), orig.as_ref(), "slice(a, 0) != a");
            }
            if let Ok(Value::String(part)) = slice_part.try_evaluate(&ctx) {
                prop_assert_eq!(part.as_ref(), orig.as_ref(), "slice partition != a");
            }
            // Note: Style Spec `in` returns false for empty haystack "" (falsy short-circuit).
            if !orig.is_empty()
                && let (Ok(Value::Bool(iv)), Ok(Value::Bool(xv))) =
                    (in_str.try_evaluate(&ctx), idx_str.try_evaluate(&ctx))
            {
                prop_assert_eq!(iv, xv, "in vs index-of>=0 mismatch on non-empty string {:?}", orig);
            }
            if let Ok(Value::Number(n)) = split_len.try_evaluate(&ctx) {
                prop_assert!(n >= 1.0, "split returned empty array for a={orig:?}, delim={delim:?}");
            }
        }
        if let (Ok(Value::Bool(iv)), Ok(Value::Bool(xv))) = (in_arr.try_evaluate(&ctx), idx_arr.try_evaluate(&ctx)) {
            prop_assert_eq!(iv, xv, "array in vs index-of>=0 mismatch");
        }
    }
    Ok(())
}

fn check_numeric_invariants(x: &J, a: &J, b: &J) -> Result<(), TestCaseError> {
    let cases = build_cases();
    let (_, gs) = default_global_state();
    let num_spec = data_spec("number", json!(0));

    let (Ok(ex), Ok(ea), Ok(eb)) = (
        compile_expression(x, &num_spec, Some(&gs)),
        compile_expression(a, &num_spec, Some(&gs)),
        compile_expression(b, &num_spec, Some(&gs)),
    ) else {
        return Ok(());
    };
    let Ok(eabs) = compile_expression(&json!(["abs", x]), &num_spec, Some(&gs)) else { return Ok(()) };
    let Ok(efloor) = compile_expression(&json!(["floor", x]), &num_spec, Some(&gs)) else { return Ok(()) };
    let Ok(eceil) = compile_expression(&json!(["ceil", x]), &num_spec, Some(&gs)) else { return Ok(()) };
    let Ok(emin) = compile_expression(&json!(["min", a, b]), &num_spec, Some(&gs)) else { return Ok(()) };
    let Ok(emax) = compile_expression(&json!(["max", a, b]), &num_spec, Some(&gs)) else { return Ok(()) };
    let Ok(einterp) = compile_expression(&json!(["interpolate", ["linear"], x, 0, a, 10, b]), &num_spec, Some(&gs))
    else {
        return Ok(());
    };
    let Ok(estep) = compile_expression(&json!(["step", x, a, 1, b]), &num_spec, Some(&gs)) else { return Ok(()) };

    for c in &cases {
        let ctx = EvalContext::at_zoom(c.zoom).with_feature_with_state(&c.feature, &c.feature_state);
        if let Ok(Value::Number(xv)) = ex.try_evaluate(&ctx) {
            if !xv.is_nan()
                && let Ok(Value::Number(av)) = eabs.try_evaluate(&ctx)
            {
                prop_assert!(av >= 0.0, "abs({xv}) = {av} < 0");
            }
            if xv.is_finite()
                && let (Ok(Value::Number(fv)), Ok(Value::Number(cv))) =
                    (efloor.try_evaluate(&ctx), eceil.try_evaluate(&ctx))
            {
                prop_assert!(fv <= xv && xv <= cv, "floor/ceil bound violated: {fv} <= {xv} <= {cv}");
            }
            if let (Ok(Value::Number(av)), Ok(Value::Number(bv))) = (ea.try_evaluate(&ctx), eb.try_evaluate(&ctx)) {
                if !av.is_nan()
                    && !bv.is_nan()
                    && let (Ok(Value::Number(mn)), Ok(Value::Number(mx))) =
                        (emin.try_evaluate(&ctx), emax.try_evaluate(&ctx))
                {
                    prop_assert!(mn <= mx, "min({av},{bv})={mn} > max={mx}");
                }
                if xv.is_finite()
                    && av.is_finite()
                    && bv.is_finite()
                    && let Ok(Value::Number(iv)) = einterp.try_evaluate(&ctx)
                {
                    let lo = av.min(bv) - 1e-9 * av.abs().max(bv.abs()).max(1.0);
                    let hi = av.max(bv) + 1e-9 * av.abs().max(bv.abs()).max(1.0);
                    prop_assert!(
                        iv >= lo && iv <= hi,
                        "linear interpolate out of bounds: {iv} not in [{lo}, {hi}] for x={xv}, a={av}, b={bv}"
                    );
                }
                if !xv.is_nan()
                    && !av.is_nan()
                    && !bv.is_nan()
                    && let Ok(Value::Number(sv)) = estep.try_evaluate(&ctx)
                {
                    let expected = if xv < 1.0 { av } else { bv };
                    prop_assert_eq!(sv, expected, "step({}, {}, 1, {}) = {} != {}", xv, av, bv, sv, expected);
                }
            }
        }
    }
    Ok(())
}

#[test]
fn projection_and_number_format_safety_invariants() {
    let proj_spec = data_spec("projectionDefinition", json!("mercator"));
    let compiled = compile_expression(&json!(["get", "p"]), &proj_spec, None).unwrap();

    // Coercing null to projectionDefinition must return a clean RuntimeError (never panic / TypeError).
    let mut null_props = Object::new();
    null_props.insert(Arc::<str>::from("p"), Value::Null);
    let null_feature = Feature::new(Properties::Object(Arc::new(null_props))).with_geometry_type(GeometryType::Point);
    let null_ctx = EvalContext::at_zoom(0.0).with_feature(&null_feature);
    assert!(compiled.try_evaluate(&null_ctx).is_err(), "null projectionDefinition must error");

    // Valid projection names succeed cleanly (keeping the original string representation).
    let mut globe_props = Object::new();
    globe_props.insert(Arc::<str>::from("p"), Value::from("globe"));
    let globe_feature = Feature::new(Properties::Object(Arc::new(globe_props))).with_geometry_type(GeometryType::Point);
    let globe_ctx = EvalContext::at_zoom(0.0).with_feature(&globe_feature);
    let res = compiled.try_evaluate(&globe_ctx).unwrap();
    assert_eq!(wire::encode(&res), json!({"t":"str","v":"globe"}));

    // Malformed runtime locales in number-format must never panic.
    let str_spec = data_spec("string", json!(""));
    let nf =
        compile_expression(&json!(["number-format", 1.5, {"locale": ["to-string", ["get", "loc"]]}]), &str_spec, None)
            .unwrap();
    for bad_locale in ["", "!!!", "toString", "not_a_valid_bcp47_tag_123456"] {
        let mut p = Object::new();
        p.insert(Arc::<str>::from("loc"), Value::from(bad_locale));
        let f = Feature::new(Properties::Object(Arc::new(p))).with_geometry_type(GeometryType::Point);
        let ctx = EvalContext::at_zoom(0.0).with_feature(&f);
        let out = nf.try_evaluate(&ctx);
        assert!(
            matches!(out, Ok(Value::String(_)) | Err(_)),
            "unexpected number-format result for locale {bad_locale:?}: {out:?}"
        );
    }
}

#[test]
fn targeted_edge_cases_match_reference() {
    let cases: &[(&str, J, J)] = &[
        ("upcase_sharp_s", json!(["upcase", "Straße"]), data_spec("string", json!(""))),
        ("downcase_dotted_I", json!(["downcase", "İ"]), data_spec("string", json!(""))),
        ("downcase_sigma", json!(["downcase", "ΟΣ"]), data_spec("string", json!(""))),
        ("to_string_color", json!(["to-string", ["rgba", 10, 20, 30, 0.5]]), data_spec("string", json!(""))),
        ("to_string_neg0", json!(["to-string", ["-", ["number", ["get", "n"], 0]]]), data_spec("string", json!(""))),
        (
            "to_string_nan",
            json!(["to-string", ["/", ["number", ["get", "n"], 0], ["number", ["get", "n"], 0]]]),
            data_spec("string", json!("")),
        ),
        ("to_string_inf", json!(["to-string", ["/", 1, ["number", ["get", "n"], 0]]]), data_spec("string", json!(""))),
        ("to_color_rgb_arr", json!(["to-color", ["literal", [255, 0, 128]]]), data_spec("color", json!("#000000"))),
        (
            "interp_exp_zero",
            json!(["interpolate", ["exponential", 0], ["zoom"], 0, 0, 10, 10]),
            data_spec("number", json!(0)),
        ),
        (
            "interp_exp_neg",
            json!(["interpolate", ["exponential", -1], ["zoom"], 0, 0, 10, 10]),
            data_spec("number", json!(0)),
        ),
        ("let_toString", json!(["let", "toString", 42, ["var", "toString"]]), data_spec("number", json!(0))),
        ("is_supported_script", json!(["is-supported-script", "日本語"]), data_spec("boolean", json!(false))),
        ("padding_2", json!(["literal", [1, 2]]), data_spec("padding", json!([0, 0, 0, 0]))),
    ];
    let mut failures = Vec::new();
    for (name, expr, spec) in cases {
        if let Err(e) = check_expression(expr, spec) {
            failures.push(format!("=== {name} ===\n{e}"));
        }
    }
    assert!(failures.is_empty(), "targeted edge case mismatches:\n{}", failures.join("\n\n"));
}

#[test]
fn prototype_keys_do_not_leak_in_vm() {
    // Upstream Style Spec 27.6.0 leaks `Object.prototype` on `get`/`has`/`feature-state`,
    // returning `true` for `["has", "toString"]`, `undefined` for `["to-string", ["get", "toString"]]`,
    // and throwing uncaught JS `TypeError` for `["upcase", ["to-string", ["get", "toString"]]]`.
    // Verify ml-style-vm stays spec-compliant and internally consistent on these keys.
    let cases: &[(&str, J, J, J)] = &[
        ("has_toString", json!(["has", "toString"]), data_spec("boolean", json!(false)), json!({"t":"bool","v":false})),
        (
            "has_constructor",
            json!(["has", "constructor"]),
            data_spec("boolean", json!(false)),
            json!({"t":"bool","v":false}),
        ),
        ("has_proto", json!(["has", "__proto__"]), data_spec("boolean", json!(false)), json!({"t":"bool","v":false})),
        (
            "has_toString_obj",
            json!(["has", "toString", ["literal", {}]]),
            data_spec("boolean", json!(false)),
            json!({"t":"bool","v":false}),
        ),
        (
            "to_string_get_toString",
            json!(["to-string", ["get", "toString"]]),
            data_spec("string", json!("")),
            json!({"t":"str","v":""}),
        ),
        (
            "upcase_to_string_get_toString",
            json!(["upcase", ["to-string", ["get", "toString"]]]),
            data_spec("string", json!("")),
            json!({"t":"str","v":""}),
        ),
        (
            "feature_state_toString",
            json!(["to-string", ["feature-state", "toString"]]),
            data_spec("string", json!("")),
            json!({"t":"str","v":""}),
        ),
    ];
    let eval_cases = build_cases();
    let ctx = EvalContext::at_zoom(eval_cases[0].zoom)
        .with_feature_with_state(&eval_cases[0].feature, &eval_cases[0].feature_state);
    for (name, expr, spec, expected) in cases {
        let compiled = compile_expression(expr, spec, None).unwrap();
        let actual = wire::encode(&compiled.try_evaluate(&ctx).unwrap());
        assert_eq!(&actual, expected, "vm result mismatch for {name}");
        #[cfg(feature = "internal-testing")]
        {
            let tree = wire::encode(&compiled.evaluate_tree(&ctx).unwrap());
            assert_eq!(&tree, expected, "tree result mismatch for {name}");
        }
    }
}
