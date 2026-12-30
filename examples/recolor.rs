//! Compare full color evaluation and reusing class indices across a palette edit.
//! Run with `cargo run --locked --release --example recolor`.
use ml_style_vm::{
    Environment, Feature, Properties, Value,
    plan::{PaintColumn, PaintScan},
    style::{LayerEditor, Paint},
};
use serde_json::{Value as Json, json};
use std::{hint::black_box, time::Instant};

fn main() {
    let features: Vec<_> = (0..100_000)
        .map(|i: usize| {
            let Value::Object(props) = Value::from_json(&json!({
                "zone": format!("z{}", i * 31 % 12), "area": (i % 10007 * 104729 % 10007) as f64 / 10.
            })) else {
                unreachable!()
            };
            Feature::new(Properties::Object(props)).with_id(Value::Number(i as f64))
        })
        .collect();

    for kind in ["match", "step"] {
        let expression = |shift: usize| {
            let color = |k: usize| json!(format!("#{:02x}11cc", k * 20 + shift));
            let mut e = vec![json!(kind)];
            if kind == "match" {
                e.push(json!(["get", "zone"]));
                for k in 0..11 {
                    e.extend([json!(format!("z{k}")), color(k)]);
                }
                e.push(color(11));
            } else {
                e.extend([json!(["get", "area"]), color(0)]);
                for k in 1..12 {
                    e.extend([json!(k * 83), color(k)]);
                }
            }
            Json::Array(e)
        };
        let mut editor = LayerEditor::new(&json!({"version":8,
            "layers":[{"id":"p","type":"fill","source":"s","paint":{"fill-color":expression(0)}}]
        }))
        .unwrap();
        let old = editor.layers()[0].paint(Paint::FillColor).color_classification().unwrap();
        let mut indices = vec![0u8; features.len()];
        for (out, f) in indices.iter_mut().zip(&features) {
            *out = u8::try_from(old.classify(f)).unwrap();
        }
        let change = editor.set_paint_property("p", Paint::FillColor, expression(8)).unwrap();
        assert!(change.changed_paint_properties(0).eq(["fill-color"]));
        let layer = &editor.layers()[0];
        let next = layer.paint(Paint::FillColor).color_classification().unwrap();
        assert!(old.same_classes(&next));
        let table: Vec<_> = next.palette().iter().map(|c| c.premultiplied_rgba().map(|x| x as f32)).collect();
        let plan = layer.property_plan([Paint::FillColor]);
        let env = Environment::at_zoom(12.);
        let mut buffers = vec![vec![[[0f32; 4]; 1]; features.len()]; 4];
        let mut fresh = vec![0u8; features.len()];
        let mut times = [Vec::new(), Vec::new(), Vec::new(), Vec::new()];
        for round in 0..24 {
            for i in 0..4 {
                let method = (i + round) % 4;
                let out = &mut buffers[method];
                let start = Instant::now();
                match method {
                    0 => {
                        let mut scan = plan.scan(&env);
                        for (dest, f) in out.iter_mut().zip(&features) {
                            dest[0] =
                                scan.evaluate(f).unwrap()[0].as_color().unwrap().premultiplied_rgba().map(|v| v as f32);
                        }
                    }
                    1 => PaintScan::<1>::new(&plan, &env)
                        .unwrap()
                        .write(features.iter().map(|f| (f, None)), &mut [PaintColumn::Color(out)])
                        .unwrap(),
                    2 => {
                        for ((dest, index), f) in out.iter_mut().zip(&mut fresh).zip(&features) {
                            *index = u8::try_from(next.classify(f)).unwrap();
                            dest[0] = table[*index as usize];
                        }
                    }
                    _ => {
                        for (dest, &class) in out.iter_mut().zip(&indices) {
                            dest[0] = table[class as usize];
                        }
                    }
                }
                black_box(out);
                if round >= 3 {
                    times[method].push(start.elapsed());
                }
            }
            assert_eq!(buffers[0], buffers[1]);
            assert_eq!(buffers[0], buffers[2]);
            assert_eq!(buffers[0], buffers[3]);
            assert_eq!(indices, fresh);
        }
        let medians = times.map(|mut samples| {
            samples.sort_unstable();
            samples[10]
        });
        println!("{kind} (scan, columns, classify + palette, palette) {medians:?}");
    }
}
