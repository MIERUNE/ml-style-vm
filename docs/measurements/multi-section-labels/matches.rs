use ml_style_vm::compile_expression;
use serde_json::{Value, json};
use std::{hint::black_box, time::Instant};

fn main() {
    for n in [12, 96, 4096] {
        for strings in [false, true] {
            let kind = if strings { "string" } else { "number" };
            let labels: Vec<_> = (0..n).map(|i| if strings { json!(format!("k{i:04}")) } else { json!(i) }).collect();
            for order in ["sorted", "reverse", "last", "mixed", "shuffle", "multi"] {
                let mut keys = labels.clone();
                match order {
                    "reverse" => keys.reverse(),
                    "last" => keys.rotate_left(1),
                    "mixed" => {
                        for i in 0..n {
                            keys[i] = labels[(5 * i + 3) % n].clone();
                        }
                    }
                    "shuffle" | "multi" => {
                        let mut state = 884991u32;
                        for i in (1..n).rev() {
                            state = state.wrapping_mul(1664525).wrapping_add(1013904223);
                            let j = (u64::from(state) * (i as u64 + 1)) >> 32;
                            keys.swap(i, j as usize);
                        }
                    }
                    _ => {}
                }
                let input = if order == "multi" {
                    let mut args = vec![json!("match"), json!(["get", "k"])];
                    for (i, group) in keys.chunks(n.div_ceil(16)).enumerate() {
                        args.extend([json!(group), json!(i + 1)]);
                    }
                    args.push(json!(0));
                    Value::Array(args)
                } else {
                    json!(["match", ["get", "k"], keys, 1, 0])
                };
                let passes = 1 + 8192 / n;
                let mut samples = vec![];
                for round in 0..16 {
                    let t = Instant::now();
                    for _ in 0..passes {
                        black_box(compile_expression(black_box(&input), &Value::Null, None).unwrap());
                    }
                    if round >= 5 {
                        samples.push(t.elapsed().as_nanos() as f64 / passes as f64);
                    }
                }
                samples.sort_by(f64::total_cmp);
                println!("{kind} {n} {order} {:.1}", samples[5]);
            }
        }
    }
}
