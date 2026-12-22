//! One attribute sample per ordered hit. GL JS supplies the actual vertex buffers.
#[path = "../../benches/support/worker_paint.rs"]
mod shared;
use ml_style_vm::{
    Environment, Feature, Value,
    internal_testing::{PaintMode, write_paint_rows},
    style::{Key, Layer},
};
use serde_json::{Value as Json, json};
use shared::{Buffer, Plan};
pub(super) use shared::{draw_order, input_key};
use std::collections::BTreeMap;

type Columns = BTreeMap<&'static str, Json>;

pub(super) fn check_order(order: &Json, ranges: &Json, label: &str) {
    let layers = order.as_object().unwrap();
    assert_eq!(layers.len(), ranges.as_object().unwrap().len(), "{label} layers with vertex ranges");
    for (id, rows) in layers {
        let spans = ranges[id].as_array().unwrap_or_else(|| panic!("{label} missing ranges for {id}"));
        let rows = rows.as_array().unwrap();
        assert_eq!(rows.len(), spans.len(), "{label} {id} range count");
        for (i, (row, span)) in rows.iter().zip(spans).enumerate() {
            assert_eq!(row, &span[0], "{label} {id} draw position {i}");
        }
    }
}

pub(super) fn columns(layer: &Layer, zoom: f64, features: &[Feature], hits: &[usize], states: &[Value]) -> Columns {
    let mut out = Columns::new();
    // The source binder runs at zero, but both sets use the tile zoom's filter hits.
    write::<1>(layer, 0., features, hits, states, &mut out);
    write::<2>(layer, zoom, features, hits, states, &mut out);
    out
}

fn write<const N: usize>(
    layer: &Layer,
    zoom: f64,
    features: &[Feature],
    hits: &[usize],
    states: &[Value],
    out: &mut Columns,
) {
    let Some(plan) = Plan::<N>::new(layer) else { return };
    let mut buffers = plan.buffers(hits.len());
    let mut columns: Vec<_> = buffers.iter_mut().map(Buffer::column).collect();
    write_paint_rows(
        &plan.properties,
        &Environment::at_zoom(zoom),
        None,
        hits.iter().map(|&i| (&features[i], states.get(i).and_then(Value::as_object))),
        PaintMode::Direct,
        &mut columns,
    );
    let kind = if N == 1 { "source" } else { "composite" };
    for (key, buffer) in plan.keys.into_iter().zip(buffers) {
        out.insert(key.name(), json!({"kind":kind, "bits":buffer.bits()}));
    }
}

pub(super) fn compare(actual: &Json, expected: &Json, label: &str) {
    let a = actual.as_object().unwrap();
    let b = expected.as_object().unwrap();
    assert_eq!(a.len(), b.len(), "{label} dynamic paint layers");
    for (id, columns) in b {
        let got = a.get(id).unwrap_or_else(|| panic!("{label} missing paint for {id}")).as_object().unwrap();
        let want = columns.as_object().unwrap();
        assert_eq!(got.len(), want.len(), "{label} {id} paint columns");
        for (key, column) in want {
            let got = got.get(key).unwrap_or_else(|| panic!("{label} {id} missing {key}"));
            assert_eq!(got["kind"], column["kind"], "{label} {id} {key} binder");
            let actual = got["bits"].as_array().unwrap();
            let expected = column["bits"].as_array().unwrap();
            assert_eq!(actual.len(), expected.len(), "{label} {id} {key} attribute length");
            let endpoints = if column["kind"] == "source" { 1 } else { 2 };
            let channels = if key.ends_with("-color") { 2 } else { 1 };
            for (i, (a, b)) in actual.iter().zip(expected).enumerate() {
                let row = i / channels / endpoints;
                let end = i / channels % endpoints;
                assert_eq!(a, b, "{label} {id} {key} hit {row} endpoint {end} word {i}");
            }
        }
    }
}

pub(super) fn report(tiles: &[Json]) {
    for kind in ["line", "fill"] {
        report_type(tiles, kind);
    }
}

fn report_type(tiles: &[Json], kind: &str) {
    let mut layers = 0;
    let mut columns = 0;
    let mut words = 0;
    let mut source = 0;
    let mut composite = 0;
    let mut ranges = 0;
    let mut vertices = 0;
    let mut vertex_words = 0;
    let mut sorted = 0;
    for tile in tiles {
        for (id, layer) in tile["paint"].as_object().unwrap() {
            let columns_by_key = layer.as_object().unwrap();
            if !columns_by_key.keys().any(|key| key.starts_with(kind)) {
                continue;
            }
            layers += 1;
            let spans = tile["ranges"][id].as_array().unwrap();
            ranges += spans.len();
            let count = spans.last().unwrap()[1].as_u64().unwrap() as usize;
            vertices += count;
            sorted += usize::from(!spans.iter().map(|s| s[0].as_u64().unwrap()).is_sorted());
            for (key, column) in columns_by_key {
                columns += 1;
                let len = column["bits"].as_array().unwrap().len();
                words += len;
                vertex_words += count * (len / spans.len());
                let samples = if key.ends_with("-color") { len / 2 } else { len };
                match column["kind"].as_str().unwrap() {
                    "source" => source += samples,
                    "composite" => composite += samples / 2,
                    _ => panic!("unexpected binder for {key}"),
                }
            }
        }
    }
    println!(
        "{kind}_paint: layers={layers} columns={columns} source_rows={source} composite_rows={composite} words={words}"
    );
    println!("{kind}_buckets: reordered={sorted} ranges={ranges} vertices={vertices} words={vertex_words}");
}
