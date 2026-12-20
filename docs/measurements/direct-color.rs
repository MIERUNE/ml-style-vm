// Run as a release example. See direct-color.md.
use ml_style_vm::{EvalContext, Value, compile_expression};
use serde_json::json;
use std::{hint::black_box, time::Instant};

fn ns(mut sample: impl FnMut(f64) -> ml_style_vm::color::Color) -> f64 {
    let start = Instant::now();
    for _ in 0..128 {
        for i in 0..1024 {
            black_box(sample(black_box(i as f64 / 1023.)));
        }
    }
    start.elapsed().as_secs_f64() * 1e9 / (128. * 1024.)
}

fn main() {
    for op in ["interpolate", "interpolate-lab", "interpolate-hcl", "interpolate-oklab", "interpolate-oklch"] {
        let expr = compile_expression(
            &json!([
                op,
                ["linear"],
                ["zoom"],
                0,
                "#ff000000",
                0.2,
                "#52bb8a",
                0.5,
                "#0044ee80",
                0.8,
                "#eee",
                1,
                "#fe4278"
            ]),
            &json!({"type":"color"}),
            None,
        )
        .unwrap();
        let mut ctx = EvalContext::default();
        let mut run = |direct| {
            if direct {
                ns(|z| {
                    ctx.set_zoom(z);
                    expr.evaluate_color(&ctx).unwrap()
                })
            } else {
                ns(|z| {
                    ctx.set_zoom(z);
                    let Value::Color(c) = expr.evaluate(&ctx) else { panic!() };
                    *c
                })
            }
        };
        run(true);
        run(false);
        for i in 0..20 {
            let first = i % 2 == 0;
            let a = run(first);
            let b = run(!first);
            let (old, new) = if first { (b, a) } else { (a, b) };
            println!("{op} {old} {new}");
        }
    }
}
