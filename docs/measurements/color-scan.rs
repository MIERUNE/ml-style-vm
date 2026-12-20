//! Scan cost of colors read from string properties vs the same colors chosen by `match`.
//! Copy to examples/ and run: cargo run --release --example color-scan
use ml_style_vm::{EvalContext, Feature, Properties, TagTable, Value, plan::PropertyPlan, style::Style};
use serde_json::{Value as J, json};
use std::{hint::black_box, sync::Arc, time::Instant};

const COLORS: [&str; 8] = ["#e892a2", "rgb(0, 128, 255)", "steelblue", "hsl(120, 50%, 40%)", "#0a0b0c80", "red", "rgba(10, 20, 30, 0.5)", "#abc"];

fn features(tags: bool) -> Vec<Feature> {
    let keys: Vec<Arc<str>> = vec!["color".into(), "c".into(), "n".into()];
    let mut values: Vec<Value> = COLORS.iter().map(|c| Value::from(*c)).collect();
    values.extend((0..8).map(|i| Value::from(format!("k{i}").as_str())));
    values.extend((0..64).map(|i| Value::Number(i as f64)));
    let mut tagv = vec![];
    for i in 0..4096u32 { let c = (i * 7 + i / 13) % 8; tagv.extend([0, c, 1, 8 + c, 2, 16 + i % 64]); }
    let table = Arc::new(TagTable::new(keys, values, tagv));
    (0..4096u32).map(|i| {
        let p = Properties::tags(table.clone(), 6 * i..6 * i + 6);
        if tags { Feature::new(p) } else { Feature::new(Properties::Object(p.to_object())) }
    }).collect()
}

fn style(color: J) -> Style {
    Style::parse_lenient(json!({"version": 8, "sources": {"o": {"type": "geojson", "data": {"type":"FeatureCollection","features":[]}}},
        "layers": [{"id": "l", "type": "fill", "source": "o", "paint": {"fill-color": color, "fill-opacity": ["interpolate", ["linear"], ["get", "n"], 0, 0.2, 63, 1]}}]}))
}

fn main() {
    let mut arms = vec![json!("match"), json!(["get", "c"])];
    for (i, c) in COLORS.iter().enumerate() { arms.push(json!(format!("k{i}"))); arms.push(json!(c)); }
    arms.push(json!("black"));
    let variants = [
        ("get", json!(["get", "color"])),
        ("to-color", json!(["to-color", ["get", "color"]])),
        ("coalesce", json!(["coalesce", ["get", "color"], "black"])),
        ("match literal", J::Array(arms)),
    ];
    let env = EvalContext::at_zoom(14.).environment().clone();
    for tags in [true, false] {
        let data = features(tags);
        let styles: Vec<Style> = variants.iter().map(|(_, e)| style(e.clone())).collect();
        let plans: Vec<PropertyPlan> = styles.iter().map(|s| PropertyPlan::new(["fill-color", "fill-opacity"].map(|k| s.layers()[0].paint(k)))).collect();
        // Same output across variants.
        let reference: Vec<J> = { let mut sc = plans[3].scan(&env); data.iter().map(|f| sc.evaluate(f)[0].to_json()).collect() };
        for p in &plans { let mut sc = p.scan(&env); for (f, r) in data.iter().zip(&reference) { assert_eq!(&sc.evaluate(f)[0].to_json(), r); } }
        let mut samples = vec![vec![]; plans.len()];
        for round in 0..31 {
            for j in 0..plans.len() {
                let i = (j + round) % plans.len();
                let t = Instant::now();
                for _ in 0..20 { let mut sc = plans[i].scan(&env); for f in &data { black_box(sc.evaluate(f)); } }
                if round > 0 { samples[i].push(t.elapsed().as_secs_f64() * 1e9 / (20 * data.len()) as f64); }
            }
        }
        for (i, (name, e)) in variants.iter().enumerate() {
            samples[i].sort_by(f64::total_cmp);
            let path = styles[i].layers()[0].paint("fill-color").as_expression().map(|x| format!("{:?}", x.explain().execution)).unwrap_or("Constant".into());
            println!("{:<7} {:<14} {:<12} {:>6.1} ns/feature  {e}", if tags { "tags" } else { "object" }, name, path, samples[i][samples[i].len() / 2]);
        }
    }
}
