//! Compare a small, dictionary-backed filter plan with persistent renderer groups.
#[path = "support/mvt.rs"]
mod mvt;
#[path = "support/timing.rs"]
mod timing;

use ml_style_vm::{
    EvalContext, Expression, Feature, GeometryType, Properties, TagTable, Value, analysis::Dependencies,
    plan::FilterGroup, style::CompiledLayers,
};
use std::{hint::black_box, sync::Arc};
use timing::{now, report};

fn main() {
    #[cfg(not(target_arch = "wasm32"))]
    if std::env::args().any(|a| a == "--bench") {
        measure(std::env::args().skip(1).filter(|s| s != "--bench").map(|p| std::fs::read(p).unwrap()));
    }
}

#[cfg(target_arch = "wasm32")]
#[unsafe(no_mangle)]
pub extern "C" fn run(count: usize) {
    #[link(wasm_import_module = "bench")]
    unsafe extern "C" {
        safe fn size(i: usize) -> usize;
        safe fn load(i: usize, p: *mut u8);
    }
    measure((0..count).map(|i| {
        let mut data = vec![0; size(i)];
        load(i, data.as_mut_ptr());
        data
    }))
}

struct Rule<'a> {
    filter: &'a Expression,
    gate: Option<(usize, &'a str, bool)>,
}

struct Trial<'a> {
    keys: Vec<Arc<str>>,
    rules: Vec<Rule<'a>>,
}

impl<'a> Trial<'a> {
    fn new(filters: Vec<&'a Expression>) -> Option<Self> {
        if !(2..=4).contains(&filters.len()) {
            return None;
        }
        let mut keys = Vec::new();
        let mut rules = Vec::new();
        for filter in filters {
            if !(Dependencies::FEATURE_PROPERTIES | Dependencies::ZOOM).contains(filter.dependencies()) {
                return None;
            }
            for key in filter.filter_inputs()?.properties {
                if !keys.contains(&key) {
                    keys.push(key)
                }
            }
            let gate = filter
                .filter_equality()
                .and_then(|eq| Some((keys.iter().position(|k| k.as_ref() == eq.key)?, eq.value.as_str()?, eq.exact)));
            rules.push(Rule { filter, gate });
        }
        if !(1..=2).contains(&keys.len()) || !rules.iter().any(|r| r.gate.is_some()) {
            return None;
        }
        Some(Self { keys, rules })
    }

    fn scan(&self, fs: &[Feature], z: f64, sample: bool) -> Option<Vec<Vec<usize>>> {
        let Properties::Tags(first) = &fs.first()?.properties else { return None };
        let table = first.table();
        let n = table.values().len();
        if n >= 65535 || table.keys().len() > 1024 || (sample && fs.len() < 32) {
            return None;
        }
        let slots: Vec<_> =
            table.keys().map(|k| self.keys.iter().position(|key| key.as_ref() == k).unwrap_or(2)).collect();
        let mut memo = vec![(u32::MAX, 0u8); 1024];
        let mut rows = vec![Vec::new(); self.rules.len()];
        let mut misses = 0;
        let ctx = EvalContext::at_zoom(z);
        for (i, f) in fs.iter().enumerate() {
            if sample && ((i == 8 && misses == 8) || (i == 32 && misses > 24)) {
                return None;
            }
            let Properties::Tags(tags) = &f.properties else { return None };
            if !Arc::ptr_eq(table, tags.table()) {
                return None;
            }
            let mut pair = [0; 3];
            for (k, v) in tags.pairs() {
                if (v as usize) < n
                    && let Some(&slot) = slots.get(k as usize)
                {
                    pair[slot] = v + 1;
                }
            }
            let key = pair[0] | (pair[1] << 16);
            let entry = &mut memo[(key.wrapping_mul(0x9e3779b9) >> 22) as usize];
            if entry.0 != key {
                misses += 1;
                let mut mask = 0;
                for (j, r) in self.rules.iter().enumerate() {
                    if let Some((slot, text, exact)) = r.gate {
                        let id = pair[slot];
                        if id == 0 || table.value(id - 1)?.as_str() != Some(text) {
                            continue;
                        }
                        if exact {
                            mask |= 1 << j;
                            continue;
                        }
                    }
                    if matches!(r.filter.evaluate(&ctx.clone().with_feature(f)), Value::Bool(true)) {
                        mask |= 1 << j
                    }
                }
                *entry = (key, mask);
            }
            let mut mask = entry.1;
            while mask != 0 {
                rows[mask.trailing_zeros() as usize].push(i);
                mask &= mask - 1;
            }
        }
        Some(rows)
    }
}

fn measure(mut files: impl Iterator<Item = Vec<u8>>) {
    check_edges();
    let (layers, _) = CompiledLayers::compile(&serde_json::from_slice(&files.next().unwrap()).unwrap());
    let groups = layers.filter_groups();
    let tiles: Vec<_> = files.map(|bytes| mvt::Input::decode(&bytes, "openmaptiles".into(), 14.)).collect();
    assert!(!tiles.is_empty());
    let ctx = EvalContext::at_zoom(tiles[0].zoom);
    let mut found = std::collections::HashSet::new();
    let mut active = Vec::new();
    for (l, b) in layers.iter().zip(&groups) {
        let (Some(g), Some(name)) = (b, l.source_layer()) else { continue };
        if l.source() != Some(tiles[0].source.as_str()) || l.is_hidden(&ctx) || !found.insert(g.index()) {
            continue;
        }
        active.push((name, g));
    }
    for &(name, g) in &active {
        let mut layouts = std::collections::HashSet::new();
        let (members, filters): (Vec<_>, Vec<_>) = layers
            .iter()
            .zip(&groups)
            .filter_map(|(l, b)| {
                let b = b.as_ref()?;
                if b.index() != g.index() || l.is_hidden(&ctx) || !layouts.insert(l.layout_zoom_group_index()) {
                    return None;
                }
                Some((b, l.filter()?.as_ref()))
            })
            .unzip();
        let Some(trial) = Trial::new(filters) else { continue };
        let input: Vec<_> = tiles.iter().filter_map(|t| t.layers.get(name).map(Vec::as_slice)).collect();
        if input.is_empty() {
            continue;
        }
        compare(name, &trial, &members, &input);
        if name == "poi" {
            bench("all", tiles.len(), |mode| {
                for tile in &tiles {
                    for &(s, b) in &active {
                        let Some(fs) = tile.layers.get(s) else { continue };
                        if b.index() == g.index() {
                            scan_group(mode, &trial, b, fs);
                        } else {
                            drop(black_box(b.evaluate_many(ctx.environment(), fs, parts)));
                        }
                    }
                }
            });
            for cardinality in [4, 64, 1024, 4096] {
                let fs = synthetic(&trial, cardinality);
                compare(&format!("synthetic-{cardinality}"), &trial, &members, &[&fs]);
            }
        }
    }
}

fn parts(f: &Feature) -> (&Properties, GeometryType) {
    (&f.properties, f.geometry_type.unwrap())
}

fn synthetic(t: &Trial, n: usize) -> Vec<Feature> {
    let values = (0..n).map(|i| Value::from(format!("unknown-{i}"))).collect();
    let tags = (0..4096).flat_map(|i| [0, (i % n) as u32]).collect();
    let table = Arc::new(TagTable::new(t.keys.clone(), values, tags));
    (0..4096)
        .map(|i| {
            Feature::new(Properties::tags(table.clone(), 2 * i..2 * i + 2)).with_geometry_type(GeometryType::Point)
        })
        .collect()
}

fn compare(name: &str, t: &Trial, members: &[&FilterGroup], input: &[&[Feature]]) {
    let g = members[0];
    let ctx = EvalContext::at_zoom(14.);
    let mut fallback = 0;
    let mut hits = 0;
    for &fs in input {
        let base = g.evaluate_many(ctx.environment(), fs, parts);
        let raw = t.scan(fs, 14., false);
        let sampled = t.scan(fs, 14., true);
        fallback += usize::from(sampled.is_none());
        for (i, r) in t.rules.iter().enumerate() {
            let expected: Vec<_> = fs
                .iter()
                .enumerate()
                .filter_map(|(j, f)| {
                    matches!(r.filter.evaluate(&ctx.clone().with_feature(f)), Value::Bool(true)).then_some(j)
                })
                .collect();
            hits += expected.len();
            assert_eq!(base.features_for(members[i]), expected);
            for rows in [&raw, &sampled].into_iter().flatten() {
                assert_eq!(rows[i], expected)
            }
        }
    }
    report(&format!(
        "{name} filters={} keys={:?} tiles={} features={} hits={hits} fallback={fallback}",
        t.rules.len(),
        t.keys,
        input.len(),
        input.iter().map(|f| f.len()).sum::<usize>()
    ));
    bench(name, input.len(), |mode| {
        for &fs in input {
            scan_group(mode, t, g, fs)
        }
    });
}

fn scan_group(mode: usize, t: &Trial, g: &FilterGroup, fs: &[Feature]) {
    if mode != 0
        && let Some(out) = t.scan(fs, 14., mode == 2)
    {
        drop(black_box(out));
    } else {
        drop(black_box(g.evaluate_many(EvalContext::at_zoom(14.).environment(), fs, parts)));
    }
}

fn bench(name: &str, count: usize, pass: impl Fn(usize)) {
    let mut samples: [Vec<f64>; 3] = Default::default();
    for round in 0..48 {
        for offset in 0..3 {
            let mode = (round + offset) % 3;
            let start = now();
            pass(mode);
            if round >= 15 {
                samples[mode].push((now() - start) * 1000. / count as f64);
            }
        }
    }
    let [base, raw, sampled] = samples.map(|mut s| {
        s.sort_by(f64::total_cmp);
        s[s.len() / 2]
    });
    report(&format!("{name} us base={base:.3} raw={raw:.3} sampled={sampled:.3}"));
}

// Exercise repeated keys, missing vs explicit null, invalid pairs,
// cache evictions and dictionary changes independently of fixture coverage.
fn check_edges() {
    use ml_style_vm::compile_filter;
    use serde_json::json;
    let eq = compile_filter(&json!(["==", ["get", "a"], "hit"]), None).unwrap();
    let both = compile_filter(&json!(["all", ["==", ["get", "b"], "hit"], [">=", ["zoom"], 14]]), None).unwrap();
    let has = compile_filter(&json!(["has", "a"]), None).unwrap();
    let t = Trial::new(vec![&eq, &both, &has]).unwrap();
    let make = |flip: bool| {
        let mut values = vec![Value::from("hit"), Value::Null];
        if flip {
            values.swap(0, 1);
        }
        let mut indices = Vec::new();
        let mut ranges = Vec::new();
        for i in 0..4096u32 {
            let start = indices.len() as u32;
            if i % 3 != 0 {
                indices.extend([0, 1, 2, i % 2, 0, 99999, 99, 0]);
            }
            indices.extend([1, if i == 0 { 0 } else { i }]);
            ranges.push(start..indices.len() as u32);
            values.push(Value::from(format!("v{i}")));
        }
        let table = Arc::new(TagTable::new(vec!["a".into(), "b".into(), "a".into()], values, indices));
        ranges.into_iter().map(|r| Feature::new(Properties::tags(table.clone(), r))).collect::<Vec<_>>()
    };
    let a = make(false);
    let b = make(true);
    for (fs, z) in [(&a, 13.), (&a, 14.), (&b, 14.), (&a, 13.)] {
        let out = t.scan(fs, z, false).unwrap();
        for (rule, rows) in t.rules.iter().zip(out) {
            assert!(rows.into_iter().eq(fs.iter().enumerate().filter_map(|(i, f)| {
                matches!(rule.filter.evaluate(&EvalContext::at_zoom(z).with_feature(f)), Value::Bool(true)).then_some(i)
            })));
        }
    }
    assert!(t.scan(&[a[0].clone(), b[0].clone()], 14., false).is_none());
}
