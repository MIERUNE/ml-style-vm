//! Retained per-layer matches through Matcher, FilterGroup and LayerPlan::filters_only.
//! See filter-entry-points.md for the commands.
// Copy to examples/ before building. The path is relative to that directory.
#[path = "../benches/support/mvt.rs"]
mod mvt;

use ml_style_vm::{
    Environment, EvalContext, Feature, GeometryType, Properties, internal_testing::Matcher, plan::LayerPlan,
    style::CompiledLayers,
};
use std::hint::black_box;
use std::time::Instant;

const WARMUP: usize = 20;
const ROUNDS: usize = 101;
const REPEAT: usize = 20;

fn parts(f: &Feature) -> (&Properties, GeometryType) {
    (&f.properties, f.geometry_type.unwrap())
}

fn median(mut v: Vec<f64>) -> f64 {
    v.sort_by(f64::total_cmp);
    v[v.len() / 2]
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    assert!(args.len() == 4, "ZOOM SOURCE TILE STYLE");
    let tile = mvt::Input::decode(&std::fs::read(&args[2]).unwrap(), args[1].clone(), args[0].parse().unwrap());
    let style: serde_json::Value = serde_json::from_slice(&std::fs::read(&args[3]).unwrap()).unwrap();
    let (layers, _) = CompiledLayers::compile(&style);
    let env = Environment::at_zoom(tile.zoom);
    let ctx = EvalContext::from(&env);
    let groups = layers.filter_groups();
    println!("| Source layer | Features | Layers | Matcher | FilterGroup | filters_only |");
    println!("| --- | ---: | ---: | ---: | ---: | ---: |");
    let mut totals = [0.; 3];
    for (name, features) in &tile.layers {
        // The visible members of one filter group, as a renderer would evaluate them.
        let idx: Vec<usize> = (0..layers.len())
            .filter(|&i| {
                let l = &layers[i];
                l.source() == Some(tile.source.as_str())
                    && l.source_layer() == Some(name.as_str())
                    && !l.is_hidden(&ctx)
                    && groups[i].is_some()
            })
            .collect();
        if idx.is_empty() || features.is_empty() {
            continue;
        }
        let members: Vec<_> = idx.iter().map(|&i| &layers[i]).collect();
        let handles: Vec<_> = idx.iter().map(|&i| groups[i].as_ref().unwrap()).collect();
        let matcher = Matcher::new(members.iter().copied()).unwrap();
        let plan = LayerPlan::filters_only(members.iter().copied());
        let run = |mode: usize| -> usize {
            match mode {
                0 => {
                    let m = matcher.scan(&env).evaluate_many(features, parts);
                    (0..members.len()).map(|i| m.features(i).len()).sum()
                }
                1 => {
                    let m = handles[0].evaluate_many(&env, features, parts);
                    handles.iter().map(|h| m.features_for(h).len()).sum()
                }
                _ => {
                    let mut by: Vec<Vec<usize>> = vec![Vec::new(); members.len()];
                    plan.scan(&env).evaluate_many(features, |f, l, _| by[l].push(f)).unwrap();
                    by.iter().map(Vec::len).sum()
                }
            }
        };
        let expected = run(0);
        assert_eq!(run(1), expected, "{name}: FilterGroup");
        assert_eq!(run(2), expected, "{name}: filters_only");
        let mut samples = [Vec::new(), Vec::new(), Vec::new()];
        for round in 0..WARMUP + ROUNDS {
            for j in 0..3 {
                let mode = (round + j) % 3;
                let start = Instant::now();
                for _ in 0..REPEAT {
                    black_box(run(mode));
                }
                if round >= WARMUP {
                    samples[mode].push(start.elapsed().as_secs_f64() * 1e6 / REPEAT as f64);
                }
            }
        }
        let us = samples.map(median);
        for (t, v) in totals.iter_mut().zip(us) {
            *t += v;
        }
        println!(
            "| {name} | {} | {} | {:.1} µs | {:.1} µs | {:.1} µs |",
            features.len(),
            members.len(),
            us[0],
            us[1],
            us[2]
        );
    }
    println!("| Total | | | {:.1} µs | {:.1} µs | {:.1} µs |", totals[0], totals[1], totals[2]);
}
