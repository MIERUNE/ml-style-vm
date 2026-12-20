// Copy to examples/ and run: cargo run --release --features internal-testing --example color-string-cost
use ml_style_vm::{compile_expression, internal_testing::backend, EvalContext, Feature, Properties, Value};
use serde_json::json;
use std::time::Instant;
fn main() {
    let colors = ["#ff0000", "rgb(0, 128, 255)", "steelblue", "hsl(120, 50%, 40%)", "#0a0b0c80", "red"];
    let feats: Vec<Feature> = (0..4096).map(|i| {
        let Value::Object(o) = Value::from_json(&json!({"color": colors[i % colors.len()], "c": (["a","b"][i % 2]), "x": i as f64})) else { unreachable!() };
        Feature::new(Properties::Object(o))
    }).collect();
    let Value::Object(st) = Value::from_json(&json!({"color": "steelblue", "mode": "on"})) else { unreachable!() };
    for (ty, e) in [
        ("color", json!(["get","color"])),
        ("color", json!(["to-color", ["get","color"]])),
        ("color", json!(["coalesce", ["get","color"], "black"])),
        ("color", json!(["coalesce", ["feature-state","color"], "black"])),
        ("color", json!(["match", ["get","c"], "a", "red", "blue"])),
        ("color", json!(["case", ["==", ["feature-state","mode"], "on"], "red", "blue"])),
        ("number", json!(["coalesce", ["get","x"], 0])),
    ] {
        let x = compile_expression(&e, &json!({"type":ty}), None).unwrap();
        let n = 1_000_000;
        let t = Instant::now();
        for i in 0..n {
            let mut ctx = EvalContext::at_zoom(12.).with_feature(&feats[i % feats.len()]);
            ctx.set_feature_state(&*st);
            std::hint::black_box(x.evaluate(&ctx));
        }
        println!("{:>6.1} ns  {:?}  {e}", t.elapsed().as_nanos() as f64 / n as f64, backend(&x));
    }
}
