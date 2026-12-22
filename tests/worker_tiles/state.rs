//! Replay the vertex ranges recorded by GL JS. The renderer owns ID lookup
//! and vertex storage. The VM evaluates the rows supplied by that renderer.
use super::{fixture_feature, mvt, oracle, paint, workers};
use ml_style_vm::{
    GeometryType, Value,
    analysis::PropertyKeys,
    style::{Key, Paint},
};
use serde_json::{Value as Json, json};
use std::{collections::BTreeMap, env};

fn affected(keys: &PropertyKeys, before: &Json, after: &Json) -> bool {
    match keys {
        PropertyKeys::Known(keys) => keys.iter().any(|key| before.get(key) != after.get(key)),
        PropertyKeys::All => before != after,
    }
}

#[test]
fn line_order_and_sparse_state_match_gl_js() {
    // On clear only width changes for ID 7 and only opacity and color for ID 0.
    replay(
        include_str!("../compatibility/line-bucket.json"),
        include_str!("../compatibility/line-bucket.expected.json"),
        "--line-buckets",
        GeometryType::LineString,
        [22 * 8, 14 * 7, 14 * 7 + 4 * 5, 0, 14 * 2 + 4 * 5],
    );
}

#[test]
fn fill_order_and_sparse_state_match_gl_js() {
    // ID 7 covers both the polygon with a hole and the two disjoint polygons.
    // Each hover change updates two composite colors and one source outline.
    replay(
        include_str!("../compatibility/fill-bucket.json"),
        include_str!("../compatibility/fill-bucket.expected.json"),
        "--fill-buckets",
        GeometryType::Polygon,
        [24 * 13, 16 * 11, 16 * 11 + 4 * 10, 0, 16 + 4 * 10],
    );
}

fn replay(input: &str, expected: &str, flag: &str, kind: GeometryType, expected_writes: [usize; 5]) {
    let input: Json = serde_json::from_str(input).unwrap();
    let expected: Json = serde_json::from_str(expected).unwrap();
    if env::var_os("ML_GL_JS_ROOT").is_some() && env::var_os("ML_STYLE_SPEC").is_some() {
        assert_eq!(oracle(flag, ["--fixture"]).as_slice(), std::slice::from_ref(&expected));
    }
    let layers = input["style"]["layers"].as_array().unwrap();
    let name = layers[0]["source-layer"].as_str().unwrap();
    let ids: Vec<_> = layers.iter().map(|l| l["id"].as_str().unwrap()).collect();
    let rows = input["features"].as_array().unwrap();
    let features = rows.iter().map(|row| fixture_feature(row, kind)).collect();
    let tile = mvt::Input {
        source: "map".into(),
        zoom: input["zoom"].as_f64().unwrap(),
        layers: BTreeMap::from([(name.into(), features)]),
    };
    let features = &tile.layers[name];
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
        let shared = Json::Object(ids.iter().map(|&id| (id.into(), expected["ranges"].clone())).collect());
        paint::check_order(&output["order"], &shared, mode);
        assert_eq!(output["families"][name][0]["ids"], json!(ids));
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
                    let property = paint::input_key(layer, Paint::from_name(key).unwrap());
                    let keys = layer.paint(property).feature_state_keys();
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
        assert_eq!(writes, expected_writes, "{mode} words written");
    }
}
