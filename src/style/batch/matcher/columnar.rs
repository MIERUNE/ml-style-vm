//! Dictionary-coded grouping over the properties a filter group reads.
//! Values that no predicate can tell apart share a code, and group results persist across tiles.
use super::*;
use crate::{
    TagTable, TagValue,
    expr::{Cases, CmpOp, Expr, Node},
};
use core::sync::atomic::{AtomicU8, Ordering::Relaxed};

#[cfg(feature = "internal-testing")]
/// 0: existing paths, 1: exact values, 2: merge values by predicate.
pub static MODE: AtomicU8 = AtomicU8::new(2);
// Reserve zero for missing properties. Bound retained dictionaries and outputs
// separately from the tile-local value ID table.
const MAX: usize = MAX_KEYS;
const MAX_CODES: usize = 8192;
const MAX_GROUPS: usize = 4096;
type Groups<const N: usize> = HashMap<[u16; N], (u32, u32)>;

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
    string_bytes: usize,
    strings: HashMap<Arc<str>, u32>,
    scalars: HashMap<(u8, u64), u32>,
    // Only one map is populated. Four u16 codes fit in a single Wasm i64.
    short: Groups<4>,
    long: Groups<MAX>,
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
                && ((matches!(*name, "get" | "has") && args.len() == 1) || name.starts_with("filter-"))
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
                if !merge || column.strings.binary_search(s).is_ok() {
                    if let Some(&id) = self.strings.get(s) {
                        return Some(id);
                    }
                    if next as usize > MAX_CODES || s.len() > DEFAULT_TILE_BUDGET - self.string_bytes {
                        return None;
                    }
                    self.string_bytes += s.len();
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
        if next as usize > MAX_CODES {
            return self.scalars.get(&scalar).copied();
        }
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
            for key in inputs.properties {
                if !names.contains(&key) {
                    names.push(key);
                    if names.len() > MAX {
                        return None;
                    }
                }
            }
        }

        // One property already has a direct value table.
        if names.is_empty() || names.len() + usize::from(geometry) > MAX || names.len() == 1 && !(geometry && residual)
        {
            return None;
        }
        let mut columns: Vec<_> = names.into_iter().map(|name| Column { name, ..Column::default() }).collect();
        for l in layers {
            collect(&l.filter()?.expr, &mut columns);
        }
        for c in &mut columns {
            c.opaque |= !c.seen;
            c.numbers.sort_by(f64::total_cmp);
            c.strings.sort_unstable();
            c.strings.dedup();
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
        #[cfg(feature = "internal-testing")]
        let mode = MODE.load(Relaxed);
        #[cfg(not(feature = "internal-testing"))]
        let mode = 2;
        if mode == 0 {
            return false;
        }

        // Give up after repeated overflows: the inputs rarely share a group.
        if features.len() < 32 || self.resets.load(Relaxed) > 2 {
            return false;
        }
        let Properties::Tags(first) = parts(&features[0]).0 else { return false };
        let table: &Arc<TagTable> = first.table();
        let values = table.values.len();
        if values > (1 << 16) / self.columns.len().max(1) || table.keys.len() > 4096 {
            return false;
        }
        let zooms = match scan {
            Some(s) if s.environment.globals.zoom.is_finite() && s.filter_zoom.is_finite() => {
                [s.environment.globals.zoom.to_bits(), s.filter_zoom.to_bits()]
            }
            Some(_) => return false,
            None => [0; 2],
        };
        let merged = mode == 2;
        let mut warm = try_lock(&self.warm)
            .and_then(|mut w| w.take())
            .filter(|w| w.zooms == zooms && w.merged == merged)
            .unwrap_or_else(|| Warm { zooms, merged, ..Warm::default() });
        let slot: Vec<u8> = table
            .keys()
            .map(|k| self.columns.iter().position(|c| *c.name == *k).map_or(u8::MAX, |i| i as u8))
            .collect();
        let mut codes = vec![0u16; values * self.columns.len()];
        let mut batch = Batch { table, values, slot: &slot, codes: &mut codes, m, scan, features, parts, indices };
        if self.columns.len() + usize::from(self.geometry) <= 4 {
            let mut rows = core::mem::take(&mut warm.short);
            if !self.group(&mut batch, &mut warm, &mut rows) {
                return false;
            }
            warm.short = rows;
        } else {
            let mut rows = core::mem::take(&mut warm.long);
            if !self.group(&mut batch, &mut warm, &mut rows) {
                return false;
            }
            warm.long = rows;
        }
        if let Some(mut w) = try_lock(&self.warm) {
            *w = Some(warm);
        }
        true
    }

    fn group<T, F: Fn(&T) -> (&Properties, GeometryType), const N: usize>(
        &self,
        batch: &mut Batch<'_, '_, T, F>,
        warm: &mut Warm,
        rows: &mut Groups<N>,
    ) -> bool {
        let Batch { table, values, slot, codes, m, scan, features, parts, indices } = batch;
        let values = *values;
        // Count a persisted group only on its first use in this scan. Further
        // uses, including the consecutive-key fast path, are local hits.
        #[cfg(feature = "internal-filter-profile")]
        let (initial, mut seen) = (rows.len(), crate::hash::HashSet::default());
        let mut last = None;
        for (i, f) in features.iter().enumerate() {
            let (properties, kind) = parts(f);
            let Properties::Tags(tags) = properties else { return false };
            if !Arc::ptr_eq(table, tags.table()) {
                return false;
            }
            // Zero means absent.
            let mut key = [0u16; N];
            for &[k, v] in tags.raw_pairs() {
                if let Some(&s) = slot.get(k as usize)
                    && let Some(dst) = key.get_mut(s as usize)
                    && let v = v as usize
                    && v < values
                {
                    let code = &mut codes[s as usize * values + v];
                    if *code == 0 {
                        let Some(c) = warm.code(&self.columns[s as usize], &table.values[v]) else { return false };
                        *code = c as u16;
                    }
                    *dst = *code;
                }
            }
            if self.geometry {
                key[N - 1] = kind as u16 + 1;
            }
            let (start, end) = if let Some((prev, range)) = last
                && prev == key
            {
                range
            } else if let Some(&range) = rows.get(&key) {
                range
            } else {
                if rows.len() >= MAX_GROUPS {
                    self.resets.fetch_add(1, Relaxed);
                    return false;
                }
                let start = warm.slots.len();
                evaluate_group(m, scan, properties, kind, &mut warm.slots);
                if warm.slots.len() > DEFAULT_TILE_BUDGET / 4 {
                    return false;
                }
                let range = (start as u32, warm.slots.len() as u32);
                rows.insert(key, range);
                range
            };
            #[cfg(feature = "internal-filter-profile")]
            seen.insert(key);
            last = Some((key, (start, end)));
            for &slot in &warm.slots[start as usize..end as usize] {
                indices[slot as usize].push(i);
            }
        }

        // A fallback discards partial matches and replays the whole input.
        #[cfg(feature = "internal-filter-profile")]
        crate::filter_profile::update(|p| {
            let misses = rows.len() - initial;
            p.grouped_misses += misses;
            p.tile_hits += seen.len() - misses;
            p.grouped_hits += features.len() - seen.len();
        });
        true
    }
}
struct Batch<'a, 'b, T, F> {
    table: &'a Arc<TagTable>,
    values: usize,
    slot: &'a [u8],
    codes: &'a mut [u16],
    m: &'a Matcher,
    scan: &'a mut Option<LayerScan<'b>>,
    features: &'a [T],
    parts: &'a F,
    indices: &'a mut [Vec<usize>],
}
// Evaluate a new group once and append its output slots directly to the cache.
#[inline(never)]
fn evaluate_group(
    m: &Matcher,
    scan: &mut Option<LayerScan<'_>>,
    properties: &Properties,
    kind: GeometryType,
    slots: &mut Vec<u32>,
) {
    #[cfg(feature = "internal-filter-profile")]
    crate::filter_profile::update(|p| p.classified_rows += 1);
    for (key, map) in &m.by_key {
        if let Some(v) = properties.get(key).unwrap_or(PropertyRef::Null).equality_key()
            && let Some(&s) = map.get(&v)
        {
            slots.push(s as u32);
        }
    }
    if let Some(scan) = scan {
        let mut ctx = EvalContext::from(&scan.environment);
        ctx.set_input(ScanInput::Filter(properties, kind));
        scan.evaluate_context(&ctx, |s, _| slots.push(m.slots[s] as u32));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::style::CompiledLayers;
    use serde_json::{Value as J, json};

    #[test]
    fn many_distinct_groups_restart_the_scan_without_partial_hits() {
        let (layers, errors) = CompiledLayers::compile(&json!({"layers":[
            {"id":"same","type":"circle","filter":["==",["get","p"],["get","q"]]}
        ]}));
        assert!(errors.is_empty(), "{errors:?}");
        let m = Matcher::new(&layers).unwrap();
        let count = MAX_GROUPS + 1;
        let table = Arc::new(TagTable::new(
            vec!["p".into(), "q".into()],
            (0..count).map(|i| Value::Number(i as f64)).collect(),
            (0..count as u32).flat_map(|i| [0, i, 1, i]).collect(),
        ));
        let fs: Vec<_> = (0..count as u32).map(|i| Properties::tags(table.clone(), 4 * i..4 * i + 4)).collect();
        let got = m.scan(&Environment::default()).evaluate_many(&fs, |p| (p, GeometryType::Point));
        assert!(got.features(0).iter().copied().eq(0..count));
        assert_eq!(m.columnar.as_ref().unwrap().resets.load(Relaxed), 1);
    }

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
        r.pick(&[
            json!(1),
            json!(7),
            json!(7.5),
            json!(20),
            json!(0),
            json!(-0.0),
            json!("a"),
            json!("b"),
            json!("a;b"),
            json!("7"),
            json!(true),
            json!(false),
            json!(null),
        ])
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
                        (
                            start..tags.len() as u32,
                            [GeometryType::Point, GeometryType::Polygon, GeometryType::Unknown][r.below(3)],
                        )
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

    #[test]
    fn restart_after_dictionary_change_keeps_indices_in_order() {
        let (layers, errors) = CompiledLayers::compile(&json!({"layers":[
            {"id":"all","type":"circle"},
            {"id":"equal","type":"circle","filter":["==",["get","kind"],"a"]},
            {"id":"low","type":"circle","filter":["all",["has","kind"],["<",["get","rank"],7]]}
        ]}));
        assert!(errors.is_empty(), "{errors:?}");
        let m = Matcher::new(&layers).unwrap();
        assert!(m.columnar.is_some());
        let row = |s: &str, n: f64| {
            Properties::tags(
                Arc::new(TagTable::new(
                    vec!["kind".into(), "rank".into()],
                    vec![Value::from(s), Value::Number(n)],
                    vec![0, 0, 1, 1],
                )),
                0..4,
            )
        };
        let mut fs = vec![row("a", 6.); 2050];
        fs.push(row("b", 7.));
        let env = Environment::default();
        let mut scan = m.scan(&env);
        let got = scan.evaluate_many(&fs, |f| (f, GeometryType::Point));
        assert!(got.features(0).iter().copied().eq(0..2051));
        for i in [1, 2] {
            assert!(got.features(i).iter().copied().eq(0..2050));
        }
    }

    #[test]
    fn grouping_keeps_boundaries_and_distinguishes_filter_zoom() {
        let (layers, errors) = CompiledLayers::compile(&json!({"layers":[
            {"id":"range","type":"circle","filter":["all",["has","id"],[">=",["get","rank"],7],["<",["get","rank"],20],["step",["zoom"],false,10,true]]}
        ]}));
        assert!(errors.is_empty(), "{errors:?}");
        let m = Matcher::new(&layers).unwrap();
        let columnar = m.columnar.as_ref().unwrap();
        for z in [9., 10., 9., 10.] {
            let env = Environment::at_zoom(16.).with_filter_zoom(z);
            let ranks = [1., 6., 7., 8., 12., 19., 20., 21., 23.];
            let mut tags = Vec::new();
            for i in 0..ranks.len() {
                tags.extend([0, 0, 1, i as u32]);
            }
            let table =
                Arc::new(TagTable::new(vec!["id".into(), "rank".into()], ranks.map(Value::Number).to_vec(), tags));
            let fs: Vec<_> = (0..90)
                .map(|i| {
                    let a = 4 * (i % 9);
                    Properties::tags(table.clone(), a..a + 4)
                })
                .collect();
            let got = m.scan(&env).evaluate_many(&fs, |f| (f, GeometryType::Point));
            assert!(got.features(0).iter().copied().eq((0..90).filter(|i| z >= 10. && (2..6).contains(&(i % 9)))));
            let guard = try_lock(&columnar.warm).unwrap();
            assert_eq!(guard.as_ref().unwrap().short.len(), 5);
        }
    }
}
