#[allow(dead_code)]
#[path = "../benches/support/mvt.rs"]
mod mvt;
use ml_style_vm::{Feature, Properties};
use std::{hint::black_box, time::Instant};
const CLASSES: [&str; 8] = ["minor", "service", "primary", "secondary", "tertiary", "motorway", "trunk", "residential"];
fn scalar(a: &[u16; 8], id: u16) -> u8 {
    a.iter().enumerate().fold(0, |m, (i, &x)| m | (((x == id) as u8) << i))
}
fn vector(a: &[u16; 8], id: u16) -> u8 {
    #[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
    unsafe {
        use std::arch::wasm32::*;
        u16x8_bitmask(u16x8_eq(v128_load(a.as_ptr().cast()), u16x8_splat(id))) as u8
    }
    #[cfg(target_arch = "aarch64")]
    unsafe {
        use std::arch::aarch64::*;
        let eq = vceqq_u16(vld1q_u16(a.as_ptr()), vdupq_n_u16(id));
        vaddvq_u16(vandq_u16(eq, vld1q_u16([1, 2, 4, 8, 16, 32, 64, 128].as_ptr()))) as u8
    }
    #[cfg(not(any(target_arch = "aarch64", all(target_arch = "wasm32", target_feature = "simd128"))))]
    compile_error!("requires NEON or wasm SIMD128");
}
struct Plan {
    key: u32,
    ids: [u16; 8],
    lookup: Vec<u8>,
}
impl Plan {
    fn new(fs: &[Feature], n: usize, direct: bool) -> Self {
        let Properties::Tags(t) = &fs[0].properties else { panic!() };
        let table = t.table();
        assert!(table.values().len() < 65534);
        let mut keys = table.keys().enumerate().filter(|(_, k)| *k == "class");
        let key = keys.next().map_or(u32::MAX, |(i, _)| i as u32);
        assert!(keys.next().is_none());
        let mut ids = [65534; 8];
        let mut lookup = if direct { vec![8; table.values().len() + 1] } else { Vec::new() };
        for (i, x) in table.values().enumerate() {
            if let Some(s) = x.as_str() {
                if let Some(j) = CLASSES[..n].iter().position(|&c| c == s) {
                    assert_eq!(ids[j], 65534);
                    ids[j] = (i + 1) as u16;
                    if direct {
                        lookup[i + 1] = j as u8;
                    }
                }
            }
        }
        Self { key, ids, lookup }
    }
    fn read(&self, f: &Feature) -> u16 {
        let Properties::Tags(t) = &f.properties else { panic!() };
        t.pairs().rev().find(|&(k, _)| k == self.key).map_or(0, |(_, v)| (v + 1) as u16)
    }
    fn column(&self, fs: &[Feature]) -> Vec<[u16; 8]> {
        let mut col = vec![[0; 8]; fs.len().div_ceil(8)];
        for (x, f) in col.as_flattened_mut().iter_mut().zip(fs) {
            *x = self.read(f);
        }
        col
    }
}
struct Tile {
    fs: Vec<Feature>,
    plan: Plan,
    col: Vec<[u16; 8]>,
}
fn run(t: &Tile, n: usize, mode: usize, out: &mut [u8]) {
    let fs = &t.fs;
    let p;
    let plan = if mode < 3 {
        p = Plan::new(fs, n, mode == 0);
        &p
    } else {
        &t.plan
    };
    if mode == 0 {
        out.fill(0);
        for (i, f) in fs.iter().enumerate() {
            let j = plan.lookup[plan.read(f) as usize] as usize;
            if j < n {
                out[j * t.col.len() + i / 8] |= 1 << (i % 8);
            }
        }
        return;
    }
    let tmp;
    let col = if mode < 3 {
        tmp = plan.column(fs);
        &tmp
    } else {
        &t.col
    };
    for (&id, row) in plan.ids[..n].iter().zip(out.chunks_exact_mut(col.len())) {
        if id == 65534 {
            row.fill(0);
        } else if mode == 1 || mode == 3 {
            for (x, a) in row.iter_mut().zip(col) {
                *x = scalar(a, id);
            }
        } else {
            for (x, a) in row.iter_mut().zip(col) {
                *x = vector(a, id);
            }
        }
    }
}
fn indices(bits: &[u8], stride: usize) -> Vec<Vec<usize>> {
    bits.chunks_exact(stride)
        .map(|row| {
            let mut ids = Vec::new();
            for (i, &byte) in row.iter().enumerate() {
                let mut b = byte;
                while b != 0 {
                    ids.push(8 * i + b.trailing_zeros() as usize);
                    b &= b - 1;
                }
            }
            ids
        })
        .collect()
}
fn main() {
    let tiles: Vec<_> = std::env::args()
        .skip(1)
        .map(|file| {
            let mut input = mvt::Input::decode(&std::fs::read(file).unwrap(), "openmaptiles".into(), 14.);
            let fs = input.layers.remove("transportation").unwrap();
            let plan = Plan::new(&fs, 8, false);
            let col = plan.column(&fs);
            Tile { fs, plan, col }
        })
        .collect();
    let mut out = vec![0; tiles.iter().map(|t| t.col.len()).max().unwrap() * 8];
    println!("tiles {} features {}", tiles.len(), tiles.iter().map(|t| t.fs.len()).sum::<usize>());
    for n in [1, 4, 8] {
        use ml_style_vm::{Environment, internal_testing::Matcher, style::CompiledLayers};
        use serde_json::json;
        let specs: Vec<_> = CLASSES[..n]
            .iter()
            .map(|s| json!({"id":s,"type":"line","source":"s","filter":["==",["get","class"],s]}))
            .collect();
        let (layers, issues) = CompiledLayers::compile(&json!({"layers":specs}));
        assert!(issues.is_empty());
        let matcher = Matcher::new(&layers).unwrap();
        let env = Environment::default();
        let eval = |t: &Tile| matcher.scan(&env).evaluate_many(&t.fs, |f| (&f.properties, f.geometry_type.unwrap()));
        let mut hits = 0;
        for t in &tiles {
            let mut expected = vec![0; n * t.col.len()];
            for (i, f) in t.fs.iter().enumerate() {
                for (j, &s) in CLASSES[..n].iter().enumerate() {
                    if f.properties.get("class").and_then(|x| x.as_str()) == Some(s) {
                        expected[j * t.col.len() + i / 8] |= 1 << (i % 8);
                        hits += 1;
                    }
                }
            }
            let result = eval(t);
            let mut matched = vec![0; expected.len()];
            for j in 0..n {
                for &i in result.features(j) {
                    matched[j * t.col.len() + i / 8] |= 1 << (i % 8);
                }
            }
            assert_eq!(matched, expected);
            for mode in 0..5 {
                let dst = &mut out[..expected.len()];
                dst.fill(255);
                run(t, n, mode, dst);
                assert_eq!(dst, expected);
                for (i, row) in indices(dst, t.col.len()).iter().enumerate() {
                    assert_eq!(&row[..], result.features(i));
                }
            }
        }
        println!("n {n} hits {hits}");
        for r in 0..40 {
            for k in 0..8 {
                let mode = (r + k) % 8;
                let start = Instant::now();
                for _ in 0..50 {
                    for t in &tiles {
                        if mode == 5 {
                            black_box(eval(black_box(t)));
                            continue;
                        }
                        let dst = &mut out[..n * t.col.len()];
                        run(
                            black_box(t),
                            n,
                            match mode {
                                6 => 0,
                                7 => 2,
                                _ => mode,
                            },
                            dst,
                        );
                        if mode >= 6 {
                            black_box(indices(dst, t.col.len()));
                        }
                        black_box(dst);
                    }
                }
                let dt = start.elapsed().as_nanos() / 50;
                if r >= 8 {
                    println!("{n},{mode},{dt}");
                }
            }
        }
    }
}
