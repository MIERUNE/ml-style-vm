//! Measure an opacity edit with an unrelated color declaration on the same layer.
use ml_style_vm::style::{LayerEditor, Paint};
use serde_json::{Value as Json, json};
use std::{hint::black_box, time::Instant};

fn main() {
    for branches in [0, 12, 256] {
        let color = if branches == 0 {
            json!("red")
        } else {
            let mut expr = vec![json!("match"), json!(["get", "zone"])];
            for n in 0..branches {
                expr.extend([json!(n), json!(format!("#{n:02x}11cc"))]);
            }
            expr.push(json!("blue"));
            Json::Array(expr)
        };
        for state in [false, true] {
            let opacity = if state { json!(["global-state", "alpha"]) } else { json!(0.5) };
            let mut editor = LayerEditor::new(&json!({"version":8,"state":{"alpha":{"default":0.5}},
                "layers":[{"id":"p","type":"fill","source":"s","paint":{
                    "fill-color":color, "fill-opacity":opacity
                }}]
            }))
            .unwrap();
            let mut samples = Vec::new();
            for round in 0..24 {
                let start = Instant::now();
                for i in 0..100 {
                    let v = if i % 2 == 0 { 0.75 } else { 0.5 };
                    let changes = if state {
                        editor.set_state_default("alpha", v)
                    } else {
                        editor.set_paint_property("p", Paint::FillOpacity, v)
                    }
                    .unwrap();
                    assert!(changes.changed_paint_properties(0).eq(["fill-opacity"]));
                    black_box(&editor);
                }
                if round >= 3 {
                    samples.push(start.elapsed() / 100);
                }
            }
            samples.sort_unstable();
            println!("branches={branches} state={state} {:?}", samples[10]);
        }
    }
}
