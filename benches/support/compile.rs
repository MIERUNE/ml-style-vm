use ml_style_vm::style::{CompiledLayers, Style, optimize};
use serde_json::{Value, json};
use std::{hint::black_box, time::Instant};
#[path = "ci.rs"]
mod ci;

fn measure(name: &str, style: &Value) {
    let mut times = Vec::new();
    for _ in 0..11 {
        let input = style.clone();
        let start = Instant::now();
        let document = Style::parse_lenient(input);
        let parsed = start.elapsed();
        black_box(&document);
        let start = Instant::now();

        let layers = CompiledLayers::compile(style);
        let compiled = start.elapsed();
        black_box(&layers);
        let mut input = style.clone();
        let start = Instant::now();
        black_box(optimize(&mut input));
        let optimized = start.elapsed();
        black_box(&input);
        let input = style.clone();
        let start = Instant::now();
        let checked = Style::parse(&input);
        times.push((parsed, compiled, optimized, start.elapsed()));
        black_box(&checked);
    }
    times.sort_unstable_by_key(|t| t.0);
    let parsed = times[5].0;
    times.sort_unstable_by_key(|t| t.1);
    let layers = style["layers"].as_array().map_or(0, Vec::len);
    let compiled = times[5].1;
    times.sort_unstable_by_key(|t| t.2);
    let optimized = times[5].2;
    times.sort_unstable_by_key(|t| t.3);
    let checked = times[5].3;
    if ci::SAMPLING {
        ci::record(&format!("{name}/{layers}/validated_parse"), checked.as_secs_f64() * 1e9);
        ci::record(&format!("{name}/{layers}/optimize"), optimized.as_secs_f64() * 1e9);
        ci::record(&format!("{name}/{layers}/parse"), parsed.as_secs_f64() * 1e9);
        ci::record(&format!("{name}/{layers}/compile"), compiled.as_secs_f64() * 1e9);
    } else {
        println!(
            "{name} ({layers} layers): Style::parse_lenient {parsed:?}, Style::parse {checked:?}, CompiledLayers::compile {compiled:?}, optimize {optimized:?}"
        );
    }
}

fn measure_let(count: usize) {
    let mut bindings = vec![json!("let")];
    let mut sum = vec![json!("+")];
    for i in 0..count {
        let name = format!("v{i}");
        bindings.extend([json!(name), json!(["+", ["number", ["get", "x"], 0], i])]);
        sum.push(json!(["var", name]));
    }
    let spec = json!({"type": "number"});
    for (case, body) in [("all", Value::Array(sum)), ("first", json!(["var", "v0"]))] {
        let mut input = bindings.clone();
        input.push(body);
        let input = Value::Array(input);
        let compile = || ml_style_vm::compile_expression(black_box(&input), &spec, None).unwrap();
        black_box(compile());
        // Average several short compilations per sample. Exclude expression destruction.
        let calls = (128 / count).max(1);
        let mut times = [0.0; 11];
        for time in &mut times {
            for _ in 0..calls {
                let start = Instant::now();
                let expr = black_box(compile());
                *time += start.elapsed().as_secs_f64() * 1e9;
                drop(expr);
            }
            *time /= calls as f64;
        }
        times.sort_unstable_by(f64::total_cmp);
        if ci::SAMPLING {
            ci::record(&format!("let/{count}/{case}"), times[5]);
        } else {
            println!("let ({count} bindings, {case}) {:.0} ns/compile", times[5]);
        }
    }
}

pub fn run(paths: impl Iterator<Item = String>) -> Result<(), Box<dyn std::error::Error>> {
    for path in paths {
        measure(&path, &serde_json::from_slice(&std::fs::read(&path)?)?);
    }
    for count in [64, 256, 1024] {
        let layers: Vec<_> = (0..count)
            .map(|i| {
                json!({
                    "id": i.to_string(), "type": "line", "source": "roads", "source-layer": "network",
                    "filter": ["==", ["get", "class"], i]
                })
            })
            .collect();
        let mut style =
            json!({"version": 8, "sources":{"roads":{"type":"vector","url":"local://roads"}}, "layers": layers});
        measure("distinct filters", &style);
        for (i, layer) in style["layers"].as_array_mut().unwrap().iter_mut().enumerate() {
            layer["filter"][2] = json!(i % 16);
        }
        measure("16 shared filters", &style);
    }
    for count in [4, 64, 256, 1024] {
        measure_let(count);
    }
    Ok(())
}
