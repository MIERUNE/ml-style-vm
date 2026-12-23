//! Prototype: dictionary-coded GROUP BY over the properties a filter group reads.
//! Values that no predicate can tell apart share a code, and group results persist across tiles.
use super::*;
use crate::{
    TagTable, TagValue,
    expr::{CmpOp, Expr, Node, lookup::Cases},
};
use core::sync::atomic::{AtomicU8, Ordering::Relaxed};

/// 0: existing paths, 1: exact values, 2: merge values by predicate.
pub static MODE: AtomicU8 = AtomicU8::new(2);
const MAX: usize = 16;
const MAX_GROUPS: usize = 8192;
const BUCKETS: usize = MAX_GROUPS * 2;

/// Literals the filters compare one property with. `opaque` covers any other use.
#[derive(Default)]
struct Column {
    name: Arc<str>,
    opaque: bool,
    seen: bool,
    numbers: Vec<f64>,
    strings: Vec<Arc<str>>,
}

pub(super) struct Columnar {
    columns: Vec<Column>,
    geometry: bool,
    warm: Mutex<Option<Warm>>,
    resets: AtomicU8,
}

#[derive(Default)]
struct Warm {
    merged: bool,
    zooms: [u64; 2],
    strings: HashMap<Arc<str>, u32>,
    scalars: HashMap<(u8, u64), u32>,
    buckets: Vec<u16>,
    keys: Vec<u32>,
    rows: Vec<(u32, u32)>,
    slots: Vec<u32>,
}

fn key_of(e: &Expr) -> Option<&Arc<str>> {
    let e = match &e.node {
        Node::Assertion { args, .. } if args.len() == 1 => &args[0],
        _ => e,
    };
    match &e.node {
        Node::Compound { name: "get", args, .. } if args.len() == 1 => name_of(&args[0]),
        _ => None,
    }
}
fn name_of(e: &Expr) -> Option<&Arc<str>> {
    if let Node::Literal(Value::String(s)) = &e.node { Some(s) } else { None }
}

impl Column {
    // An equality test needs the literal itself. Ordering only needs its position.
    fn literal(&mut self, v: &Value, ordered: bool) {
        self.seen = true;
        match v {
            Value::Number(n) if !n.is_nan() => self.numbers.push(*n),
            Value::String(s) if !ordered => self.strings.push(s.clone()),
            Value::Null | Value::Bool(_) if !ordered => {}
            _ => self.opaque = true,
        }
    }
}

fn collect(e: &Expr, columns: &mut [Column]) {
    let find = |columns: &mut [Column], k: &str| columns.iter().position(|c| &*c.name == k);
    match &e.node {
        Node::Comparison { op, lhs, rhs, collator: None, .. } => {
            let ordered = !matches!(op, CmpOp::Eq | CmpOp::Ne);
            for (a, b) in [(lhs, rhs), (rhs, lhs)] {
                if let (Some(k), Node::Literal(v)) = (key_of(a), &b.node)
                    && let Some(i) = find(columns, k)
                {
                    return columns[i].literal(v, ordered);
                }
            }
        }
        Node::Match { input, cases, outputs, otherwise } => {
            if let Some(k) = key_of(input)
                && let Some(i) = find(columns, k)
            {
                columns[i].seen = true;
                match cases {
                    Cases::Numbers(n) => columns[i].numbers.extend(n.iter().map(|c| c.0)),
                    Cases::Strings(s) => columns[i].strings.extend(s.iter().map(|c| Arc::from(&*c.0))),
                }
                outputs.iter().chain([&**otherwise]).for_each(|e| collect(e, columns));
                return;
            }
        }
        Node::Compound { name, args, .. } => {
            if let Some(k) = args.first().and_then(name_of)
                && let Some(i) = find(columns, k)
                && (matches!(*name, "get" | "has") || name.starts_with("filter-"))
            {
                let value = args.last().and_then(|e| if let Node::Literal(v) = &e.node { Some(v) } else { None });
                match (*name, value) {
                    ("has" | "filter-has", _) if args.len() == 1 => columns[i].seen = true,
                    ("filter-==", Some(v)) => columns[i].literal(v, false),
                    ("filter-<" | "filter-<=" | "filter->" | "filter->=", Some(v)) => columns[i].literal(v, true),
                    ("filter-in-small" | "filter-in-large", Some(Value::Array(a))) => {
                        a.iter().for_each(|v| columns[i].literal(v, false));
                        columns[i].seen = true;
                    }
                    _ => columns[i].opaque = true,
                }
                return;
            }
        }
        _ => {}
    }
    e.each_child(|c| collect(c, columns));
}

impl Warm {
    #[cold]
    fn code(&mut self, column: &Column, v: &TagValue) -> Option<u32> {
        let merge = self.merged && !column.opaque;
        let next = (self.strings.len() + self.scalars.len() + 1) as u32;
        let scalar = match v {
            TagValue::String(s) => {
                if !merge || column.strings.iter().any(|x| x == s) {
                    if let Some(&id) = self.strings.get(s) {
                        return Some(id);
                    }
                    self.strings.insert(s.clone(), next);
                    return Some(next);
                }
                (4, 0)
            }
            TagValue::Null => (0, 0),
            TagValue::Bool(b) => (1, u64::from(*b)),
            TagValue::Number(n) if merge && !n.is_nan() => {
                // `numbers` is sorted. Exact literals keep their bits.
                let p = column.numbers.partition_point(|x| x < n);
                if column.numbers.get(p) == Some(n) { (2, n.to_bits()) } else { (3, p as u64) }
            }
            TagValue::Number(n) => (2, n.to_bits()),
            TagValue::Other(_) => return None,
        };
        Some(*self.scalars.entry(scalar).or_insert(next))
    }
}

impl Columnar {
    pub(super) fn new(layers: &[&Layer], residual: bool) -> Option<Self> {
        let mut names: Vec<Arc<str>> = Vec::new();
        let mut geometry = false;
        for l in layers {
            let inputs = l.filter()?.filter_inputs()?;
            geometry |= inputs.geometry_type;
            names.extend(inputs.properties);
        }
        names.sort_unstable();
        names.dedup();
        // One property already has a direct value table.
        if names.len() + usize::from(geometry) > MAX || names.len() < 2 && !(geometry && residual) {
            return None;
        }
        let mut columns: Vec<_> = names.into_iter().map(|name| Column { name, ..Column::default() }).collect();
        for l in layers {
            collect(&l.filter()?.expr, &mut columns);
        }
        for c in &mut columns {
            c.opaque |= !c.seen;
            c.numbers.sort_by(f64::total_cmp);
        }
        Some(Self { columns, geometry, warm: Mutex::new(None), resets: AtomicU8::new(0) })
    }

    pub(super) fn run<T>(
        &self,
        m: &Matcher,
        scan: &mut Option<LayerScan<'_>>,
        features: &[T],
        parts: &impl Fn(&T) -> (&Properties, GeometryType),
        indices: &mut [Vec<usize>],
    ) -> bool {
        match self.columns.len() + usize::from(self.geometry) {
            0..=2 => self.run_n::<T, 2>(m, scan, features, parts, indices),
            3..=4 => self.run_n::<T, 4>(m, scan, features, parts, indices),
            5..=8 => self.run_n::<T, 8>(m, scan, features, parts, indices),
            _ => self.run_n::<T, MAX>(m, scan, features, parts, indices),
        }
    }

    fn run_n<T, const N: usize>(
        &self,
        m: &Matcher,
        scan: &mut Option<LayerScan<'_>>,
        features: &[T],
        parts: &impl Fn(&T) -> (&Properties, GeometryType),
        indices: &mut [Vec<usize>],
    ) -> bool {
        // Give up after repeated overflows: the inputs rarely share a group.
        if features.len() < 32 || self.resets.load(Relaxed) > 2 {
            return false;
        }
        let Properties::Tags(first) = parts(&features[0]).0 else { return false };
        let table: &Arc<TagTable> = first.table();
        let values = table.values.len();
        if values > 1 << 16 || table.keys.len() > 4096 {
            return false;
        }
        let zooms = match scan {
            Some(s) if s.environment.globals.zoom.is_finite() && s.filter_zoom.is_finite() => {
                [s.environment.globals.zoom.to_bits(), s.filter_zoom.to_bits()]
            }
            Some(_) => return false,
            None => [0; 2],
        };
        let merged = MODE.load(Relaxed) == 2;
        let mut warm = try_lock(&self.warm).and_then(|mut w| w.take()).filter(|w| w.zooms == zooms).unwrap_or_else(
            || Warm { zooms, merged, buckets: vec![0; BUCKETS], ..Warm::default() },
        );
        let slot: Vec<u8> =
            table.keys().map(|k| self.columns.iter().position(|c| *c.name == *k).map_or(u8::MAX, |i| i as u8)).collect();
        let mut codes = vec![0u32; values * self.columns.len()];
        let mut ids: Vec<u16> = Vec::with_capacity(features.len());
        let mut misses = Vec::new();
        let mut last = ([0u32; N], u16::MAX);
        let shift = 64 - BUCKETS.trailing_zeros();
        for (i, f) in features.iter().enumerate() {
            let (Properties::Tags(tags), kind) = parts(f) else { return false };
            if !Arc::ptr_eq(table, tags.table()) {
                return false;
            }
            // Zero means absent.
            let mut key = [0u32; N];
            for &[k, v] in tags.raw_pairs() {
                if let Some(&s) = slot.get(k as usize)
                    && let Some(dst) = key.get_mut(s as usize)
                    && let v = v as usize
                    && v < values
                {
                    let code = &mut codes[s as usize * values + v];
                    if *code == 0 {
                        let Some(c) = warm.code(&self.columns[s as usize], &table.values[v]) else { return false };
                        *code = c;
                    }
                    *dst = *code;
                }
            }
            if self.geometry {
                key[N - 1] = kind as u32 + 1;
            }
            if last.1 != u16::MAX && key == last.0 {
                ids.push(last.1);
                continue;
            }
            let mut h = 0u64;
            for c in key.as_chunks::<2>().0 {
                h = (h.rotate_left(23) ^ (u64::from(c[0]) << 32 | u64::from(c[1]))).wrapping_mul(0x9e37_79b9_7f4a_7c15);
            }
            let mut b = (h >> shift) as usize;
            let id = loop {
                match warm.buckets[b] {
                    0 => {
                        let id = warm.keys.len() / N;
                        if id >= MAX_GROUPS {
                            self.resets.fetch_add(1, Relaxed);
                            return false;
                        }
                        warm.keys.extend_from_slice(&key);
                        warm.buckets[b] = id as u16 + 1;
                        misses.push(i);
                        break id as u16;
                    }
                    g if warm.keys[(g as usize - 1) * N..g as usize * N] == key => break g - 1,
                    _ => b = (b + 1) & (BUCKETS - 1),
                }
            };
            last = (key, id);
            ids.push(id);
        }
        #[cfg(feature = "internal-filter-profile")]
        crate::filter_profile::update(|p| p.classified_rows += misses.len());

        // Evaluate one representative per unseen group.
        if !misses.is_empty() {
            let mut hits = vec![Vec::new(); misses.len()];
            for (key, map) in &m.by_key {
                for (h, &i) in hits.iter_mut().zip(&misses) {
                    if let Some(v) = parts(&features[i]).0.get(key).unwrap_or(PropertyRef::Null).equality_key()
                        && let Some(&s) = map.get(&v)
                    {
                        h.push(s as u32);
                    }
                }
            }
            if let Some(scan) = scan {
                let ctx = EvalContext::from(&scan.environment);
                let at = |j: usize| {
                    let (properties, kind) = parts(&features[misses[j]]);
                    ScanInput::Filter(properties, kind)
                };
                scan.evaluate_batch(ctx, misses.len(), at, |j, s, _| hits[j].push(m.slots[s] as u32));
            }
            for h in hits {
                let start = warm.slots.len() as u32;
                warm.slots.extend(h);
                warm.rows.push((start, warm.slots.len() as u32));
            }
        }

        // Late materialization: groups without a match never touch the output.
        for (i, &id) in ids.iter().enumerate() {
            let (a, b) = warm.rows[id as usize];
            if a != b {
                for &s in &warm.slots[a as usize..b as usize] {
                    indices[s as usize].push(i);
                }
            }
        }
        if let Some(mut w) = try_lock(&self.warm) {
            *w = Some(warm);
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::style::CompiledLayers;
    use serde_json::{Value as J, json};

    struct Rng(u64);
    impl Rng {
        fn below(&mut self, n: usize) -> usize {
            self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            ((self.0 >> 33) as usize) % n
        }
        fn pick(&mut self, v: &[J]) -> J {
            v[self.below(v.len())].clone()
        }
    }
    fn scalar(r: &mut Rng) -> J {
        r.pick(&[json!(1), json!(7), json!(7.5), json!(20), json!(0), json!(-0.0), json!("a"), json!("b"), json!("a;b"), json!("7"), json!(true), json!(false), json!(null)])
    }
    fn filter(r: &mut Rng, depth: usize) -> J {
        let k = r.pick(&[json!("p"), json!("q"), json!("r")]);
        let op = r.pick(&[json!("<"), json!("<="), json!(">"), json!(">=")]);
        let n = r.pick(&[json!(1), json!(7), json!(0), json!(20)]);
        match r.below(if depth == 0 { 13 } else { 16 }) {
            0 => json!(["==", ["get", k], scalar(r)]),
            1 => json!(["!=", ["get", k], scalar(r)]),
            2 => json!([op, ["get", k], n]),
            3 => json!([op, n, ["get", k]]),
            4 => json!(["match", ["get", k], ["a", "z"], true, false]),
            5 => json!(["match", ["get", k], [0, 7], false, true]),
            6 => json!(["has", k]),
            7 => json!(["==", ["geometry-type"], "Point"]),
            8 => json!(["match", ["at", 0, ["split", ["get", k], ";"]], ["a"], true, false]),
            9 => json!([op, ["to-number", ["get", k], 3], n]),
            10 => json!(["in", ["get", k], ["literal", ["a", 7, true]]]),
            11 => json!(["==", ["get", k], ["get", "q"]]),
            12 => json!([op, ["string", ["get", k]], "a"]),
            13 => json!(["!", filter(r, depth - 1)]),
            14 => json!(["any", filter(r, depth - 1), filter(r, depth - 1)]),
            _ => json!(["all", filter(r, depth - 1), filter(r, depth - 1)]),
        }
    }
    fn legacy(r: &mut Rng) -> J {
        let k = r.pick(&[json!("p"), json!("q"), json!("r")]);
        let v = r.pick(&[json!(1), json!(7), json!("a"), json!(true), json!(0)]);
        let op = r.pick(&[json!("<"), json!("<="), json!(">"), json!(">=")]);
        let x = match r.below(5) {
            0 => json!(["==", k, v]),
            1 => json!(["!=", k, v]),
            2 => json!([op, k, r.pick(&[json!(7), json!("a")])]),
            3 => json!(["in", k, "a", 7, true]),
            _ => json!(["!has", k]),
        };
        json!(["all", x, ["any", ["has", "p"], ["!in", "q", "b", 0]]])
    }

    #[test]
    fn random_filters_match_scalar_evaluation() {
        let mut r = Rng(1);
        let mut used = 0;
        let mut matched = 0;
        for case in 0..1500 {
            let n = 1 + r.below(12);
            let layers: Vec<_> = (0..n)
                .map(|i| json!({"id": alloc::format!("{i}"), "type":"circle", "source":"s", "filter": if r.below(4) == 0 { legacy(&mut r) } else { filter(&mut r, 2) }}))
                .collect();
            let (layers, _) = CompiledLayers::compile(&json!({"layers": layers}));
            let refs: Vec<_> = layers.iter().filter(|l| l.filter().is_some()).collect();
            let m = Matcher::new(refs.iter().copied()).unwrap();
            // Two tiles with different dictionaries share the warm groups.
            for _ in 0..2 {
                let values: Vec<_> = (0..12).map(|_| Value::from_json(&scalar(&mut r))).collect();
                let mut tags = Vec::new();
                let rows: Vec<_> = (0..80)
                    .map(|_| {
                        let start = tags.len() as u32;
                        for _ in 0..r.below(5) {
                            tags.extend([r.below(6) as u32, r.below(13) as u32]);
                        }
                        (start..tags.len() as u32, [GeometryType::Point, GeometryType::Polygon, GeometryType::Unknown][r.below(3)])
                    })
                    .collect();
                let names = ["p", "q", "r", "p", "x"].map(Into::into).to_vec();
                let table = Arc::new(TagTable::new(names, values, tags));
                let fs: Vec<_> = rows.into_iter().map(|(t, g)| (Properties::tags(table.clone(), t), g)).collect();
                let env = Environment::at_zoom(14.);
                let mut scan = m.scan(&env);
                if let Some(c) = &m.columnar {
                    let mut out = vec![Vec::new(); m.row_count];
                    used += usize::from(c.run(&m, &mut scan.remaining, &fs, &|f| (&f.0, f.1), &mut out));
                }
                let hits = scan.evaluate_many(&fs, |f| (&f.0, f.1));
                for (j, l) in refs.iter().enumerate() {
                    let expected: Vec<_> = (0..fs.len())
                        .filter(|&i| {
                            let f = crate::Feature::new(fs[i].0.clone()).with_geometry_type(fs[i].1);
                            let ctx = EvalContext::at_zoom(14.).with_feature(&f);
                            matches!(l.filter().unwrap().evaluate(&ctx), Value::Bool(true))
                        })
                        .collect();
                    assert_eq!(hits.features(j), expected, "case {case} layer {j}");
                    matched += expected.len();
                }
            }
        }
        assert!(used > 1500 && matched > 10_000, "{used} {matched}");
    }
}
