//! Per-feature cost of feature-state paint updates vs the same logic through global-state.
//! Usage: cargo run --release --example p2state -- TILE.mvt [SOURCE_LAYER]
#[path = "../benches/support/mvt.rs"]
mod mvt;
use ml_style_vm::{EvalContext, GlobalState, Object, Value, plan::PropertyPlan, style::Style};
use serde_json::{Value as J, json};
use std::{hint::black_box, time::Instant};

fn style(state: &str) -> J {
    let s = |on: J, off: J| match state {
        "none" => off,
        k => json!(["case", ["boolean", [k, "hover"], false], on, off]),
    };
    json!({"version": 8, "sources": {"o": {"type": "vector", "tiles": ["x"]}},
        "layers": [{"id": "l", "type": "line", "source": "o", "source-layer": "L",
        "paint": {
            "line-color": s(json!("#ff0000"), json!(["match", ["get", "class"], "motorway", "#e892a2", "trunk", "#f9b29c", "primary", "#fcd6a4", "#ffffff"])),
            "line-opacity": s(json!(1), json!(0.6)),
            "line-width": ["interpolate", ["exponential", 1.2], ["zoom"], 10, s(json!(4), json!(1)), 16, s(json!(12), json!(3))]
        }}]})
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let tile = mvt::Input::decode(&std::fs::read(&args[1]).unwrap(), "o".into(), 14.);
    let name = args.get(2).map(String::as_str).unwrap_or("transportation");
    let features = &tile.layers[name];
    let mut hover = Object::new();
    hover.insert("hover".into(), Value::Bool(true));
    let empty = Object::new();
    let gs = GlobalState::from_values(&json!({"hover": false})).unwrap();
    let variants = ["feature-state", "global-state", "none"];
    let styles: Vec<Style> = variants.iter().map(|v| Style::parse_lenient(style(v))).collect();
    let plans: Vec<PropertyPlan> = styles.iter().map(|s| {
        let l = &s.layers()[0];
        for k in ["line-color", "line-opacity", "line-width"] { eprintln!("{k}: {:?}", l.paint(k).as_expression().map(|e| e.explain().execution)); }
        PropertyPlan::new(["line-color", "line-opacity", "line-width"].map(|k| l.paint(k)))
    }).collect();
    let ctx0 = EvalContext::at_zoom(14.);
    let env_plain = ctx0.environment().clone();
    let env_gs = env_plain.clone().with_global_state(gs);
    // Check equal outputs: feature-state without hover == global-state(hover=false) == no state.
    {
        let mut a = plans[0].scan(&env_plain);
        let mut b = plans[1].scan(&env_gs);
        for f in features {
            let x: Vec<J> = a.evaluate_with_state(f, &empty).iter().map(Value::to_json).collect();
            let y: Vec<J> = b.evaluate(f).iter().map(Value::to_json).collect();
            assert_eq!(x, y);
            let mut c = plans[2].scan(&env_plain);
            let z: Vec<J> = c.evaluate(f).iter().map(Value::to_json).collect();
            assert_eq!(x, z);
        }
    }
    let n = features.len();
    let reps = (200_000 / n).max(1);
    let mut samples: Vec<[f64; 5]> = vec![];
    for round in 0..41 {
        let mut s = [0.0; 5];
        let order: [usize; 5] = if round % 2 == 0 { [0, 1, 2, 3, 4] } else { [4, 3, 2, 1, 0] };
        for &v in &order {
            let t = Instant::now();
            for _ in 0..reps {
                match v {
                    0 => { let mut sc = plans[0].scan(&env_plain); for f in features { black_box(sc.evaluate_with_state(f, &hover)); } }
                    1 => { let mut sc = plans[0].scan(&env_plain); for f in features { black_box(sc.evaluate_with_state(f, &empty)); } }
                    2 => { let mut sc = plans[1].scan(&env_gs); for f in features { black_box(sc.evaluate(f)); } }
                    3 => { let mut sc = plans[2].scan(&env_plain); for f in features { black_box(sc.evaluate(f)); } }
                    _ => { for _ in 0..n { black_box(plans[0].scan(&env_plain)); } }
                }
            }
            s[v] = t.elapsed().as_secs_f64() * 1e9 / (reps * n) as f64;
        }
        if round >= 5 { samples.push(s); }
    }
    let med = |i: usize| { let mut v: Vec<f64> = samples.iter().map(|s| s[i]).collect(); v.sort_by(f64::total_cmp); v[v.len() / 2] };
    let ratio = |i: usize, j: usize| { let mut v: Vec<f64> = samples.iter().map(|s| s[i] / s[j]).collect(); v.sort_by(f64::total_cmp); v[v.len() / 2] };
    println!("features {n} ({name}), reps {reps}, rounds {}", samples.len());
    println!("ns/feature: feature-state hover {:.1} | feature-state empty {:.1} | global-state=false {:.1} | no state {:.1} | scan creation {:.1} ns/scan",
        med(0), med(1), med(2), med(3), med(4));
    println!("paired ratio fs-empty/global-state {:.2}, fs-empty/none {:.2}, fs-hover/none {:.2}", ratio(1, 2), ratio(1, 3), ratio(0, 3));
}
