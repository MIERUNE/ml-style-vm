//! Replay the vertex ranges recorded by GL JS. The renderer owns ID lookup
//! and vertex storage. The VM evaluates the rows supplied by that renderer.
use super::{fixture_feature, mvt, oracle, paint, workers};
use ml_style_vm::{GeometryType, Value, analysis::PropertyKeys};
use serde_json::{Value as Json, json};
use std::{collections::BTreeMap, env};

const INPUT: &str = include_str!("../compatibility/line-bucket.json");
const EXPECTED: &str = include_str!("../compatibility/line-bucket.expected.json");

fn affected(keys: &PropertyKeys, before: &Json, after: &Json) -> bool {
    match keys {
        PropertyKeys::Known(keys) => keys.iter().any(|key| before.get(key) != after.get(key)),
        PropertyKeys::All => before != after,
    }
}

#[test]
fn line_order_and_sparse_state_match_gl_js() {
    let input: Json = serde_json::from_str(INPUT).unwrap();
    let expected: Json = serde_json::from_str(EXPECTED).unwrap();
    if env::var_os("ML_GL_JS_ROOT").is_some() && env::var_os("ML_STYLE_SPEC").is_some() {
        assert_eq!(oracle("--line-buckets", ["--fixture"]).as_slice(), std::slice::from_ref(&expected));
    }
    let rows = input["features"].as_array().unwrap();
    let features = rows.iter().map(|row| fixture_feature(row, GeometryType::LineString)).collect();
    let tile = mvt::Input {
        source: "map".into(),
        zoom: input["zoom"].as_f64().unwrap(),
        layers: BTreeMap::from([("roads".into(), features)]),
    };
    let features = &tile.layers["roads"];
    let spans: Vec<(usize, usize)> = serde_json::from_value(expected["ranges"].clone()).unwrap();
    let mut start = 0;
    let mut ranges = Vec::new();
    for (index, end) in spans {
        assert!(end >= start);
        if start < end {
            ranges.push((index, start..end));
        }
        start = end;
    }
    let indices: Vec<_> = ranges.iter().map(|(i, _)| *i).collect();
    let frames = expected["frames"].as_array().unwrap();
    let updates = input["updates"].as_array().unwrap();
    assert_eq!(frames.len(), updates.len() + 1);

    for (mode, worker) in workers(input["style"].clone()) {
        let output = worker.evaluate(&tile);
        let shared = json!({"road":expected["ranges"],"casing":expected["ranges"]});
        paint::check_order(&output["order"], &shared, mode);
        assert_eq!(output["families"]["roads"][0]["ids"], json!(["road", "casing"]));
        let mut current = vec![&Json::Null; features.len()];
        let mut buffers = BTreeMap::new();
        let mut writes = Vec::new();
        for (frame, reference) in frames.iter().enumerate() {
            // Changes carry full replacement states, just like GL JS's
            // FeatureStates. Update every occurrence of each affected ID.
            let previous = current.clone();
            if frame > 0 {
                for change in updates[frame - 1].as_array().unwrap() {
                    let id = change["id"].as_str().unwrap().parse::<u64>().unwrap();
                    for (i, row) in rows.iter().enumerate() {
                        if row["id"].as_u64() == Some(id) {
                            current[i] = &change["state"];
                        }
                    }
                }
            }
            let states: Vec<_> = current.iter().map(|value| Value::from_json(value)).collect();
            let selected: Vec<_> = ranges.iter().filter(|(i, _)| frame == 0 || previous[*i] != current[*i]).collect();
            let dirty: Vec<_> = selected.iter().map(|(i, _)| *i).collect();
            let mut written = 0;
            for layer in worker.layers.iter() {
                let id = layer.id();
                let label = format!("{mode} {id} frame {frame}");
                let patch = paint::columns(layer, tile.zoom, features, &dirty, &states);
                let full = paint::columns(layer, tile.zoom, features, &indices, &states);
                let columns = reference[id].as_object().unwrap();
                assert_eq!(full.len(), columns.len(), "{label}");
                for (key, column) in full {
                    let bits = column["bits"].as_array().unwrap();
                    assert_eq!(columns[key], column["bits"], "{label} {key} full evaluation");
                    let width = bits.len() / ranges.len();
                    let dst = buffers.entry((id, key)).or_insert_with(|| vec![Json::Null; start * width]);
                    let keys = layer.paint(key).feature_state_keys();
                    let changes = patch[key]["bits"].as_array().unwrap();
                    assert_eq!(changes.len(), selected.len() * width);
                    for ((i, span), row) in selected.iter().zip(changes.chunks_exact(width)) {
                        if frame > 0 && !affected(&keys, previous[*i], current[*i]) {
                            continue;
                        }
                        for v in span.clone() {
                            dst[v * width..(v + 1) * width].clone_from_slice(row);
                            written += width;
                        }
                    }
                    // Check untouched vertex ranges and state-independent
                    // attributes too, including both zoom endpoints.
                    for ((_, span), row) in ranges.iter().zip(bits.chunks_exact(width)) {
                        for v in span.clone() {
                            assert_eq!(&dst[v * width..(v + 1) * width], row, "{label} {key} vertex {v}");
                        }
                    }
                }
            }
            writes.push(written);
        }
        // ID 7 covers 14 vertices and ID 0 covers four. On clear, only
        // width changes for ID 7 and only opacity and color for ID 0.
        assert_eq!(writes, [22 * 8, 14 * 7, 14 * 7 + 4 * 5, 0, 14 * 2 + 4 * 5], "{mode} words written");
    }
}
