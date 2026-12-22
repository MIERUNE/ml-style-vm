//! Bounded typed strategies for standalone expressions. Input contexts are supplied separately.
mod extended;
mod legacy;

use super::Generator;
use proptest::{
    prelude::*,
    strategy::ValueTree,
    test_runner::{RngSeed, TestRunner},
};
use serde_json::{Value as J, json};

fn prop_key() -> impl Strategy<Value = &'static str> {
    prop_oneof![Just("n"), Just("s"), Just("b"), Just("c"), Just("missing"), Just("mix")]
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
        Just(json!(-1)),
        Just(json!(1)),
        Just(json!(2)),
        Just(json!(0.5)),
        Just(json!(-2.5)),
        Just(json!(10.0)),
        Just(json!(255)),
    ]
}

fn str_lit() -> impl Strategy<Value = J> {
    prop_oneof![
        Just(json!("")),
        Just(json!("0")),
        Just(json!("-0")),
        Just(json!("1.5")),
        Just(json!("road")),
        Just(json!("rail")),
        Just(json!("RED")),
        Just(json!("#00ff00")),
        Just(json!("東京")),
        Just(json!("café")),
        Just(json!("Straße")),
        Just(json!("a,b,c")),
    ]
}

fn color_lit() -> impl Strategy<Value = J> {
    prop_oneof![
        Just(json!("red")),
        Just(json!("blue")),
        Just(json!("#00ff00")),
        Just(json!("rgba(10, 20, 30, 0.5)")),
        Just(json!("transparent")),
    ]
}

fn dynamic_value() -> impl Strategy<Value = J> {
    prop_oneof![
        prop_key().prop_map(|k| json!(["get", k])),
        state_key().prop_map(|k| json!(["global-state", k])),
        fstate_key().prop_map(|k| json!(["feature-state", k])),
        Just(json!(["id"])),
        Just(json!(["geometry-type"])),
    ]
}

fn num_expr() -> impl Strategy<Value = J> {
    let leaf = prop_oneof![
        num_lit(),
        dynamic_value().prop_map(|v| json!(["to-number", v, 0])),
        prop_key().prop_map(|k| json!(["number", ["get", k], 1.5])),
        Just(json!(["length", ["to-string", ["get", "s"]]])),
        Just(json!(["index-of", "a", ["to-string", ["get", "s"]]])),
        Just(json!(["zoom"])),
        Just(json!(["e"])),
        Just(json!(["pi"])),
    ];
    leaf.prop_recursive(3, 24, 3, |inner| {
        prop_oneof![
            (inner.clone(), inner.clone()).prop_map(|(a, b)| json!(["+", a, b])),
            (inner.clone(), inner.clone()).prop_map(|(a, b)| json!(["-", a, b])),
            (inner.clone(), inner.clone()).prop_map(|(a, b)| json!(["*", a, b])),
            (inner.clone(), inner.clone()).prop_map(|(a, b)| json!(["/", a, b])),
            (inner.clone(), inner.clone()).prop_map(|(a, b)| json!(["%", a, b])),
            (inner.clone(), inner.clone()).prop_map(|(a, b)| json!(["min", a, b])),
            (inner.clone(), inner.clone()).prop_map(|(a, b)| json!(["max", a, b])),
            inner.clone().prop_map(|a| json!(["abs", a])),
            inner.clone().prop_map(|a| json!(["round", a])),
            inner.clone().prop_map(|a| json!(["floor", a])),
            inner.clone().prop_map(|a| json!(["ceil", a])),
            inner.clone().prop_map(|a| json!(["sqrt", ["abs", a]])),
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
            (inner.clone(), inner.clone()).prop_map(|(a, b)| json!(["let", "t", a, ["+", ["var", "t"], b]])),
            inner.prop_map(|a| json!(["coalesce", ["number", ["get", "missing"]], a])),
        ]
    })
}

fn str_expr() -> impl Strategy<Value = J> {
    let leaf = prop_oneof![
        str_lit(),
        dynamic_value().prop_map(|v| json!(["to-string", v])),
        dynamic_value().prop_map(|v| json!(["typeof", v])),
        prop_key().prop_map(|k| json!(["string", ["get", k], "fallback"])),
    ];
    leaf.prop_recursive(3, 20, 3, |inner| {
        prop_oneof![
            (inner.clone(), inner.clone()).prop_map(|(a, b)| json!(["concat", a, b])),
            inner.clone().prop_map(|a| json!(["upcase", a])),
            inner.clone().prop_map(|a| json!(["downcase", a])),
            (inner.clone(), -2..4i32).prop_map(|(a, i)| json!(["slice", a, i])),
            (inner.clone(), -2..4i32, -2..5i32).prop_map(|(a, i, j)| json!(["slice", a, i, j])),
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

fn bool_expr() -> impl Strategy<Value = J> {
    let leaf = prop_oneof![
        any::<bool>().prop_map(J::Bool),
        prop_key().prop_map(|k| json!(["has", k])),
        dynamic_value().prop_map(|v| json!(["to-boolean", v])),
        (dynamic_value(), dynamic_value()).prop_map(|(a, b)| json!(["==", a, b])),
        (dynamic_value(), dynamic_value()).prop_map(|(a, b)| json!(["!=", a, b])),
        (num_lit(), prop_key()).prop_map(|(n, k)| json!(["<", ["to-number", ["get", k], 0], n])),
        (num_lit(), prop_key()).prop_map(|(n, k)| json!([">=", ["to-number", ["get", k], 0], n])),
        (str_lit(), prop_key()).prop_map(|(s, k)| json!(["<", ["to-string", ["get", k]], s])),
        (str_lit(), prop_key()).prop_map(|(s, k)| json!(["in", s, ["to-string", ["get", k]]])),
        prop_key().prop_map(|k| json!(["in", ["get", k], ["literal", ["road", 1, true, null]]])),
    ];
    leaf.prop_recursive(3, 20, 3, |inner| {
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
        Just(json!(["to-color", ["get", "c"], "red"])),
        (0..=255u8, 0..=255u8, 0..=255u8).prop_map(|(r, g, b)| json!(["rgb", r, g, b])),
        (0..=255u8, 0..=255u8, 0..=255u8, prop_oneof![Just(0.0), Just(0.25), Just(0.5), Just(1.0)])
            .prop_map(|(r, g, b, a)| json!(["rgba", r, g, b, a])),
    ];
    leaf.prop_recursive(2, 16, 3, |inner| {
        prop_oneof![
            (inner.clone(), inner.clone())
                .prop_map(|(a, b)| { json!(["interpolate", ["linear"], ["zoom"], 0, a, 10, b]) }),
            (inner.clone(), inner.clone())
                .prop_map(|(a, b)| { json!(["interpolate-lab", ["linear"], ["zoom"], 0, a, 10, b]) }),
            (inner.clone(), inner.clone())
                .prop_map(|(a, b)| { json!(["interpolate-hcl", ["linear"], ["zoom"], 0, a, 10, b]) }),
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

pub fn requests(count: usize, seed: u64, generator: Option<Generator>) -> Box<dyn Iterator<Item = J>> {
    match generator {
        None => Box::new(standard(count, seed)),
        Some(mode @ (Generator::Typed | Generator::Basic)) => Box::new(extended::requests(count, seed, mode)),
        Some(mode) => legacy::requests(count, seed, mode),
    }
}

fn standard(count: usize, seed: u64) -> impl Iterator<Item = J> {
    let mut runner = TestRunner::new(ProptestConfig {
        rng_seed: RngSeed::Fixed(seed),
        failure_persistence: None,
        ..Default::default()
    });
    let strategies = [
        ("number", num_expr().boxed()),
        ("string", str_expr().boxed()),
        ("boolean", bool_expr().boxed()),
        ("color", color_expr().boxed()),
    ];
    let cases = json!([
        {"zoom":0,"feature":{"type":1,"id":1,"properties":{"n":0,"s":"road","b":true,"c":"#00ff00","mix":"1"}},"featureState":{"hover":true,"score":2}},
        {"zoom":5.5,"feature":{"type":2,"id":"way","properties":{"n":-0.0,"s":"rail","b":false,"c":"rgba(255,0,0,0.5)","mix":-2}},"featureState":{"hover":false,"score":-0.0,"tag":"primary"}},
        {"zoom":10,"feature":{"type":3,"properties":{"n":10.5,"s":"Straße","b":null,"c":"bad","mix":null}}},
        {"zoom":14.5,"featureState":{"hover":"yes"}}
    ]);
    (0..count).map(move |i| {
        let (ty, strategy) = &strategies[i % strategies.len()];
        let expression = strategy.new_tree(&mut runner).expect("unfiltered strategy").current();
        json!({"expression":expression,"spec":{"type":ty},"cases":cases,
            "globalState":{"g_num":3.5,"g_str":"rail","g_bool":true,"g_col":"#123456","g_null":null}})
    })
}
