//! Generate typed expressions, compare ml-style-vm with `@maplibre/maplibre-gl-style-spec`,
//! and shrink each disagreement to a minimal expression.
//!
//! Exploratory: run with
//! `ML_STYLE_SPEC=path/to/@maplibre/maplibre-gl-style-spec cargo test --release --test expression_differential -- --ignored --nocapture`.
//! `EXPR_CASES` sets the number of generated cases (default 3000) and `EXPR_SEED` the seed.
use ml_style_vm::{EvalContext, Feature, GeometryType, Properties, Value, compile_expression};
use proptest::prelude::*;
use proptest::strategy::ValueTree;
use proptest::test_runner::{Config, RngAlgorithm, TestRng, TestRunner};
use serde_json::{Value as Json, json};
use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Write};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};

const ZOOMS: [f64; 2] = [0.0, 5.5];

fn feature_json() -> Vec<Json> {
    vec![
        json!({"type": 1, "id": 1, "properties": {
            "s": "1.5", "n": 2, "z": -0.0, "nul": null, "b": true, "c": "rgba(255,0,0,0.5)",
            "e": "", "k": "__proto__", "big": 1e21
        }}),
        json!({"type": 2, "id": "two", "properties": {"s": "abc", "n": -3.25, "b": false, "c": "#00ff0080", "k": "constructor"}}),
        json!({"type": 3, "properties": {}}),
    ]
}

fn features() -> Vec<Feature> {
    feature_json()
        .iter()
        .map(|f| {
            let Value::Object(props) = Value::from_json(&f["properties"]) else { unreachable!() };
            let mut feat = Feature::new(Properties::Object(props));
            feat.geometry_type = Some(match f["type"].as_u64() {
                Some(1) => GeometryType::Point,
                Some(2) => GeometryType::LineString,
                _ => GeometryType::Polygon,
            });
            feat.id = f.get("id").map(Value::from_json);
            feat
        })
        .collect()
}

const STRINGS: &[&str] = &[
    "",
    " ",
    "__proto__",
    "constructor",
    "toString",
    "hasOwnProperty",
    "1",
    "01",
    "1.0",
    "-0",
    "1e3",
    "Infinity",
    "NaN",
    "true",
    "false",
    "null",
    "red",
    "#ff000080",
    "#f008",
    "rgba(255,0,0,0.5)",
    "hsla(120,100%,50%,0.25)",
    "transparent",
    "rgb(300,0,0)",
    "Ä",
    "a",
];
const NUMBERS: &[f64] = &[0.0, -0.0, 1.0, -1.0, 0.5, 255.0, 256.0, 1e21, 9007199254740993.0, 1e-7];
const KEYS: &[&str] = &["s", "n", "z", "nul", "b", "c", "e", "k", "big", "missing", "__proto__"];

fn number() -> impl Strategy<Value = Json> {
    prop::sample::select(NUMBERS).prop_map(|n| json!(n))
}

fn string() -> impl Strategy<Value = Json> {
    prop::sample::select(STRINGS).prop_map(|s| json!(s))
}

fn leaf() -> impl Strategy<Value = Json> {
    prop_oneof![
        Just(Json::Null),
        string(),
        number(),
        any::<bool>().prop_map(Json::Bool),
        prop::sample::select(KEYS).prop_map(|k| json!(["get", k])),
        Just(json!(["literal", [1, 2]])),
        Just(json!(["zoom"])),
    ]
}

fn label() -> impl Strategy<Value = Json> {
    prop_oneof![string(), number()]
}

fn expr() -> impl Strategy<Value = Json> {
    leaf().prop_recursive(4, 24, 4, |inner| {
        let v = inner.clone();
        prop_oneof![
            (0..7u8, v.clone()).prop_map(|(op, a)| {
                let name =
                    ["to-number", "to-string", "to-boolean", "to-color", "number", "string", "boolean"][op as usize];
                json!([name, a])
            }),
            (0..5u8, v.clone(), v.clone()).prop_map(|(op, a, b)| {
                let name = ["to-number", "to-color", "number", "string", "coalesce"][op as usize];
                json!([name, a, b])
            }),
            (v.clone(), prop::collection::vec(label(), 1..4), prop::collection::vec(v.clone(), 4)).prop_map(
                |(input, labels, outs)| {
                    let mut m = vec![json!("match"), input];
                    let mut seen = Vec::new();
                    for (l, o) in labels.into_iter().zip(&outs) {
                        if !seen.contains(&l) {
                            seen.push(l.clone());
                            m.push(l);
                            m.push(o.clone());
                        }
                    }
                    m.push(outs[3].clone());
                    Json::Array(m)
                }
            ),
            (v.clone(), v.clone(), v.clone()).prop_map(|(c, a, b)| json!(["case", c, a, b])),
            (0..6u8, v.clone(), v.clone()).prop_map(|(op, a, b)| {
                let name = ["==", "!=", "<", "concat", "+", "/"][op as usize];
                json!([name, a, b])
            }),
            (0..3u8, v.clone()).prop_map(|(op, a)| match op {
                0 => json!(["to-rgba", ["to-color", a]]),
                1 => json!(["typeof", a]),
                _ => json!(["length", a]),
            }),
            (v.clone(), v.clone(), v.clone(), v).prop_map(|(r, g, b, a)| json!(["rgba", r, g, b, a])),
        ]
    })
}

fn spec() -> impl Strategy<Value = Json> {
    prop_oneof![
        3 => Just(Json::Null),
        1 => Just(json!({"type": "number"})),
        1 => Just(json!({"type": "string"})),
        1 => Just(json!({"type": "boolean"})),
        1 => Just(json!({"type": "color"})),
    ]
}

fn num(n: f64) -> Json {
    if n == 0.0 && n.is_sign_negative() {
        json!("-0")
    } else if n.is_finite() {
        serde_json::Number::from_f64(n).map(Json::Number).unwrap_or(Json::Null)
    } else if n.is_nan() {
        json!("NaN")
    } else if n > 0.0 {
        json!("Infinity")
    } else {
        json!("-Infinity")
    }
}

fn serialize(v: &Value) -> Json {
    match v {
        Value::Null => Json::Null,
        Value::Bool(b) => json!(b),
        Value::Number(n) => num(*n),
        Value::String(s) => json!(s.as_ref()),
        Value::Color(c) => json!({"__type": "color", "rgba": c.premultiplied_rgba().map(num)}),
        Value::Array(items) => Json::Array(items.iter().map(serialize).collect()),
        Value::Object(obj) => {
            let mut pairs: Vec<_> = obj.iter().collect();
            pairs.sort_by(|(a, _), (b, _)| a.as_ref().cmp(b.as_ref()));
            Json::Object(pairs.into_iter().map(|(k, v)| (k.to_string(), serialize(v))).collect())
        }
        Value::Formatted(f) => {
            json!({"__type": "formatted", "text": f.sections.iter().map(|s| s.text.as_str()).collect::<String>()})
        }
        Value::ResolvedImage(img) => json!({"__type": "resolvedImage", "name": img.name}),
        other => json!(format!("{other:?}")),
    }
}

#[derive(Debug, Clone, PartialEq)]
enum Outcome {
    NotCompiled,
    Results(Vec<Json>),
}

struct Oracle {
    _child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
}

impl Oracle {
    fn spawn(spec_dir: &std::ffi::OsStr) -> Self {
        let script = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("scripts/expression-oracle.mjs");
        let mut child = Command::new("node")
            .arg(script)
            .arg(spec_dir)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .expect("failed to start node");
        let stdin = child.stdin.take().unwrap();
        let stdout = BufReader::new(child.stdout.take().unwrap());
        Oracle { _child: child, stdin, stdout }
    }

    fn run(&mut self, expr: &Json, spec: &Json) -> Outcome {
        let contexts: Vec<Json> = ZOOMS
            .iter()
            .flat_map(|&z| feature_json().into_iter().map(move |f| json!({"zoom": z, "feature": f})))
            .collect();
        let req = json!({"expr": expr, "spec": spec, "contexts": contexts});
        writeln!(self.stdin, "{req}").unwrap();
        let mut line = String::new();
        self.stdout.read_line(&mut line).unwrap();
        let res: Json = serde_json::from_str(&line).expect("oracle response");
        if res["compiled"] == json!(true) {
            Outcome::Results(res["results"].as_array().unwrap().clone())
        } else {
            Outcome::NotCompiled
        }
    }
}

fn rust(expr: &Json, spec: &Json, features: &[Feature]) -> Outcome {
    let spec = if spec.is_null() { json!({}) } else { spec.clone() };
    let Ok(compiled) = compile_expression(expr, &spec, None) else { return Outcome::NotCompiled };
    let mut out = Vec::new();
    for &z in &ZOOMS {
        for f in features {
            let ctx = EvalContext::at_zoom(z).with_feature(f);
            out.push(match compiled.try_evaluate(&ctx) {
                Ok(Value::Null) => Json::Null,
                Ok(v) => serialize(&v),
                Err(_) => json!({"__error": true}),
            });
        }
    }
    Outcome::Results(out)
}

fn ulps_apart(x: f64, y: f64) -> u64 {
    let key = |v: f64| {
        let b = v.to_bits() as i64;
        if b < 0 { i64::MIN - b } else { b }
    };
    key(x).abs_diff(key(y))
}

/// Equal up to 4 ULPs for numbers, 64 for color channels (see tests/upstream_corpus.rs).
fn same(a: &Json, b: &Json, ulps: u64) -> bool {
    match (a, b) {
        (Json::Number(x), Json::Number(y)) => {
            let (x, y) = (x.as_f64().unwrap(), y.as_f64().unwrap());
            x == y || ulps_apart(x, y) <= ulps
        }
        (Json::Array(xs), Json::Array(ys)) => xs.len() == ys.len() && xs.iter().zip(ys).all(|(x, y)| same(x, y, ulps)),
        (Json::Object(xs), Json::Object(ys)) => {
            let ulps = if xs.get("__type") == Some(&json!("color")) { 64 } else { ulps };
            xs.len() == ys.len() && xs.iter().all(|(k, x)| ys.get(k).is_some_and(|y| same(x, y, ulps)))
        }
        _ => a == b,
    }
}

/// A short description of how two outcomes differ, used to group shrunk cases.
fn difference(js: &Outcome, rs: &Outcome) -> Option<String> {
    match (js, rs) {
        (Outcome::NotCompiled, Outcome::NotCompiled) => None,
        (Outcome::NotCompiled, Outcome::Results(_)) => Some("js rejects, rs compiles".into()),
        (Outcome::Results(_), Outcome::NotCompiled) => Some("rs rejects, js compiles".into()),
        (Outcome::Results(a), Outcome::Results(b)) => {
            let kind = |v: &Json| match v {
                Json::Null => "null",
                Json::Object(o) if o.contains_key("__error") => "error",
                _ => "value",
            };
            a.iter()
                .zip(b)
                .find(|(x, y)| !same(x, y, 4))
                .map(|(x, y)| format!("results differ (js {}, rs {})", kind(x), kind(y)))
        }
    }
}

/// Known causes of disagreement, matched on the shrunk expression. Each names an upstream
/// behavior (Style Spec JS) that ml-style-vm deliberately does not reproduce.
type Cause = (&'static str, fn(&Json) -> bool);

const KNOWN: &[Cause] = &[
    // `get` and `has` look feature properties up through the prototype chain:
    // `["get", "__proto__"]` is `{}` and `["has", "__proto__"]` is true for every feature.
    ("js-bug: get/has read Object.prototype", |e| {
        contains(
            e,
            &|x| matches!(x.as_array().map(Vec::as_slice), Some([op, key]) if (op == "get" || op == "has") && is_prototype_name(key)),
        )
    }),
    // `match` checks label uniqueness by indexing a plain object, so labels named like
    // Object.prototype members fail with "Branch labels must be unique".
    ("js-bug: match rejects Object.prototype labels", |e| {
        contains(e, &|x| {
            x.as_array().is_some_and(|items| {
                items.first().is_some_and(|op| op == "match")
                    && items.iter().skip(2).step_by(2).any(|l| {
                        is_prototype_name(l) || l.as_array().is_some_and(|ls| ls.iter().any(is_prototype_name))
                    })
            })
        })
    }),
    // `to-color` from an [r, g, b, a] array does not premultiply, so `to-rgba` divides by alpha
    // twice (docs/issues/conformance-and-soundness.md).
    ("js-bug: to-color of an rgba array skips premultiplication", |e| {
        contains(
            e,
            &|x| matches!(x.as_array().map(Vec::as_slice), Some([op, arg, ..]) if op == "to-color" && arg.as_array().is_some_and(|a| a.first().is_some_and(|o| o == "to-rgba" || o == "literal"))),
        )
    }),
];

fn is_prototype_name(v: &Json) -> bool {
    matches!(v.as_str(), Some("__proto__" | "constructor" | "toString" | "hasOwnProperty" | "valueOf"))
}

fn contains(e: &Json, pred: &dyn Fn(&Json) -> bool) -> bool {
    pred(e) || e.as_array().is_some_and(|items| items.iter().any(|x| contains(x, pred)))
}

fn operators(expr: &Json, out: &mut Vec<String>) {
    if let Json::Array(items) = expr {
        if let Some(Json::String(op)) = items.first()
            && !out.contains(op)
        {
            out.push(op.clone());
        }
        for item in items.iter().skip(1) {
            operators(item, out);
        }
    }
}

#[test]
#[ignore]
fn generated_expressions_match_style_spec() {
    let Some(spec_dir) = std::env::var_os("ML_STYLE_SPEC") else { return };
    let cases: usize = std::env::var("EXPR_CASES").ok().and_then(|v| v.parse().ok()).unwrap_or(3000);
    let seed: u64 = std::env::var("EXPR_SEED").ok().and_then(|v| v.parse().ok()).unwrap_or(1);
    let mut oracle = Oracle::spawn(&spec_dir);
    let feats = features();
    let mut seed_bytes = [0u8; 32];
    seed_bytes[..8].copy_from_slice(&seed.to_le_bytes());
    let mut runner = TestRunner::new_with_rng(Config::default(), TestRng::from_seed(RngAlgorithm::ChaCha, &seed_bytes));
    let strategy = (expr(), spec());

    let mut groups: BTreeMap<String, (usize, Json, Json, Outcome, Outcome)> = BTreeMap::new();
    let (mut both_compiled, mut both_rejected, mut oracle_calls) = (0usize, 0usize, 0usize);
    for _ in 0..cases {
        let mut tree = strategy.new_tree(&mut runner).unwrap();
        let (e, s) = tree.current();
        let (js, rs) = (oracle.run(&e, &s), rust(&e, &s, &feats));
        oracle_calls += 1;
        match (&js, &rs) {
            (Outcome::Results(_), Outcome::Results(_)) => both_compiled += 1,
            (Outcome::NotCompiled, Outcome::NotCompiled) => both_rejected += 1,
            _ => {}
        }
        let Some(diff) = difference(&js, &rs) else { continue };
        // Shrink while the same kind of difference persists.
        let mut best = (e, s, js, rs);
        loop {
            if !tree.simplify() {
                break;
            }
            loop {
                let (e, s) = tree.current();
                let (js, rs) = (oracle.run(&e, &s), rust(&e, &s, &feats));
                oracle_calls += 1;
                if difference(&js, &rs).as_deref() == Some(diff.as_str()) {
                    best = (e, s, js, rs);
                    break;
                }
                if !tree.complicate() {
                    break;
                }
            }
        }
        let key = match KNOWN.iter().find(|(_, matches)| matches(&best.0)) {
            Some((cause, _)) => format!("known {cause}"),
            None => {
                let mut ops = Vec::new();
                operators(&best.0, &mut ops);
                ops.sort();
                format!("NEW {diff} | {}", ops.join(","))
            }
        };
        let entry = groups.entry(key).or_insert((0, best.0.clone(), best.1.clone(), best.2.clone(), best.3.clone()));
        entry.0 += 1;
        if best.0.to_string().len() < entry.1.to_string().len() {
            (entry.1, entry.2, entry.3, entry.4) = best;
        }
    }

    println!(
        "expression_differential: cases={cases} seed={seed} both_compiled={both_compiled} both_rejected={both_rejected} oracle_calls={oracle_calls} groups={}",
        groups.len()
    );
    for (key, (count, e, s, js, rs)) in &groups {
        println!("\n[{count}] {key}\n  expr: {e}\n  spec: {s}\n  js:   {js:?}\n  rs:   {rs:?}");
    }
}
