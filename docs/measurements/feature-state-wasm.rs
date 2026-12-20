// Append to benches/evaluate.rs (base and head) to time feature-state reads under Wasm.

fn feature_state_case(name: &str, ty: &str, expr: &Json, data: &[Feature], state: &Json) {
    let Value::Object(st) = Value::from_json(state) else { unreachable!() };
    let e = compile_expression(expr, &json!({"type": ty}), None).unwrap();
    let mut runs = [0.; ROUNDS];
    for round in 0..=ROUNDS {
        let start = now();
        for k in 0..CALLS {
            let mut ctx = context(data, k);
            ctx.set_feature_state(&*st);
            black_box(e.evaluate(black_box(&ctx)));
        }
        if round > 0 {
            runs[round - 1] = now() - start;
        }
    }
    report(&format!("fs {name:<12} {:>8.2} ns/call", median(runs) * 1e6 / CALLS as f64));
}

#[cfg_attr(target_arch = "wasm32", unsafe(no_mangle))]
pub extern "C" fn run_feature_state() {
    let data = features(false);
    let width = json!(["case", ["boolean", ["feature-state", "hover"], false],
        ["*", 2, ["number", ["get", "rank"]]], ["number", ["get", "rank"]]]);
    let color = json!(["case", ["==", ["feature-state", "mode"], "on"], "#f00", "#00f"]);
    let opacity = json!(["interpolate", ["linear"], ["zoom"], 8, 0.2, 16,
        ["case", ["boolean", ["feature-state", "hover"], false], 1, 0.6]]);
    for state in [json!({"hover": false, "mode": "on"}), json!({"hover": true}), json!({})] {
        let tag = if state.get("hover") == Some(&json!(true)) { "on" } else if state.as_object().unwrap().is_empty() { "empty" } else { "off" };
        feature_state_case(&format!("width/{tag}"), "number", &width, &data, &state);
        feature_state_case(&format!("color/{tag}"), "color", &color, &data, &state);
        feature_state_case(&format!("opacity/{tag}"), "number", &opacity, &data, &state);
    }
}
