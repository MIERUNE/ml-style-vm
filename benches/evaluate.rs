//! The native and wasm32 runners use the same expressions, features and timing loop.
use ml_style_vm::{EvalContext, Expression, Feature, Properties, TagTable, Value, compile_expression};
use serde_json::{Value as Json, json};
use std::{hint::black_box, sync::Arc};

#[path = "support/ci.rs"]
mod ci;

const CALLS: usize = 384 * 1024;
const ROUNDS: usize = if ci::SAMPLING { 1 } else { 9 };

fn cases() -> Vec<(&'static str, &'static str, Json)> {
    vec![
        ("step", "number", json!(["step", ["number", ["get", "rank"]], 0, 2, 1, 5, 2, 10, 3, 15, 4])),
        (
            "feature_curve",
            "number",
            json!([
                "interpolate",
                ["linear"],
                ["+", 1, ["*", 0.5, ["number", ["get", "rank"]]]],
                0,
                1,
                3,
                2,
                6,
                5,
                10,
                12,
                14,
                20
            ]),
        ),
        (
            "reuse",
            "number",
            json!([
                "let",
                "r",
                ["+", 1, ["*", 0.5, ["number", ["get", "rank"]]]],
                ["/", ["var", "r"], ["+", 2, ["var", "r"]]]
            ]),
        ),
        ("equality", "boolean", json!(["==", ["get", "class"], "primary"])),
        (
            "road_width",
            "number",
            json!([
                "let",
                "w",
                ["sqrt", ["abs", ["number", ["get", "rank"]]]],
                [
                    "interpolate",
                    ["exponential", 1.4],
                    ["zoom"],
                    8,
                    ["max", 0.5, ["*", 0.25, ["var", "w"]]],
                    12,
                    ["case", ["==", ["get", "class"], "primary"], ["+", 1, ["var", "w"]], ["var", "w"]],
                    16,
                    ["min", 18, ["*", ["var", "w"], ["+", 2, ["var", "w"]]]]
                ]
            ]),
        ),
        (
            "predicate",
            "boolean",
            json!([
                "all",
                ["has", "rank"],
                ["any", ["==", ["get", "class"], "primary"], [">", ["number", ["get", "rank"]], 4]]
            ]),
        ),
        (
            "choice",
            "color",
            json!(["match", ["get", "class"], ["primary", "secondary"], "#fc0", "street", "#888", "#113355"]),
        ),
        (
            "arithmetic",
            "number",
            json!([
                "let",
                "r",
                ["number", ["get", "rank"]],
                [
                    "case",
                    ["==", ["get", "class"], "primary"],
                    ["+", 3, ["*", 0.4, ["var", "r"]]],
                    ["+", 1, ["*", 0.25, ["var", "r"]]]
                ]
            ]),
        ),
        (
            "curve",
            "number",
            json!([
                "interpolate",
                ["linear"],
                ["zoom"],
                8,
                ["+", 1, ["*", 0.12, ["number", ["get", "rank"]]]],
                16,
                [
                    "let",
                    "r",
                    ["number", ["get", "rank"]],
                    [
                        "case",
                        ["==", ["get", "class"], "primary"],
                        ["+", 3, ["*", 0.4, ["var", "r"]]],
                        ["+", 1, ["*", 0.25, ["var", "r"]]]
                    ]
                ]
            ]),
        ),
    ]
}

#[path = "support/timing.rs"]
mod timing;
use timing::{now, report};

fn features(tags: bool) -> Vec<Feature> {
    (0..8192)
        .map(|i| {
            let Value::Object(o) = Value::from_json(&json!({
                "rank": i as f64 / 402.,
                "class": (["primary", "secondary", "street", "other"][i % 4])
            })) else {
                unreachable!()
            };
            let properties = if tags {
                // A new dictionary for every feature, so each evaluation binds the program's
                // strings again.
                let (keys, values) = o.iter().map(|(k, v)| (k.clone(), v.clone())).unzip();
                let table = Arc::new(TagTable::new(keys, values, vec![0, 0, 1, 1]));
                Properties::tags(table, 0..4)
            } else {
                Properties::Object(o)
            };
            Feature::new(properties)
        })
        .collect()
}

// One layer dictionary with two inputs and six other attributes per
// feature. Vary their order so the lookup cannot assume fixed positions.
fn shared_features() -> Vec<Feature> {
    let keys = ["rank", "class", "layer", "level", "lanes", "maxspeed", "width", "height"];
    let values = (0..32)
        .map(|n| Value::Number(n as f64 * 0.67))
        .chain(["primary", "street", "path", "other"].map(Value::from))
        .collect();
    let mut tags = Vec::new();
    for i in 0..4096 {
        for j in 0..keys.len() as u32 {
            let key = (i + j) % keys.len() as u32;
            let value = match key {
                0 => i % 32,
                1 => 32 + (i / 3) % 4,
                _ => (i + key) % 32,
            };
            tags.extend([key, value]);
        }
    }
    let table = Arc::new(TagTable::new(keys.into_iter().map(Into::into).collect(), values, tags));
    let stride = 2 * keys.len() as u32;
    (0..4096).map(|i| Feature::new(Properties::tags(table.clone(), i * stride..(i + 1) * stride))).collect()
}

fn string_match(count: u32) -> (Json, Vec<Feature>) {
    let names: Vec<_> = (0..count).map(|i| format!("road-class-{i}")).collect();
    let mut args = vec![json!("match"), json!(["get", "class"])];
    for (i, name) in names.iter().enumerate() {
        args.extend([json!(name), json!(i)]);
    }
    args.push(json!(-1));
    let table = Arc::new(TagTable::new(
        vec!["class".into()],
        names.iter().map(|s| Value::from(s.as_str())).collect(),
        (0..count).flat_map(|i| [0, i]).collect(),
    ));
    let data = (0..count).map(|i| Feature::new(Properties::tags(table.clone(), 2 * i..2 * i + 2))).collect();
    (Json::Array(args), data)
}

#[derive(Clone, Copy)]
enum Backend {
    #[cfg(feature = "internal-testing")]
    Ast,
    #[cfg(feature = "internal-testing")]
    Ir,
    Vm(u8),
}

impl Backend {
    fn name(self) -> &'static str {
        match self {
            #[cfg(feature = "internal-testing")]
            Self::Ast => "AST",
            #[cfg(feature = "internal-testing")]
            Self::Ir => "IR",
            Self::Vm(0) => "unbound",
            Self::Vm(1) => "keys",
            Self::Vm(2) => "strings",
            Self::Vm(_) => "VM",
        }
    }

    fn select(self) {
        #[cfg(feature = "internal-testing")]
        {
            use ml_style_vm::internal_testing::{MODE, STRATEGY, VM_ENABLED};
            MODE.set(u8::from(!matches!(self, Self::Ast)));
            VM_ENABLED.set(matches!(self, Self::Vm(_)));
            STRATEGY.set(if let Self::Vm(n) = self { n } else { 3 });
        }
    }
}

fn context(data: &[Feature], i: usize) -> EvalContext<'_> {
    EvalContext::at_zoom(8. + (i % 645) as f64 / 80.).with_feature(&data[i % data.len()])
}

fn check(e: &Expression, data: &[Feature], dictionary: bool) {
    for i in 0..data.len() {
        let ctx = context(data, i);
        let actual = e.try_evaluate(&ctx).unwrap();
        if dictionary {
            assert_eq!(actual.as_f64(), Some(i as f64));
        }
        #[cfg(feature = "internal-testing")]
        {
            let expected = e.evaluate_tree(&ctx).unwrap();
            assert!(
                match (&actual, &expected) {
                    (Value::Number(x), Value::Number(y)) => x.to_bits() == y.to_bits(),
                    (Value::Color(x), Value::Color(y)) => x == y,
                    (Value::Formatted(_), Value::Formatted(_)) => actual.structural_eq(&expected),
                    _ => actual.strict_eq(&expected),
                },
                "feature {i}: {actual:?} vs {expected:?}"
            );
        }
    }
}

fn median(mut samples: [f64; ROUNDS]) -> f64 {
    samples.sort_unstable_by(f64::total_cmp);
    samples[ROUNDS / 2]
}

fn measure(input: &str, name: &str, ty: &str, expr: &Json, data: &[Feature], dictionary: bool, state: Option<&Json>) {
    use Backend::*;
    #[cfg(feature = "internal-testing")]
    let modes: &[Backend] = if dictionary {
        &[Ast, Vm(0), Vm(1), Vm(2), Vm(3)]
    } else if ty == "formatted" {
        // The label evaluator has no separate IR backend.
        &[Ast, Vm(3)]
    } else {
        &[Ast, Ir, Vm(3)]
    };
    #[cfg(not(feature = "internal-testing"))]
    let modes = &[Vm(3)];
    let spec = json!({"type": ty});
    let mut samples = vec![([0.; ROUNDS], [0.; ROUNDS]); modes.len()];
    for round in 0..=ROUNDS {
        for j in 0..modes.len() {
            let i = (j + round) % modes.len();
            modes[i].select();
            let start = now();
            let bound = state.map(ml_style_vm::GlobalState::from_values).transpose().unwrap();
            let e = compile_expression(expr, &spec, bound.as_ref()).unwrap();
            let init = now() - start;
            #[cfg(feature = "internal-testing")]
            ml_style_vm::internal_testing::counts();
            let start = now();
            for k in 0..CALLS {
                black_box(e.evaluate(black_box(&context(data, k))));
            }
            let elapsed = now() - start;
            #[cfg(feature = "internal-testing")]
            assert_eq!(ml_style_vm::internal_testing::counts()[3], if matches!(modes[i], Ast) { 0 } else { CALLS });
            if round == 0 {
                check(&e, data, dictionary);
            } else {
                samples[i].0[round - 1] = init;
                samples[i].1[round - 1] = elapsed;
            }
        }
    }
    for (mode, (init, run)) in modes.iter().zip(samples) {
        let elapsed = median(run);
        if ci::SAMPLING {
            ci::record(&format!("{input}/{name}/compile"), median(init) * 1e6);
            ci::record(&format!("{input}/{name}/eval"), elapsed * 1e6 / CALLS as f64);
            continue;
        }
        report(&format!(
            "{input:<10} {name:<15} {:<8} {:>10.2} {:>10.3} {:>10.2}",
            mode.name(),
            median(init) * 1000.,
            elapsed,
            elapsed * 1e6 / CALLS as f64
        ));
    }
}

#[cfg_attr(target_arch = "wasm32", unsafe(no_mangle))]
pub extern "C" fn run_benchmarks() {
    if !ci::SAMPLING {
        report("input      expression      backend  compile_us    eval_ms    ns/call");
    }
    let cases = cases();
    let state = json!({"class": "primary", "scale": 1.5, "enabled": true, "limit": 5});
    for tags in [false, true] {
        let data = features(tags);
        let input = if tags { "tags" } else { "object" };
        #[cfg(feature = "internal-testing")]
        {
            let sections = json!(["format",
                ["get", "class"], {"font-scale": 1.25},
                " / ", {"text-color": "#4070a0"},
                ["to-string", ["get", "rank"]], {"font-scale": 0.75}
            ]);
            measure(input, "format_sections", "formatted", &sections, &data, false, None);
        }
        for (name, ty, expr) in &cases {
            measure(input, name, ty, expr, &data, false, None);
        }
        let filter = json!(["==", ["get", "class"], ["global-state", "class"]]);
        let scale = json!(["*", ["number", ["get", "rank"]], ["global-state", "scale"]]);
        let predicate =
            json!(["all", ["global-state", "enabled"], [">", ["number", ["get", "rank"]], ["global-state", "limit"]]]);
        measure(input, "global_eq", "boolean", &filter, &data, false, Some(&state));
        measure(input, "global_scale", "number", &scale, &data, false, Some(&state));
        measure(input, "global_filter", "boolean", &predicate, &data, false, Some(&state));
    }
    let data = shared_features();
    for (name, ty, expr) in &cases {
        if matches!(*name, "step" | "curve" | "road_width") {
            measure("shared", name, ty, expr, &data, false, None);
        }
        if *name == "step" {
            let bound = json!(["*", ["global-state", "scale"], expr]);
            measure("shared", "bound_step", ty, &bound, &data, false, Some(&state));
        }
    }
    for (count, name) in [(24, "match_24"), (96, "match_96")] {
        let (expr, data) = string_match(count);
        let objects: Vec<_> = data.iter().map(|f| Feature::new(Properties::Object(f.properties.to_object()))).collect();
        measure("object", name, "number", &expr, &objects, false, None);
        measure("dictionary", name, "number", &expr, &data, true, None);
        // Vary zoom to exercise the bytecode even when string IDs repeat.
        if count == 24 {
            let labels: Vec<_> = (0..count).map(|i| format!("road-class-{i}")).collect();
            let member = json!(["in", ["get", "class"], ["literal", labels]]);
            let position = json!(["index-of", ["get", "class"], ["literal", labels]]);
            for (name, term) in
                [("match_zoom_24", expr), ("in_zoom_24", json!(["case", member, 1, 0])), ("index_zoom_24", position)]
            {
                let combined = json!(["+", ["zoom"], term]);
                measure("object", name, "number", &combined, &objects, false, None);
                measure("shared", name, "number", &combined, &data, false, None);
            }
        }
    }
}

fn main() {
    #[cfg(not(target_arch = "wasm32"))]
    if std::env::args().any(|arg| arg == "--bench") {
        run_benchmarks();
    }
}
