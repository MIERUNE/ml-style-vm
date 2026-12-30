//! Time a theme switch after classifying one million features.
use ml_style_vm::{
    Environment, Feature, GlobalState, Properties, Value,
    plan::{PaintColumn, PaintScan},
    style::{CompiledLayers, Paint},
};
use serde_json::{Value as Json, json};
use std::{hint::black_box, time::Instant};

fn main() {
    let features: Vec<_> = (0..1_000_000)
        .map(|i| {
            let Value::Object(props) = Value::from_json(&json!({"zone": i * 7 % 12})) else { unreachable!() };
            Feature::new(Properties::Object(props))
        })
        .collect();
    let mut defaults = json!({});
    let mut overrides = json!({});
    for i in 0..12 {
        defaults[format!("c{i}")] = json!({"default":format!("#11{:02x}77", i * 20)});
        overrides[format!("c{i}")] = json!(format!("#cc{:02x}88", i * 20));
    }
    let themes = [GlobalState::default(), GlobalState::from_values(&overrides).unwrap()];
    for kind in ["match", "step"] {
        let mut expr = vec![json!(kind), json!(["get", "zone"])];
        for i in 0..12 {
            if (kind == "match" && i != 11) || (kind == "step" && i != 0) {
                expr.push(json!(i));
            }
            expr.push(json!(["global-state", format!("c{i}")]));
        }
        let (layers, errors) = CompiledLayers::compile(&json!({"version":8,"state":defaults,
            "layers":[{"id":"p","type":"fill","source":"s","paint":{"fill-color":Json::Array(expr)}}]
        }));
        assert!(errors.is_empty(), "{errors:?}");
        let prop = layers[0].paint(Paint::FillColor);
        let plan = layers[0].property_plan([Paint::FillColor]);
        let original = prop.color_classification().unwrap();
        let mut indices = vec![0u8; features.len()];
        let start = Instant::now();
        for (id, f) in indices.iter_mut().zip(&features) {
            *id = u8::try_from(original.classify(f)).unwrap();
        }
        let initial = start.elapsed();
        let mut rows = vec![[[0f32; 4]; 1]; features.len()];
        let mut expanded = rows.clone();
        let mut times = [vec![], vec![], vec![]];
        for i in 0..14 {
            let theme = &themes[i % 2];
            let env = Environment::at_zoom(12.).with_global_state(theme.clone());
            for j in 0..2 {
                let start = Instant::now();
                if (i / 2 + j) % 2 == 0 {
                    PaintScan::<1>::new(&plan, &env)
                        .unwrap()
                        .write(features.iter().map(|f| (f, None)), &mut [PaintColumn::Color(&mut rows)])
                        .unwrap();
                    if i >= 2 {
                        times[0].push(start.elapsed());
                    }
                } else {
                    let next = prop.color_classification_with_state(black_box(theme)).unwrap();
                    assert!(original.same_classes(&next));
                    let table: Vec<_> =
                        next.palette().iter().map(|c| c.premultiplied_rgba().map(|x| x as f32)).collect();
                    let palette = start.elapsed();
                    for (out, &id) in expanded.iter_mut().zip(&indices) {
                        out[0] = table[id as usize];
                    }
                    let total = start.elapsed();
                    if i >= 2 {
                        times[1].push(palette);
                        times[2].push(total);
                    }
                }
            }
            assert_eq!(rows, expanded);
        }
        let medians = times.map(|mut t| {
            t.sort_unstable();
            (t[5] + t[6]) / 2
        });
        println!("{kind} initial {initial:?}, [scan, palette, palette + expand] {medians:?}");
    }
}
