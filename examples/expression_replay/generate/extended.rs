//! Broader operator and property coverage with six shared evaluation contexts.
use super::Generator;
use proptest::prelude::*;
use proptest::strategy::ValueTree;
use proptest::test_runner::{Config, RngAlgorithm, TestRng, TestRunner};
use serde_json::{Value as Json, json};

const ZOOMS: [f64; 2] = [0.0, 5.5];

fn global_state_json() -> Json {
    json!({"g": 3, "gs": "x", "gn": null, "gc": "rgba(0,0,255,0.25)"})
}

fn feature_state_json() -> Json {
    json!({"fs": 2.5, "hover": true, "label": "Ä"})
}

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

fn basic_expr() -> impl Strategy<Value = Json> {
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

// Each result type has leaves and operators whose argument types match, so that most generated
// expressions pass type checking on both sides and reach evaluation. `zoom` appears only as the
// input of a root `interpolate` or `step`, where both implementations allow it.
struct Typed {
    num: BoxedStrategy<Json>,
    str: BoxedStrategy<Json>,
    boolean: BoxedStrategy<Json>,
    color: BoxedStrategy<Json>,
    value: BoxedStrategy<Json>,
}

const COLOR_STRINGS: &[&str] = &[
    "red",
    "#ff000080",
    "#f008",
    "rgba(255,0,0,0.5)",
    "hsla(120,100%,50%,0.25)",
    "transparent",
    "rgb(300,0,0)",
    "hsl(0, 0%, 50%)",
];

fn pick(names: &[&'static str], i: u8) -> &'static str {
    names[i as usize]
}

fn interpolation() -> impl Strategy<Value = Json> {
    prop_oneof![
        Just(json!(["linear"])),
        prop::sample::select(&[0.5, 1.5, 2.0][..]).prop_map(|b| json!(["exponential", b])),
        Just(json!(["cubic-bezier", 0.42, 0, 0.58, 1])),
    ]
}

/// Strictly ascending stop inputs.
fn stops() -> impl Strategy<Value = Vec<f64>> {
    const STOPS: &[&[f64]] = &[&[0.0, 1.0], &[-1.0, 0.5, 10.0], &[0.0, 5.0], &[2.0, 3.0, 4.0, 1e6]];
    prop::sample::select(STOPS).prop_map(<[f64]>::to_vec)
}

fn with_stops(head: Vec<Json>, inputs: Vec<f64>, outputs: Vec<Json>) -> Json {
    let mut e = head;
    for (i, o) in inputs.into_iter().zip(outputs) {
        e.push(json!(i));
        e.push(o);
    }
    Json::Array(e)
}

fn typed_leaves() -> Typed {
    let num = prop_oneof![
        number(),
        Just(json!(["number", ["get", "n"], 0])),
        prop::sample::select(KEYS).prop_map(|k| json!(["to-number", ["get", k], 0])),
        Just(json!(["number", ["feature-state", "fs"], 0])),
        Just(json!(["number", ["global-state", "g"], 0])),
        Just(json!(["to-number", ["id"], 0])),
        Just(json!(["pi"])),
        Just(json!(["e"])),
        Just(json!(["ln2"])),
    ]
    .boxed();
    let str = prop_oneof![
        string(),
        Just(json!(["geometry-type"])),
        prop::sample::select(KEYS).prop_map(|k| json!(["to-string", ["get", k]])),
        Just(json!(["string", ["global-state", "gs"], ""])),
        Just(json!(["string", ["feature-state", "label"], ""])),
    ]
    .boxed();
    let boolean = prop_oneof![
        any::<bool>().prop_map(Json::Bool),
        prop::sample::select(KEYS).prop_map(|k| json!(["has", k])),
        Just(json!(["boolean", ["feature-state", "hover"], false])),
        Just(json!(["to-boolean", ["global-state", "gn"]])),
    ]
    .boxed();
    let color = prop_oneof![
        prop::sample::select(COLOR_STRINGS).prop_map(|c| json!(["to-color", c])),
        Just(json!(["to-color", ["get", "c"], "black"])),
        Just(json!(["to-color", ["global-state", "gc"]])),
    ]
    .boxed();
    let value = prop_oneof![
        num.clone(),
        str.clone(),
        boolean.clone(),
        color.clone(),
        Just(Json::Null),
        prop::sample::select(KEYS).prop_map(|k| json!(["get", k])),
        Just(json!(["literal", [1, 2, 3]])),
        Just(json!(["literal", {"a": 1}])),
    ]
    .boxed();
    Typed { num, str, boolean, color, value }
}

fn typed_level(t: &Typed) -> Typed {
    let (n, s, b, c, v) = (t.num.clone(), t.str.clone(), t.boolean.clone(), t.color.clone(), t.value.clone());
    // Branching constructs shared by every result type.
    fn branches(
        out: BoxedStrategy<Json>,
        n: BoxedStrategy<Json>,
        s: BoxedStrategy<Json>,
        b: BoxedStrategy<Json>,
    ) -> BoxedStrategy<Json> {
        prop_oneof![
            (b.clone(), out.clone(), out.clone()).prop_map(|(c, x, y)| json!(["case", c, x, y])),
            (out.clone(), out.clone()).prop_map(|(x, y)| json!(["coalesce", x, y])),
            (
                s.clone(),
                prop::collection::vec(prop::sample::select(STRINGS), 1..3),
                out.clone(),
                out.clone(),
                out.clone()
            )
                .prop_map(|(input, mut labels, x, y, z)| {
                    labels.dedup();
                    let mut m = vec![json!("match"), input];
                    for (l, o) in labels.into_iter().zip([x, y]) {
                        m.push(json!(l));
                        m.push(o);
                    }
                    m.push(z);
                    Json::Array(m)
                }),
            (
                n.clone(),
                prop::collection::vec(prop::sample::select(NUMBERS), 1..3),
                out.clone(),
                out.clone(),
                out.clone()
            )
                .prop_map(|(input, mut labels, x, y, z)| {
                    labels.retain(|l| l.fract() == 0.0 && l.abs() < 1e15);
                    labels.dedup_by(|a, b| a == b);
                    let mut m = vec![json!("match"), input];
                    for (l, o) in labels.into_iter().zip([x.clone(), y]) {
                        m.push(json!(l));
                        m.push(o);
                    }
                    if m.len() == 2 {
                        m.push(json!(0));
                        m.push(x);
                    }
                    m.push(z);
                    Json::Array(m)
                }),
            (out.clone(), out.clone()).prop_map(|(x, body)| json!(["let", "x", x, ["coalesce", ["var", "x"], body]])),
            (n, out.clone(), out).prop_map(|(i, x, y)| json!(["step", i, x, 1, y])),
        ]
        .boxed()
    }
    let num = prop_oneof![
        2 => (0..6u8, n.clone(), n.clone()).prop_map(|(op, a, b)| json!([pick(&["+", "-", "*", "/", "%", "^"], op), a, b])),
        1 => (n.clone(), n.clone(), n.clone()).prop_map(|(a, b, c)| json!(["+", a, b, c])),
        2 => (0..16u8, n.clone()).prop_map(|(op, a)| {
            let name = ["-", "sqrt", "log10", "ln", "log2", "abs", "floor", "ceil", "round", "sin", "cos", "tan", "asin", "acos", "atan", "-"][op as usize];
            json!([name, a])
        }),
        1 => (0..2u8, n.clone(), n.clone()).prop_map(|(op, a, b)| json!([pick(&["min", "max"], op), a, b])),
        1 => s.clone().prop_map(|a| json!(["length", a])),
        1 => (s.clone(), s.clone()).prop_map(|(a, b)| json!(["index-of", a, b])),
        1 => (v.clone(), n.clone()).prop_map(|(a, f)| json!(["to-number", a, f])),
        // Preserve the original seed sequence, including the unused draw for this literal array.
        1 => (n.clone(), v.clone()).prop_map(|(i, _)| json!(["at", ["%", ["abs", ["floor", i]], 3], ["literal", [1.5, -0.0, 1e21]]])),
        2 => (interpolation(), n.clone(), stops(), prop::collection::vec(n.clone(), 4)).prop_map(|(t, i, st, outs)| with_stops(vec![json!("interpolate"), t, i], st, outs)),
        2 => branches(n.clone(), n.clone(), s.clone(), b.clone()),
    ]
    .boxed();
    let str = prop_oneof![
        2 => (v.clone(), v.clone()).prop_map(|(a, b)| json!(["concat", a, b])),
        1 => (0..2u8, s.clone()).prop_map(|(op, a)| json!([pick(&["upcase", "downcase"], op), a])),
        1 => v.clone().prop_map(|a| json!(["to-string", a])),
        1 => v.clone().prop_map(|a| json!(["typeof", a])),
        1 => (s.clone(), n.clone()).prop_map(|(a, i)| json!(["slice", a, i])),
        1 => (s.clone(), n.clone(), n.clone()).prop_map(|(a, i, j)| json!(["slice", a, i, j])),
        2 => branches(s.clone(), n.clone(), s.clone(), b.clone()),
    ]
    .boxed();
    let boolean = prop_oneof![
        2 => (0..2u8, v.clone(), v.clone()).prop_map(|(op, a, x)| json!([pick(&["==", "!="], op), a, x])),
        2 => (0..4u8, n.clone(), n.clone()).prop_map(|(op, a, x)| json!([pick(&["<", "<=", ">", ">="], op), a, x])),
        1 => (0..4u8, s.clone(), s.clone()).prop_map(|(op, a, x)| json!([pick(&["<", "<=", ">", ">="], op), a, x])),
        1 => (0..2u8, b.clone(), b.clone()).prop_map(|(op, a, x)| json!([pick(&["all", "any"], op), a, x])),
        1 => b.clone().prop_map(|a| json!(["!", a])),
        1 => (s.clone(), s.clone()).prop_map(|(a, x)| json!(["in", a, x])),
        1 => v.clone().prop_map(|a| json!(["to-boolean", a])),
        2 => branches(b.clone(), n.clone(), s.clone(), b.clone()),
    ]
    .boxed();
    let color = prop_oneof![
        1 => (n.clone(), n.clone(), n.clone()).prop_map(|(r, g, x)| json!(["rgb", r, g, x])),
        1 => (n.clone(), n.clone(), n.clone(), n.clone()).prop_map(|(r, g, x, a)| json!(["rgba", r, g, x, a])),
        1 => (s.clone(), c.clone()).prop_map(|(a, f)| json!(["to-color", a, f])),
        2 => (0..3u8, interpolation(), n.clone(), stops(), prop::collection::vec(c.clone(), 4)).prop_map(|(k, t, i, st, outs)| {
            let name = ["interpolate", "interpolate-hcl", "interpolate-lab"][k as usize];
            with_stops(vec![json!(name), t, i], st, outs)
        }),
        2 => branches(c.clone(), n.clone(), s.clone(), b.clone()),
    ]
    .boxed();
    let value = prop_oneof![
        num.clone(),
        str.clone(),
        boolean.clone(),
        color.clone(),
        c.clone().prop_map(|x| json!(["to-rgba", x])),
        (v.clone(), v).prop_map(|(a, x)| json!(["array", ["literal", [a, x]]])),
    ]
    .boxed();
    Typed { num, str, boolean, color, value }
}

fn typed_expr() -> impl Strategy<Value = (Json, Json)> {
    let mut t = typed_leaves();
    for _ in 0..3 {
        t = typed_level(&t);
    }
    let zoomed = |out: BoxedStrategy<Json>| {
        prop_oneof![
            3 => out.clone(),
            1 => (interpolation(), stops(), prop::collection::vec(out.clone(), 4))
                .prop_map(|(i, st, outs)| with_stops(vec![json!("interpolate"), i, json!(["zoom"])], st, outs)),
            1 => (out.clone(), out).prop_map(|(a, b)| json!(["step", ["zoom"], a, 3, b])),
        ]
    };
    prop_oneof![
        (zoomed(t.num), prop_oneof![Just(Json::Null), Just(json!({"type": "number"}))]),
        (t.str, prop_oneof![Just(Json::Null), Just(json!({"type": "string"}))]),
        (t.boolean, prop_oneof![Just(Json::Null), Just(json!({"type": "boolean"}))]),
        (zoomed(t.color), prop_oneof![Just(Json::Null), Just(json!({"type": "color"}))]),
        (t.value, Just(Json::Null)),
    ]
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

pub(super) fn requests(count: usize, seed: u64, mode: Generator) -> impl Iterator<Item = Json> {
    // Keep the ChaCha stream used for the original typed and basic measurements.
    let mut seed_bytes = [0u8; 32];
    seed_bytes[..8].copy_from_slice(&seed.to_le_bytes());
    let mut runner = TestRunner::new_with_rng(Config::default(), TestRng::from_seed(RngAlgorithm::ChaCha, &seed_bytes));
    let strategy = match mode {
        Generator::Basic => (basic_expr(), spec()).boxed(),
        Generator::Typed => typed_expr().boxed(),
        _ => unreachable!("not an extended generator"),
    };
    let cases: Vec<_> = ZOOMS
        .into_iter()
        .flat_map(|zoom| {
            feature_json()
                .into_iter()
                .map(move |feature| json!({"zoom":zoom,"feature":feature,"featureState":feature_state_json()}))
        })
        .collect();
    let state = global_state_json();
    (0..count).map(move |_| {
        let (expression, spec) = strategy.new_tree(&mut runner).expect("unfiltered strategy").current();
        json!({"expression":expression,"spec":spec,"cases":cases,"globalState":state})
    })
}
