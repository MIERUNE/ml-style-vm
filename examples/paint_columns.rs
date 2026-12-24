//! Native and Wasm comparison of matched number and color paint outputs.
//! Pass STYLE.json TILE.mvt for the packing comparison, or multiple z14 tiles
//! to measure scan reuse across a layer's buckets.
#[cfg(not(target_arch = "wasm32"))]
#[path = "../tests/support/allocations.rs"]
mod allocations;
#[cfg(not(target_arch = "wasm32"))]
#[path = "paint_columns/buckets.rs"]
mod buckets;
#[path = "../benches/support/mvt.rs"]
mod mvt;
#[cfg(target_arch = "wasm32")]
#[path = "paint_columns/wasm.rs"]
mod wasm;

use ml_style_vm::{
    Environment, Feature, Value,
    internal_testing::Matcher,
    internal_testing::{PaintColumn, PaintMode, write_paint_rows},
    plan::PropertyPlan,
    style::Style,
};
use std::hint::black_box;
#[cfg(not(target_arch = "wasm32"))]
use std::{fs, time::Instant};

enum Buffer<const N: usize> {
    Number(Vec<[f32; N]>),
    Color(Vec<[[f32; 4]; N]>),
}

impl<const N: usize> Buffer<N> {
    fn column(&mut self) -> PaintColumn<'_, N> {
        match self {
            Self::Number(v) => PaintColumn::Number(v),
            Self::Color(v) => PaintColumn::Color(v),
        }
    }
}

struct Selection<'a, const N: usize> {
    #[cfg(not(target_arch = "wasm32"))]
    layer_id: &'a str,
    plan: PropertyPlan,
    features: &'a [Feature],
    ids: Vec<usize>,
    buffers: Vec<Buffer<N>>,
}

fn select<'a, const N: usize>(style: &'a Style, tile: &'a mvt::Input) -> Vec<Selection<'a, N>> {
    let env = Environment::at_zoom(tile.zoom);
    let ctx = env.context();
    let mut work = Vec::new();
    for (name, features) in &tile.layers {
        let layers: Vec<_> = style
            .layers()
            .iter()
            .filter(|layer| {
                layer.source() == Some(tile.source.as_str())
                    && layer.source_layer() == Some(name.as_str())
                    && !layer.is_hidden(&ctx)
                    && !layer.needs_geometry()
            })
            .collect();
        if layers.is_empty() {
            continue;
        }
        let matcher = Matcher::new(layers.iter().copied()).unwrap();
        let matches = matcher.scan(&env).evaluate_many(features, |f| (&f.properties, f.geometry_type.unwrap()));
        for (i, layer) in layers.into_iter().enumerate() {
            let ids = matches.features(i);
            if ids.is_empty() {
                continue;
            }
            let mut props = Vec::new();
            let mut buffers = Vec::new();
            for prop in layer.paint_properties().values() {
                if prop.is_feature_constant() || prop.is_zoom_constant() != (N == 1) {
                    continue;
                }
                let Some(expr) = prop.as_expression() else { continue };
                let buffer = match expr.type_name().as_str() {
                    "number" => Buffer::Number(vec![[0.; N]; ids.len()]),
                    "color" => Buffer::Color(vec![[[0.; 4]; N]; ids.len()]),
                    _ => continue,
                };
                props.push(prop);
                buffers.push(buffer);
            }
            if !props.is_empty() {
                work.push(Selection {
                    #[cfg(not(target_arch = "wasm32"))]
                    layer_id: layer.id(),
                    plan: PropertyPlan::new(props),
                    features,
                    ids: ids.to_vec(),
                    buffers,
                });
            }
        }
    }
    work
}

struct Job<'a, const N: usize> {
    plan: &'a PropertyPlan,
    features: &'a [Feature],
    ids: &'a [usize],
    columns: Vec<PaintColumn<'a, N>>,
}

impl<'a, const N: usize> Job<'a, N> {
    fn new(s: &'a mut Selection<'_, N>) -> Self {
        Self {
            plan: &s.plan,
            features: s.features,
            ids: &s.ids,
            columns: s.buffers.iter_mut().map(Buffer::column).collect(),
        }
    }

    fn scan<const PACK: bool>(&mut self, endpoints: &[Environment<'_>; N]) {
        for (end, env) in endpoints.iter().enumerate() {
            let mut scan = self.plan.scan(env);
            for (row, &id) in self.ids.iter().enumerate() {
                let values = scan.evaluate(&self.features[id]).unwrap();
                if PACK {
                    for (column, value) in self.columns.iter_mut().zip(values) {
                        match (column, value) {
                            (PaintColumn::Number(dst), Value::Number(n)) => dst[row][end] = *n as f32,
                            (PaintColumn::Color(dst), Value::Color(c)) => {
                                dst[row][end] = c.premultiplied_rgba().map(|v| v as f32);
                            }
                            _ => panic!("unexpected paint value"),
                        }
                    }
                } else {
                    black_box(values);
                }
            }
        }
    }

    fn typed(&mut self, env: &Environment<'_>, mode: PaintMode) {
        let rows = self.ids.iter().map(|&id| (&self.features[id], None));
        write_paint_rows(self.plan, env, rows, mode, &mut self.columns);
    }

    fn verify(&mut self, endpoints: &[Environment<'_>; N]) -> usize {
        self.scan::<true>(endpoints);
        let expected = self.take_bits();
        for mode in [PaintMode::Values, PaintMode::Direct] {
            self.typed(&endpoints[0], mode);
            assert_eq!(self.take_bits(), expected);
        }
        expected.len() * size_of::<f32>()
    }

    // Read all f32 bits in column order and poison the buffers before the next pass.
    fn take_bits(&mut self) -> Vec<u32> {
        let mut bits = Vec::new();
        for column in &mut self.columns {
            let flat = match column {
                PaintColumn::Number(v) => v.as_flattened_mut(),
                PaintColumn::Color(v) => v.as_flattened_mut().as_flattened_mut(),
            };
            bits.extend(flat.iter().map(|v| v.to_bits()));
            flat.fill(f32::NAN);
        }
        bits
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn median(mut values: Vec<f64>) -> f64 {
    values.sort_by(f64::total_cmp);
    values[values.len() / 2]
}

#[cfg(not(target_arch = "wasm32"))]
fn compare<const N: usize>(style: &Style, tile: &mvt::Input) {
    let mut selected = select::<N>(style, tile);
    let mut jobs: Vec<_> = selected.iter_mut().map(Job::new).collect();
    let endpoints = std::array::from_fn(|i| Environment::at_zoom(tile.zoom + i as f64));
    let mut outputs = 0;
    let mut bytes = 0;
    for job in &mut jobs {
        bytes += job.verify(&endpoints);
        outputs += job.ids.len() * job.columns.len();
    }
    println!("{N} endpoint(s), {outputs} matched outputs per endpoint, {bytes} bytes checked");
    if jobs.is_empty() {
        return;
    }

    let mut run = |mode| {
        for job in &mut jobs {
            match mode {
                0 => job.scan::<false>(&endpoints),
                1 => job.scan::<true>(&endpoints),
                2 => job.typed(&endpoints[0], PaintMode::Values),
                _ => job.typed(&endpoints[0], PaintMode::Direct),
            }
            black_box(&job.columns);
        }
    };
    for (mode, name) in ["values", "packed", "typed", "direct"].into_iter().enumerate() {
        allocations::measure(name, || run(mode));
    }
    let mut samples = Vec::new();
    for r in 0..121 {
        let mut sample = [0.; 4];
        for i in 0..4 {
            let mode = (i + r) % 4;
            let start = Instant::now();
            run(mode);
            sample[mode] = start.elapsed().as_secs_f64() * 1e6;
        }
        if r >= 20 {
            samples.push(sample);
        }
    }
    let times = [0, 1, 2, 3].map(|i| median(samples.iter().map(|s| s[i]).collect()));
    let change = |i: usize, j: usize| median(samples.iter().map(|s| 100. * (s[i] / s[j] - 1.)).collect());
    println!(
        "us/tile: values {:.2}, packed {:.2}, typed {:.2}, direct {:.2}, paired typed vs packed {:+.1}%, direct vs typed {:+.1}%, direct vs packed {:+.1}%",
        times[0],
        times[1],
        times[2],
        times[3],
        change(2, 1),
        change(3, 2),
        change(3, 1)
    );
}

#[cfg(target_arch = "wasm32")]
fn main() {}

#[cfg(not(target_arch = "wasm32"))]
fn main() {
    let args: Vec<_> = std::env::args().collect();
    assert!(args.len() >= 3, "expected STYLE.json TILE.mvt [TILE.mvt ...]");
    let style =
        Style::parse_lenient(serde_json::from_slice::<serde_json::Value>(&fs::read(&args[1]).unwrap()).unwrap());
    let tiles: Vec<_> =
        args[2..].iter().map(|path| mvt::Input::decode(&fs::read(path).unwrap(), "openmaptiles".into(), 14.)).collect();
    if let [tile] = tiles.as_slice() {
        compare::<1>(&style, tile);
        compare::<2>(&style, tile);
    } else {
        buckets::compare::<1>(&style, &tiles);
        buckets::compare::<2>(&style, &tiles);
    }
}
