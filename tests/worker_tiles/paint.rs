//! One attribute sample per ordered hit. GL JS supplies the actual vertex buffers.
use ml_style_vm::{
    Environment, Feature,
    internal_testing::{PaintColumn, PaintMode, write_paint_rows},
    style::{Key, Layer, Paint},
};
use serde_json::{Value as Json, json};
use std::collections::BTreeMap;

const PROPERTIES: [Paint; 6] =
    [Paint::LineWidth, Paint::LineOpacity, Paint::LineGapWidth, Paint::LineOffset, Paint::LineBlur, Paint::LineColor];

// packUint8ToFloat floors and clamps each premultiplied channel before packing.
// Keep f64 until this step: an earlier f32 conversion can cross a byte boundary.
fn pack([r, g, b, a]: [f64; 4]) -> [u32; 2] {
    assert!([r, g, b, a].into_iter().all(f64::is_finite), "invalid color or unwritten row");
    let byte = |v: f64| (255. * v).floor().clamp(0., 255.) as u32;
    let pair = |x, y| ((256 * byte(x) + byte(y)) as f32).to_bits();
    [pair(r, g), pair(b, a)]
}

type Columns = BTreeMap<&'static str, Json>;

pub(super) fn columns(layer: &Layer, zoom: f64, features: &[Feature], hits: &[usize]) -> Columns {
    let mut out = Columns::new();
    // The source binder runs at zero, but both sets use the tile zoom's filter hits.
    write::<1>(layer, 0., features, hits, &mut out);
    write::<2>(layer, zoom, features, hits, &mut out);
    out
}

fn write<const N: usize>(layer: &Layer, zoom: f64, features: &[Feature], hits: &[usize], out: &mut Columns) {
    let keys: Vec<_> = PROPERTIES
        .into_iter()
        .filter(|&key| {
            let p = layer.paint(key);
            assert!(!p.needs_geometry(), "{} {} needs coordinates", layer.id(), key.name());
            !p.is_feature_constant() && p.is_zoom_constant() == (N == 1)
        })
        .collect();
    if keys.is_empty() {
        return;
    }
    let plan = layer.property_plan(keys.iter().copied());
    let mut buffers: Vec<_> = keys
        .iter()
        .map(|key| match key {
            Paint::LineColor => Buffer::Color(vec![[[f64::NAN; 4]; N]; hits.len()]),
            _ => Buffer::Number(vec![[f64::NAN; N]; hits.len()]),
        })
        .collect();
    let mut columns: Vec<_> = buffers
        .iter_mut()
        .map(|buffer| match buffer {
            Buffer::Number(v) => PaintColumn::Number(v),
            Buffer::Color(v) => PaintColumn::Color(v),
        })
        .collect();
    write_paint_rows(
        &plan,
        &Environment::at_zoom(zoom),
        None,
        hits.iter().map(|&i| (&features[i], None)),
        PaintMode::Direct,
        &mut columns,
    );
    let kind = if N == 1 { "source" } else { "composite" };
    for (key, buffer) in keys.into_iter().zip(buffers) {
        let bits: Vec<_> = match buffer {
            Buffer::Number(v) => v.into_iter().flatten().map(|x| (x as f32).to_bits()).collect(),
            Buffer::Color(v) => v.into_iter().flatten().flat_map(pack).collect(),
        };
        out.insert(key.name(), json!({"kind":kind, "bits":bits}));
    }
}

enum Buffer<const N: usize> {
    Number(Vec<[f64; N]>),
    Color(Vec<[[f64; 4]; N]>),
}

pub(super) fn compare(actual: &Json, expected: &Json, label: &str) {
    let a = actual.as_object().unwrap();
    let b = expected.as_object().unwrap();
    assert_eq!(a.len(), b.len(), "{label} dynamic line layers");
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
            let channels = if key == "line-color" { 2 } else { 1 };
            for (i, (a, b)) in actual.iter().zip(expected).enumerate() {
                let row = i / channels / endpoints;
                let end = i / channels % endpoints;
                assert_eq!(a, b, "{label} {id} {key} hit {row} endpoint {end} word {i}");
            }
        }
    }
}

pub(super) fn report(tiles: &[Json]) {
    let mut layers = 0;
    let mut columns = 0;
    let mut words = 0;
    let mut source = 0;
    let mut composite = 0;
    for tile in tiles {
        for layer in tile["paint"].as_object().unwrap().values() {
            layers += 1;
            for (key, column) in layer.as_object().unwrap() {
                columns += 1;
                let len = column["bits"].as_array().unwrap().len();
                words += len;
                let samples = if key == "line-color" { len / 2 } else { len };
                match column["kind"].as_str().unwrap() {
                    "source" => source += samples,
                    "composite" => composite += samples / 2,
                    _ => panic!("unexpected binder for {key}"),
                }
            }
        }
    }
    println!(
        "line_paint: layers={layers} columns={columns} source_rows={source} composite_rows={composite} words={words}"
    );
}
