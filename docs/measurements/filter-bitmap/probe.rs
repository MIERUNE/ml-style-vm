#[allow(dead_code)]
#[path = "../benches/support/mvt.rs"]
mod mvt;
use ml_style_vm::{
    EvalContext, Expression, Feature, Properties, Value, compile_filter_expression, internal_testing::Matcher,
    style::Style,
};
use serde_json::Value as J;
use std::{collections::BTreeMap, hint::black_box, time::Instant};

// Only for the two pinned styles. Each atom reads one key or geometry type.
fn source(x: &J) -> String {
    let a = x.as_array().unwrap();
    match a[0].as_str().unwrap() {
        "has" | "get" => a[1].as_str().unwrap().into(),
        "geometry-type" => "$geometry".into(),
        "coalesce" | "==" | "!=" | ">=" | "match" | "in" => source(&a[1]),
        _ => panic!("{x}"),
    }
}
fn eval(group: &[(u64, Expression)], f: &Feature) -> u64 {
    let ctx = EvalContext::at_zoom(14.).with_feature(f);
    group.iter().fold(0, |m, (bit, e)| if matches!(e.evaluate(&ctx), Value::Bool(true)) { m | bit } else { m })
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum Op {
    And(usize, usize),
    Or(usize, usize),
    Not(usize),
}
#[derive(Default)]
struct Delta {
    has: u64,
    labels: BTreeMap<String, u64>,
    numbers: Vec<(f64, bool, u64)>,
}
impl Delta {
    // Each bit indicates a change from the predicate's missing-property result.
    fn add(&mut self, x: &J, bit: u64) {
        if x[1][0] == "coalesce" {
            assert_eq!(x[1][2], 0);
        }
        let labels = match x[0].as_str().unwrap() {
            "has" => {
                self.has |= bit;
                return;
            }
            "match" => {
                assert_eq!(x.as_array().unwrap().len(), 5);
                assert_ne!(x[3].as_bool().unwrap(), x[4].as_bool().unwrap());
                &x[2]
            }
            "in" => {
                assert_eq!(x[2][0], "literal");
                &x[2][1]
            }
            "==" | "!=" | ">=" => {
                if let Some(n) = x[2].as_f64() {
                    assert!(n > 0.);
                    self.numbers.push((n, x[0] == ">=", bit));
                    return;
                }
                &x[2]
            }
            _ => unreachable!(),
        };
        for k in labels.as_array().map_or(std::slice::from_ref(labels), Vec::as_slice) {
            *self.labels.entry(k.as_str().unwrap().into()).or_default() |= bit;
        }
    }
    fn lookup(&self, x: ml_style_vm::PropertyRef<'_>) -> u64 {
        let mut bits = self.has;
        if let Some(s) = x.as_str() {
            bits |= self.labels.get(s).copied().unwrap_or(0);
        } else if let Some(n) = x.as_f64() {
            for &(v, ge, bit) in &self.numbers {
                if n == v || ge && n > v {
                    bits |= bit;
                }
            }
        }
        bits
    }
}
#[derive(Default)]
struct Plan {
    delta: BTreeMap<String, Delta>,
    atoms: BTreeMap<String, usize>,
    groups: BTreeMap<String, Vec<(u64, Expression)>>,
    ops: Vec<Op>,
    roots: Vec<usize>,
    missing: u64,
    uses: usize,
    shared: bool,
}
impl Plan {
    fn op(&mut self, op: Op) -> usize {
        if self.shared
            && let Some(i) = self.ops.iter().position(|&v| v == op)
        {
            return 64 + i;
        }
        self.ops.push(op);
        63 + self.ops.len()
    }
    fn build(&mut self, x: &J) -> usize {
        let a = x.as_array().unwrap();
        match a[0].as_str().unwrap() {
            "all" | "any" => {
                let mut v = self.build(&a[1]);
                for child in &a[2..] {
                    let b = self.build(child);
                    v = self.op(if a[0] == "all" { Op::And(v, b) } else { Op::Or(v, b) });
                }
                v
            }
            "!" => {
                let i = self.build(&a[1]);
                self.op(Op::Not(i))
            }
            _ => {
                self.uses += 1;
                let name = x.to_string();
                if let Some(&i) = self.atoms.get(&name) {
                    return i;
                }
                let i = self.atoms.len();
                assert!(i < 63);
                self.atoms.insert(name, i);
                self.delta.entry(source(x)).or_default().add(x, 1 << i);
                self.groups.entry(source(x)).or_default().push((1 << i, compile_filter_expression(x, None).unwrap()));
                i
            }
        }
    }
    fn prepare(&self, fs: &[Feature], direct: bool) -> Vec<u64> {
        let Properties::Tags(t) = &fs[0].properties else { panic!() };
        let table = t.table();
        let keys: Vec<_> = table.keys().map(|k| self.groups.get(k)).collect();
        let rules: Vec<_> = table.keys().map(|k| self.delta.get(k)).collect();
        let mut memo: Vec<_> =
            keys.iter().map(|g| if g.is_some() { vec![u64::MAX; table.values().len()] } else { Vec::new() }).collect();
        let mut geometry = [None; 4];
        let geo = &self.groups["$geometry"];
        let words = fs.len().div_ceil(64);
        let mut masks = vec![0; words * 64];
        for (w, chunk) in fs.chunks(64).enumerate() {
            let row = &mut masks[w * 64..][..64];
            for (i, f) in chunk.iter().enumerate() {
                let Properties::Tags(tags) = &f.properties else { panic!() };
                let mut bits = *geometry[f.geometry_type.unwrap() as usize].get_or_insert_with(|| eval(geo, f));
                for (k, v) in tags.pairs() {
                    let Some(group) = keys[k as usize] else { continue };
                    let entry = &mut memo[k as usize][v as usize];
                    if *entry == u64::MAX {
                        *entry = if direct {
                            rules[k as usize].unwrap().lookup(table.value(v).unwrap())
                        } else {
                            let absent = self.missing & group.iter().fold(0, |m, x| m | x.0);
                            eval(group, f) ^ absent
                        };
                    }
                    bits ^= *entry;
                }
                while bits != 0 {
                    row[bits.trailing_zeros() as usize] |= 1 << i;
                    bits &= bits - 1;
                }
            }
            let mut inverse = self.missing;
            while inverse != 0 {
                let j = inverse.trailing_zeros() as usize;
                row[j] = !row[j];
                inverse &= inverse - 1;
            }
        }
        masks
    }
    fn combine(&self, masks: &[u64], len: usize) -> Vec<u64> {
        let words = len.div_ceil(64);
        let mut out = vec![0; words * self.roots.len()];
        let mut tmp = vec![0; 64 + self.ops.len()];
        for (w, m) in masks.chunks_exact(64).enumerate() {
            tmp[..64].copy_from_slice(m);
            for (j, &op) in self.ops.iter().enumerate() {
                tmp[64 + j] = match op {
                    Op::And(a, b) => tmp[a] & tmp[b],
                    Op::Or(a, b) => tmp[a] | tmp[b],
                    Op::Not(a) => !tmp[a],
                };
            }
            let valid = u64::MAX >> (64 - (len - w * 64).min(64));
            for (j, &r) in self.roots.iter().enumerate() {
                out[j * words + w] = tmp[r] & valid;
            }
        }
        out
    }
}
fn lists(bits: &[u64], n: usize) -> Vec<Vec<usize>> {
    bits.chunks_exact(n.div_ceil(64))
        .map(|row| {
            let mut out = Vec::new();
            for (j, &x) in row.iter().enumerate() {
                let mut b = x;
                while b != 0 {
                    out.push(j * 64 + b.trailing_zeros() as usize);
                    b &= b - 1;
                }
            }
            out
        })
        .collect()
}
fn main() {
    let mut args = std::env::args().skip(1);
    let dir = args.next().unwrap();
    let tiles: Vec<_> = args
        .map(|path| {
            let fs = mvt::Input::decode(&std::fs::read(path).unwrap(), "openmaptiles".into(), 14.)
                .layers
                .remove("transportation")
                .unwrap();
            for f in &fs {
                let Properties::Tags(t) = &f.properties else { panic!() };
                let mut seen = std::collections::BTreeSet::new();
                for (k, _) in t.pairs() {
                    assert!(seen.insert(t.table().key(k).unwrap()));
                }
            }
            fs
        })
        .collect();
    let ctx = EvalContext::at_zoom(14.);
    for name in ["americana", "liberty"] {
        let doc: J = serde_json::from_slice(&std::fs::read(format!("{dir}/{name}.json")).unwrap()).unwrap();
        let style = Style::parse_lenient(doc.clone());
        let layers: Vec<_> = style
            .layers()
            .iter()
            .filter(|l| {
                l.source() == Some("openmaptiles") && l.source_layer() == Some("transportation") && !l.is_hidden(&ctx)
            })
            .collect();
        let matcher = Matcher::new(layers.iter().copied()).unwrap();
        let plans = [false, true].map(|shared| {
            let mut p = Plan { shared, ..Default::default() };
            for l in &layers {
                let json = doc["layers"].as_array().unwrap().iter().find(|x| x["id"] == l.id()).unwrap();
                let r = p.build(&json["filter"]);
                p.roots.push(r);
            }
            for (k, g) in &p.groups {
                if k != "$geometry" {
                    p.missing |= eval(g, &Feature::default());
                }
            }
            println!(
                "{name} shared={shared} layers={} uses={} atoms={} ops={}",
                layers.len(),
                p.uses,
                p.atoms.len(),
                p.ops.len()
            );
            p
        });
        let normal = |fs: &[Feature]| {
            matcher.scan(ctx.environment()).evaluate_many(fs, |f| (&f.properties, f.geometry_type.unwrap()))
        };
        let mut hits = 0;
        let cached: Vec<_> = tiles
            .iter()
            .map(|fs| {
                let got = normal(fs);
                let masks = plans[1].prepare(fs, false);
                assert_eq!(masks, plans[1].prepare(fs, true));
                for p in &plans {
                    let ids = lists(&p.combine(&masks, fs.len()), fs.len());
                    for (i, row) in ids.iter().enumerate() {
                        assert_eq!(row, got.features(i), "{}", layers[i].id());
                    }
                }
                for (i, l) in layers.iter().enumerate() {
                    let scalar: Vec<_> = fs
                        .iter()
                        .enumerate()
                        .filter(|(_, f)| {
                            matches!(l.filter().unwrap().evaluate(&ctx.clone().with_feature(f)), Value::Bool(true))
                        })
                        .map(|(j, _)| j)
                        .collect();
                    assert_eq!(got.features(i), scalar);
                    hits += scalar.len();
                }
                masks
            })
            .collect();
        println!("{name} hits={hits}");
        for r in 0..48 {
            for k in 0..8 {
                let mode = (r + k) % 8;
                let start = Instant::now();
                for _ in 0..5 {
                    for (fs, masks) in tiles.iter().zip(&cached) {
                        if mode == 0 {
                            black_box(normal(fs));
                            continue;
                        }
                        let p = &plans[usize::from(mode != 1)];
                        let fresh;
                        let input = if mode == 5 {
                            masks
                        } else {
                            fresh = p.prepare(fs, mode >= 6);
                            &fresh
                        };
                        if mode == 4 {
                            black_box(input);
                            continue;
                        }
                        let bits = p.combine(input, fs.len());
                        if mode == 3 || mode == 7 {
                            black_box(bits);
                        } else {
                            black_box(lists(&bits, fs.len()));
                        }
                    }
                }
                let ns = start.elapsed().as_nanos() / 5;
                if r >= 8 {
                    println!("{name},{mode},{ns}");
                }
            }
        }
    }
}
