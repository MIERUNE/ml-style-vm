//! Persistent filter groups over many tiles, switching evaluation modes in one binary.
#[allow(dead_code)]
#[path = "support/mvt.rs"]
mod mvt;
#[path = "support/timing.rs"]
mod timing;
use ml_style_vm::{
    Environment, GeometryType, Properties, internal_testing::COLUMNAR_MODE as MODE, style::CompiledLayers,
};
use std::{collections::BTreeMap, hint::black_box, sync::atomic::Ordering::Relaxed};
use timing::{now, report};
fn main() {
    #[cfg(not(target_arch = "wasm32"))]
    measure(std::env::args().skip(1).filter(|s| s != "--bench").map(|p| std::fs::read(p).unwrap()));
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
        let mut d = vec![0; size(i)];
        load(i, d.as_mut_ptr());
        d
    }))
}
fn parts(f: &ml_style_vm::Feature) -> (&Properties, GeometryType) {
    (&f.properties, f.geometry_type.unwrap())
}
fn measure(files: impl Iterator<Item = Vec<u8>>) {
    let (mut styles, mut tiles) = (Vec::new(), Vec::new());
    for f in files {
        if f.iter().find(|b| !b.is_ascii_whitespace()) == Some(&b'{') {
            styles.push(f)
        } else {
            tiles.push(mvt::Input::decode(&f, "openmaptiles".into(), 14.))
        }
    }
    assert!(!styles.is_empty() && !tiles.is_empty(), "Expected STYLE... TILE...");
    for (n, s) in styles.iter().enumerate() {
        let (layers, _) = CompiledLayers::compile(&serde_json::from_slice(s).unwrap());
        // One set of groups per mode, so their caches stay separate.
        let sets: Vec<_> = (0..3).map(|_| layers.filter_groups()).collect();
        let mut names = BTreeMap::new();
        for (i, l) in layers.iter().enumerate() {
            if let Some(g) = &sets[0][i]
                && g.index() == i
                && let Some(sl) = l.source_layer()
            {
                names.insert(sl.to_owned(), i);
            }
        }
        for z in [14., 16.] {
            let env = Environment::at_zoom(z).with_filter_zoom(14.);
            let mut times: BTreeMap<&str, [Vec<f64>; 3]> = BTreeMap::new();
            for t in &tiles {
                for (name, &i) in &names {
                    let Some(fs) = t.layers.get(name) else { continue };
                    let out: Vec<_> = (0..3)
                        .map(|m| {
                            MODE.store(m as u8, Relaxed);
                            sets[m][i].as_ref().unwrap().evaluate_many(&env, fs, parts)
                        })
                        .collect();
                    for (j, g) in sets[0].iter().enumerate() {
                        let Some(g) = g else { continue };
                        if g.index() != i {
                            continue;
                        }
                        for m in 1..3 {
                            assert_eq!(
                                out[0].features_for(g),
                                out[m].features_for(sets[m][j].as_ref().unwrap()),
                                "{name} {j} mode {m}"
                            );
                        }
                    }
                }
            }
            for pass in 0..48 {
                let mut sum: BTreeMap<&str, [f64; 3]> = BTreeMap::new();
                for k in 0..3 {
                    let m = (k + pass) % 3;
                    MODE.store(m as u8, Relaxed);
                    for (name, &i) in &names {
                        let g = sets[m][i].as_ref().unwrap();
                        let start = now();
                        for t in &tiles {
                            if let Some(fs) = t.layers.get(name) {
                                black_box(g.evaluate_many(&env, fs, parts));
                            }
                        }
                        sum.entry(name).or_default()[m] += now() - start;
                    }
                }
                if pass >= 15 {
                    for (name, s) in sum {
                        for (m, value) in s.into_iter().enumerate() {
                            times.entry(name).or_default()[m].push(value * 1000. / tiles.len() as f64);
                        }
                    }
                }
            }
            let med = |v: &[f64]| {
                let mut v = v.to_vec();
                v.sort_by(f64::total_cmp);
                v[v.len() / 2]
            };
            let mut total = [0.; 3];
            for (name, t) in &times {
                let x = [0, 1, 2].map(|m| med(&t[m]));
                for m in 0..3 {
                    total[m] += x[m];
                }
                if x[0] > 1. {
                    report(&format!(
                        "style{n} z{z} {name:20} base {:7.2} exact {:7.2} ({:+.0}%) merged {:7.2} ({:+.0}%)",
                        x[0],
                        x[1],
                        100. * (x[1] / x[0] - 1.),
                        x[2],
                        100. * (x[2] / x[0] - 1.)
                    ));
                }
            }
            report(&format!(
                "style{n} z{z} {:20} base {:7.2} exact {:7.2} ({:+.0}%) merged {:7.2} ({:+.0}%)",
                "TOTAL",
                total[0],
                total[1],
                100. * (total[1] / total[0] - 1.),
                total[2],
                100. * (total[2] / total[0] - 1.)
            ));
        }
    }
}
