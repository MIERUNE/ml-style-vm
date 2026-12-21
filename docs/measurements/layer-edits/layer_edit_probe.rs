use ml_style_vm::style::{CompiledLayers, LayerEdit, LayerEditor, StyleCompiler};
use serde_json::{Value as J, json};
use std::{env, fs, hint::black_box, time::Instant};

fn main() {
    let assets = env::args().nth(1).expect("directory containing liberty.json and americana.json");
    println!("style,layers,ops,fresh_layers_us,whole_document_cached_us,single_us,batch_us");
    for (name, first) in [("liberty", "road_path_pedestrian"), ("americana", "road_label")] {
        let mut doc: J = serde_json::from_slice(&fs::read(format!("{assets}/{name}.json")).unwrap()).unwrap();
        doc["sources"] = json!({"openmaptiles":{"type":"vector","maxzoom":14,
            "tiles":["https://tiles.openstreetmap.us/vector/openmaptiles/{z}/{x}/{y}.mvt"]}});
        let layers = doc["layers"].as_array_mut().unwrap();
        layers.retain(|l| l["source"] != "dem");
        let mut ids = vec![first.to_owned()];
        ids.extend(
            layers
                .iter()
                .filter_map(|l| {
                    let id = l["id"].as_str()?;
                    (id != first
                        && id.starts_with("road_")
                        && l["type"] == "line"
                        && l["minzoom"].as_f64().unwrap_or(0.) <= 14.
                        && l["maxzoom"].as_f64().unwrap_or(25.) > 14.)
                        .then(|| id.to_owned())
                })
                .take(7),
        );
        assert_eq!(ids.len(), 8);
        for n in [1, 8] {
            let states = [false, true].map(|hidden| {
                let mut style = doc.clone();
                let mut edits = Vec::new();
                for id in &ids[..n] {
                    let l = style["layers"].as_array_mut().unwrap().iter_mut().find(|l| l["id"] == *id).unwrap();
                    let value = json!(if hidden { "none" } else { "visible" });
                    l["layout"]["visibility"] = value.clone();
                    if hidden {
                        l["filter"] = json!(false);
                        l["minzoom"] = json!(15.0);
                        l["maxzoom"] = json!(24.0);
                    }
                    edits.push(LayerEdit::Layout { id, property: "visibility", value });
                    edits.push(LayerEdit::Filter { id, filter: l["filter"].clone() });
                    let min = l["minzoom"].as_f64();
                    let max = l["maxzoom"].as_f64();
                    if min.is_some() {
                        l["minzoom"] = json!(min)
                    }
                    if max.is_some() {
                        l["maxzoom"] = json!(max)
                    }
                    edits.push(LayerEdit::ZoomRange { id, min, max });
                }
                (style, edits)
            });
            let mut compiler = StyleCompiler::new();
            drop(compiler.compile(&states[0].0));
            let mut single = LayerEditor::new(&states[0].0).unwrap();
            let mut batch = single.clone();
            let mut times = [const { Vec::new() }; 4];
            for i in 0..52 {
                let (style, edits) = &states[(i + 1) % 2];
                for k in 0..4 {
                    let mode = (k + i / 2) % 4;
                    let input = edits.clone();
                    let start = Instant::now();
                    match mode {
                        0 => drop(black_box(CompiledLayers::compile(style))),
                        1 => drop(black_box(compiler.compile(style))),
                        2 => {
                            for edit in input {
                                drop(black_box(single.apply_edits([edit]).unwrap()));
                            }
                        }
                        _ => drop(black_box(batch.apply_edits(input).unwrap())),
                    }
                    let us = start.elapsed().as_secs_f64() * 1e6;
                    if i >= 12 {
                        times[mode].push(us);
                    }
                }
                if i < 2 {
                    let expected = CompiledLayers::compile(style).0;
                    for editor in [&single, &batch] {
                        assert_eq!(editor.layers().len(), expected.len());
                        for (a, b) in editor.layers().iter().zip(&expected) {
                            assert_eq!(a.layout_group_index(), b.layout_group_index(), "{}", a.id());
                            assert_eq!(a.layout_zoom_group_index(), b.layout_zoom_group_index(), "{}", a.id());
                        }
                    }
                }
            }
            let [fresh, whole, single, batch] = times.map(|mut t| {
                t.sort_unstable_by(f64::total_cmp);
                (t[19] + t[20]) * 0.5
            });
            println!("{name},{n},{},{fresh:.1},{whole:.1},{single:.1},{batch:.1}", n * 3);
        }
    }
}
