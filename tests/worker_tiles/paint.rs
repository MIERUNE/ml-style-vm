//! One attribute sample per ordered hit. GL JS supplies the actual vertex buffers.
use ml_style_vm::{
    Environment, Feature, Value,
    internal_testing::{PaintColumn, PaintMode, write_paint_rows},
    style::{Key, Layer, LayerType, Layout, Paint},
};
use serde_json::{Value as Json, json};
use std::collections::BTreeMap;

const LINE: &[Paint] =
    &[Paint::LineWidth, Paint::LineOpacity, Paint::LineGapWidth, Paint::LineOffset, Paint::LineBlur, Paint::LineColor];
const FILL: &[Paint] = &[Paint::FillColor, Paint::FillOutlineColor, Paint::FillOpacity];

pub(super) fn input_key(layer: &Layer, key: Paint) -> Paint {
    layer.paint_properties().fallback_key(key).unwrap_or(key)
}

// packUint8ToFloat floors and clamps each premultiplied channel before packing.
// Keep f64 until this step: an earlier f32 conversion can cross a byte boundary.
fn pack([r, g, b, a]: [f64; 4]) -> [u32; 2] {
    assert!([r, g, b, a].into_iter().all(f64::is_finite), "invalid color or unwritten row");
    let byte = |v: f64| (255. * v).floor().clamp(0., 255.) as u32;
    let pair = |x, y| ((256 * byte(x) + byte(y)) as f32).to_bits();
    [pair(r, g), pair(b, a)]
}

type Columns = BTreeMap<&'static str, Json>;

pub(super) fn draw_order(layer: &Layer, env: &Environment, features: &[Feature], hits: &[usize]) -> Vec<usize> {
    let sort = match layer.layer_type() {
        LayerType::Fill => Layout::FillSortKey,
        LayerType::Line => Layout::LineSortKey,
        _ => unreachable!(),
    };
    let key = layer.layout(sort);
    assert!(!key.needs_geometry(), "{} {} needs coordinates", layer.id(), sort.name());
    if key.is_feature_constant() {
        return hits.to_vec();
    }
    let mut rows: Vec<_> = hits
        .iter()
        .map(|&i| {
            let rank = key.evaluate(&env.context().with_feature(&features[i])).as_f64().unwrap();
            (i, rank)
        })
        .collect();
    // Like Array.sort, retain tile order for ties, including signed zero.
    rows.sort_by(|a, b| a.1.partial_cmp(&b.1).expect("finite sort key"));
    rows.into_iter().map(|(i, _)| i).collect()
}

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
    let properties = match layer.layer_type() {
        LayerType::Fill => FILL,
        LayerType::Line => LINE,
        _ => unreachable!(),
    };
    let keys: Vec<_> = properties
        .iter()
        .copied()
        .filter(|&key| {
            let p = layer.paint(input_key(layer, key));
            assert!(!p.needs_geometry(), "{} {} needs coordinates", layer.id(), key.name());
            !p.is_feature_constant() && p.is_zoom_constant() == (N == 1)
        })
        .collect();
    if keys.is_empty() {
        return;
    }
    // GL JS still allocates a separate outline binder when it inherits fill-color.
    let plan = layer.property_plan(keys.iter().map(|&key| input_key(layer, key)));
    let mut buffers: Vec<_> = keys
        .iter()
        .map(|key| match key {
            Paint::LineColor | Paint::FillColor | Paint::FillOutlineColor => {
                Buffer::Color(vec![[[f64::NAN; 4]; N]; hits.len()])
            }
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
        hits.iter().map(|&i| (&features[i], states.get(i).and_then(Value::as_object))),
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
