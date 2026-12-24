//! Expression and filter scan costs as the camera moves.
#[path = "support/timing.rs"]
mod timing;

use ml_style_vm::{
    Environment, EvalContext, Feature, Properties, Value, compile_expression, compile_filter, plan::FilterPlan,
};
use serde_json::json;
use std::hint::black_box;
use std::sync::Arc;
use timing::{now, report};

fn median(mut times: [f64; 9]) -> f64 {
    times.sort_by(f64::total_cmp);
    times[4]
}

fn filter_intervals(features: &[Feature]) {
    // Each stop activates another group of filters. A display zoom of 16
    // also exercises the separate tile zoom used for overzoomed data.
    let filters: Vec<_> = (0..32)
        .map(|kind| {
            let input = json!(["step", ["zoom"], false, 10 + kind % 5, ["==", ["get", "kind"], kind]]);
            Arc::new(compile_filter(&input, None).unwrap())
        })
        .collect();
    for count in [1, 4, 5] {
        let plan = FilterPlan::new(&filters);
        let envs: Vec<_> = (0..count).map(|i| Environment::at_zoom(16.).with_filter_zoom(14. - i as f64)).collect();
        let mut out = [false; 32];
        // Warm the cache in traversal order and check each decision before timing.
        for (i, env) in envs.iter().enumerate() {
            let zoom = 14. - i as f64;
            let mut scan = plan.scan(env);
            assert!(scan.zoom_range().contains(&zoom));
            for feature in features {
                let ctx = EvalContext::at_zoom(zoom).with_feature(feature);
                scan.evaluate(feature, &mut out).unwrap();
                for (filter, actual) in filters.iter().zip(out) {
                    assert_eq!(actual, matches!(filter.evaluate(&ctx), Value::Bool(true)));
                }
            }
        }
        // A multiple of every cycle length keeps the cache state stable between rounds.
        const SCANS: usize = 400;
        let mut times = [[0.; 2]; 9];
        for (round, pair) in times.iter_mut().enumerate() {
            for j in 0..2 {
                let mode = (round + j) % 2;
                let start = now();
                for env in envs.iter().cycle().take(SCANS) {
                    let mut scan = plan.scan(env);
                    if mode == 1 {
                        for feature in features {
                            scan.evaluate(feature, &mut out).unwrap();
                            black_box(&out);
                        }
                    }
                    black_box(scan);
                }
                pair[mode] = (now() - start) * 1000. / SCANS as f64;
            }
        }
        let [setup, total] = [0, 1].map(|mode| median(times.map(|pair| pair[mode])));
        report(&format!(
            "filter intervals={count}: scan {setup:.3} us, scan + {} features {total:.3} us",
            features.len()
        ));
    }
}

#[cfg_attr(target_arch = "wasm32", unsafe(no_mangle))]
pub extern "C" fn run_benchmarks() {
    let labels: Vec<_> = (0..32).collect();
    let base = json!(["match", ["get", "kind"], labels, ["number", ["get", "width"]], -0.0]);
    let input = json!([
        "interpolate",
        ["exponential", 1.2],
        ["zoom"],
        4,
        ["*", 0.5, base],
        9,
        base,
        12,
        ["*", 3.2, base],
        16,
        ["*", 9, base],
        20,
        ["*", 72, base]
    ]);
    let expr = compile_expression(&input, &json!({"type":"number"}), None).unwrap();
    let features: Vec<_> = (0..40)
        .map(|i| {
            let Value::Object(props) = Value::from_json(&json!({"kind":i,"width":i as f64 * 1.25})) else {
                unreachable!()
            };
            Feature::new(Properties::Object(props))
        })
        .collect();

    // Start with distinct, unprepared expressions. Keep parsing and destruction outside the timer.
    let cold = median(std::array::from_fn(|_| {
        let fresh = vec![expr.clone(); 64];
        let mut plans = Vec::with_capacity(fresh.len());
        let ctx = EvalContext::at_zoom(14.25).with_feature(&features[0]);
        let start = now();
        plans.extend(fresh.iter().map(|e| {
            let mut scan = e.scan();
            black_box(scan.evaluate(&ctx));
            scan
        }));
        let elapsed = now() - start;
        elapsed * 1000. / black_box(plans).len() as f64
    }));
    report(&format!("first scan + evaluation: {cold:.2} us"));
    let mut seed = 7u32;
    for name in ["fixed", "continuous", "random"] {
        let zooms: Vec<_> = (0..1024)
            .map(|i| match name {
                "fixed" => 14.25,
                "continuous" => 4.01 + i as f64 * 15.98 / 1024.,
                _ => {
                    seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                    4.01 + seed as f64 / u32::MAX as f64 * 15.98
                }
            })
            .collect();
        let mut ctx = EvalContext::default();
        let mut output = vec![0; zooms.len()];
        let mut scan = expr.scan();
        let mut run = |mode, out: &mut [u64]| {
            for (i, &zoom) in zooms.iter().enumerate() {
                ctx.set_feature(&features[i % features.len()]);
                ctx.set_zoom(zoom);
                let v = match mode {
                    0 => expr.evaluate(&ctx),
                    1 => scan.evaluate(&ctx),
                    _ => expr.scan().evaluate(&ctx),
                };
                out[i] = v.as_f64().unwrap().to_bits();
            }
            black_box(out);
        };
        run(0, &mut output);
        let expected = output.clone();
        run(1, &mut output);
        assert_eq!(expected, output);
        run(2, &mut output);
        assert_eq!(expected, output);
        let mut times = [[0.; 3]; 9];
        for (i, round) in times.iter_mut().enumerate() {
            for j in 0..3 {
                let mode = (i + j) % 3;
                let start = now();
                run(mode, &mut output);
                round[mode] = (now() - start) * 1e6 / zooms.len() as f64;
            }
        }
        let [ordinary, reused, fresh] = std::array::from_fn(|mode| median(times.map(|round| round[mode])));
        report(&format!("{name}: evaluate {ordinary:.1} ns, reused scan {reused:.1} ns, fresh scan {fresh:.1} ns"));
    }
    filter_intervals(&features);
}

fn main() {
    #[cfg(not(target_arch = "wasm32"))]
    if std::env::args().any(|arg| arg == "--bench") {
        run_benchmarks();
    }
}
