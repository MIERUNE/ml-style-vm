//! Randomized equivalence checks across evaluation paths.
//!
//! Each style reads `global-state` keys from paint, filter and visibility expressions.
//! Overriding the state at evaluation time must match a static compile whose declared
//! defaults already hold the merged values. Every evaluation object is built once and
//! reused across state changes to expose stale caches.
use ml_style_vm::{
    EvalContext, Feature, GeometryType, GlobalState, Properties, TagTable, Value,
    plan::{FilterPlan, LayerPlan},
    style::{CompiledLayers, Layer, Paint, Style, StyleCompiler},
};
use serde_json::{Value as J, json};
use std::sync::Arc;

#[cfg(feature = "internal-testing")]
use ml_style_vm::{analysis::Dependencies, plan::FilterBatch};
struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn pick<'a, T>(&mut self, xs: &'a [T]) -> &'a T {
        &xs[(self.next() % xs.len() as u64) as usize]
    }
    fn chance(&mut self, n: u64) -> bool {
        self.next().is_multiple_of(n)
    }
}

const KEYS: [&str; 5] = ["n", "s", "b", "c", "m"];

fn state_values(key: &str) -> Vec<J> {
    match key {
        "n" => vec![json!(0), json!(2), json!(7.5), json!(-1), json!("road"), json!(null), json!(true)],
        "s" => vec![json!("road"), json!("rail"), json!("x"), json!(""), json!(3), json!(null)],
        "b" => vec![json!(true), json!(false), json!(null), json!(1), json!("true")],
        "c" => vec![json!("red"), json!("#00ff00"), json!("nope"), json!(null), json!(5)],
        _ => vec![json!(1), json!("rail"), json!(null), json!(false)],
    }
}

fn gs(k: &str) -> J {
    json!(["global-state", k])
}

fn number_expr(r: &mut Rng) -> J {
    let k = *r.pick(&KEYS);
    let opts = [
        json!(["number", gs(k), 1]),
        json!(["+", ["number", ["get", "w"], 0], ["number", gs("n"), 3]]),
        json!(["*", ["to-number", gs(k), 2], ["number", ["get", "w"], 1]]),
        json!(["interpolate", ["linear"], ["zoom"], 0, ["number", ["get", "w"], 1], 10, ["number", gs("n"), 4]]),
        json!(["step", ["zoom"], ["number", gs("n"), 1], 6, ["number", ["get", "w"], 2], 11, 9]),
        json!([
            "case",
            ["==", ["get", "kind"], gs("s")],
            ["number", ["get", "w"], 5],
            ["boolean", gs("b"), false],
            8,
            1
        ]),
        json!(["match", ["to-string", gs(k)], "road", 2, "rail", ["number", ["get", "w"], 6], "", 11, 3]),
        json!(["coalesce", ["get", "nn"], gs("m"), ["number", gs("n"), 6], 0.5]),
        json!(["let", "v", ["to-number", gs("n"), 1], ["*", ["var", "v"], ["number", ["get", "w"], 2]]]),
        json!(["step", ["to-number", gs("n"), 0], 1, 2, ["number", ["get", "w"], 3], 5, 4]),
        json!(["interpolate", ["linear"], ["to-number", gs("n"), 0], 0, 1, 10, ["number", ["get", "w"], 2]]),
        json!(["case", ["==", ["get", "kind"], "road"], ["number", gs("n"), 1], 2]),
        json!(["match", ["get", "kind"], "road", ["to-number", gs("n"), 1], "rail", 4, ["number", gs("m"), 0]]),
        json!(["number", ["get", "w"], 2]),
    ];
    r.pick(&opts).clone()
}

fn color_expr(r: &mut Rng) -> J {
    let opts = [
        json!(["to-color", gs("c"), "blue"]),
        json!(["case", ["==", ["get", "kind"], gs("s")], "red", ["to-color", ["get", "col"], "black"]]),
        json!(["match", ["to-string", gs("s")], "road", ["to-color", ["get", "col"], "white"], "#123456"]),
        json!(["interpolate", ["linear"], ["zoom"], 0, ["to-color", gs("c"), "blue"], 10, "yellow"]),
        json!(["to-color", ["get", "col"], gs("c"), "green"]),
    ];
    r.pick(&opts).clone()
}

fn filter_expr(r: &mut Rng) -> J {
    let opts = [
        json!(["==", ["get", "kind"], gs("s")]),
        json!(["!=", gs("s"), ["get", "kind"]]),
        json!(["==", ["get", "kind"], gs("m")]),
        json!(["all", ["boolean", gs("b"), true], [">", ["number", ["get", "w"], 0], ["to-number", gs("n"), 0]]]),
        json!(["any", ["==", gs("s"), "rail"], ["has", "col"]]),
        json!([
            "match",
            ["to-string", gs("s")],
            ["road", "x"],
            ["==", ["get", "kind"], "road"],
            ["!", ["has", "kind"]]
        ]),
        json!(["case", ["boolean", gs("b"), false], true, ["<", ["number", ["get", "w"], 0], 3]]),
        json!(["==", ["get", "kind"], "road"]),
        json!(["in", ["get", "kind"], ["literal", ["road", "rail"]]]),
        json!(["<=", ["to-number", gs("n"), 0], ["zoom"]]),
        json!(["match", ["get", "kind"], "road", ["boolean", gs("b"), false], "rail", true, false]),
        json!(["case", ["==", ["get", "kind"], "x"], ["==", gs("s"), "rail"], false]),
    ];
    r.pick(&opts).clone()
}

fn visibility_expr(r: &mut Rng) -> J {
    let opts = [
        json!("visible"),
        json!(["case", ["boolean", gs("b"), false], "none", "visible"]),
        json!(["match", ["to-string", gs("s")], "rail", "none", "visible"]),
    ];
    r.pick(&opts).clone()
}

fn build_style(r: &mut Rng, layers: usize) -> J {
    let mut out = Vec::new();
    for i in 0..layers {
        let ty = *r.pick(&["line", "line", "line", "fill", "circle"]);
        let mut paint = serde_json::Map::new();
        match ty {
            "line" => {
                for p in ["line-width", "line-opacity", "line-blur", "line-offset", "line-gap-width"] {
                    if !r.chance(4) {
                        paint.insert(p.into(), number_expr(r));
                    }
                }
                if !r.chance(3) {
                    paint.insert("line-color".into(), color_expr(r));
                }
            }
            "fill" => {
                paint.insert("fill-opacity".into(), json!(["min", 1, ["max", 0, number_expr(r)]]));
                paint.insert("fill-color".into(), color_expr(r));
            }
            _ => {
                paint.insert("circle-radius".into(), number_expr(r));
                paint.insert("circle-color".into(), color_expr(r));
            }
        }
        let mut layer = json!({"id": format!("l{i}"), "type": ty, "source": "s", "source-layer": "t",
            "paint": paint, "layout": {"visibility": visibility_expr(r)}});
        if !r.chance(5) {
            layer["filter"] = filter_expr(r);
        }
        out.push(layer);
    }
    json!({"version": 8, "sources": {"s": {"type": "vector"}}, "layers": out})
}

fn with_state(style: &J, defaults: &serde_json::Map<String, J>) -> J {
    let mut s = style.clone();
    s["state"] = J::Object(defaults.iter().map(|(k, v)| (k.clone(), json!({"default": v}))).collect());
    s
}

fn features(r: &mut Rng, n: usize) -> Vec<Feature> {
    let kinds = [json!("road"), json!("rail"), json!("x"), json!(3), json!(null)];
    let ws = [json!(1), json!(4.5), json!("2"), json!(-3), json!(0)];
    let cols = [json!("red"), json!("bad"), json!(7)];
    // One shared table so features in a run reuse dictionary entries.
    let keys: Vec<Arc<str>> = vec!["kind".into(), "w".into(), "col".into()];
    let mut values = Vec::new();
    let mut offsets = [0u32; 3];
    for (i, pool) in [&kinds[..], &ws[..], &cols[..]].into_iter().enumerate() {
        offsets[i] = values.len() as u32;
        values.extend(pool.iter().map(Value::from_json));
    }
    let mut tags = Vec::new();
    let mut ranges = Vec::new();
    let mut objects = Vec::new();
    for _ in 0..n {
        let start = tags.len() as u32;
        let mut obj = serde_json::Map::new();
        for (ki, pool) in [&kinds[..], &ws[..], &cols[..]].into_iter().enumerate() {
            if r.chance(4) {
                continue;
            }
            let vi = (r.next() % pool.len() as u64) as usize;
            if pool[vi].is_null() {
                continue;
            }
            tags.extend([ki as u32, offsets[ki] + vi as u32]);
            obj.insert(keys[ki].to_string(), pool[vi].clone());
        }
        ranges.push((start, tags.len() as u32));
        objects.push(J::Object(obj));
    }
    let table = Arc::new(TagTable::new(keys, values, tags));
    let geom = [GeometryType::LineString, GeometryType::Polygon, GeometryType::Point];
    let mut out = Vec::new();
    for (i, ((s, e), obj)) in ranges.into_iter().zip(objects).enumerate() {
        let props = if i % 2 == 0 {
            Properties::tags(table.clone(), s..e)
        } else {
            let Value::Object(o) = Value::from_json(&obj) else { unreachable!() };
            Properties::Object(o)
        };
        out.push(Feature::new(props).with_geometry_type(*r.pick(&geom)));
    }
    out
}

fn key(v: &Value) -> String {
    format!("{}", v.to_json())
}

fn paint_keys(layer: &Layer) -> Vec<Paint> {
    [
        Paint::LineWidth,
        Paint::LineOpacity,
        Paint::LineBlur,
        Paint::LineOffset,
        Paint::LineGapWidth,
        Paint::LineColor,
        Paint::FillOpacity,
        Paint::FillColor,
        Paint::CircleRadius,
        Paint::CircleColor,
    ]
    .into_iter()
    .filter(|k| layer.paint_properties().get(*k).is_some())
    .collect()
}

fn random_state(r: &mut Rng) -> serde_json::Map<String, J> {
    let mut m = serde_json::Map::new();
    for k in KEYS {
        if r.chance(2) {
            m.insert(k.into(), r.pick(&state_values(k)).clone());
        }
    }
    m
}

fn merged_state(
    defaults: &serde_json::Map<String, J>,
    overrides: &serde_json::Map<String, J>,
) -> serde_json::Map<String, J> {
    let mut merged = defaults.clone();
    // A null override resets the key to its default.
    merged.extend(overrides.iter().filter(|(_, v)| !v.is_null()).map(|(k, v)| (k.clone(), v.clone())));
    merged
}

#[cfg(feature = "internal-testing")]
fn oracle_filter(oracle: &[Layer], i: usize) -> &ml_style_vm::Expression {
    oracle.iter().filter_map(|l| l.filter()).nth(i).unwrap()
}

#[test]
fn dynamic_overrides_match_static_recompilation() {
    let mut checked = 0usize;
    #[cfg(feature = "internal-testing")]
    let mut batch_used = 0usize;
    for seed in 1..=40u64 {
        let mut r = Rng(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15));
        let base = build_style(&mut r, 12);
        let defaults = random_state(&mut r);
        let style = with_state(&base, &defaults);
        let layers = CompiledLayers::compile(&style).0;
        let feats = features(&mut r, 16);
        let zooms = [5.0, 5.5, 12.0];

        let filters: Vec<_> = layers.iter().filter_map(|l| l.filter().cloned()).collect();
        let filter_plan = FilterPlan::new(&filters);
        let pkeys: Vec<Vec<Paint>> = layers.iter().map(paint_keys).collect();
        let prop_plans: Vec<_> =
            layers.iter().zip(&pkeys).map(|(l, k)| l.try_property_plan(k.clone()).unwrap()).collect();
        let mut property_scans: Vec<Vec<_>> =
            layers.iter().zip(&pkeys).map(|(l, ks)| ks.iter().map(|k| l.paint(*k).scan()).collect()).collect();
        let mut expr_scans: Vec<Vec<_>> = layers
            .iter()
            .zip(&pkeys)
            .map(|(l, ks)| ks.iter().map(|k| l.paint(*k).as_expression().map(|e| e.scan())).collect())
            .collect();
        let width = vec![Paint::LineWidth];
        let line_layers: Vec<&Layer> =
            layers.iter().filter(|l| l.paint_properties().get(Paint::LineWidth).is_some()).collect();
        let layer_plan = LayerPlan::new(line_layers.iter().copied(), width.clone()).unwrap();

        #[cfg(feature = "internal-testing")]
        let refs: Vec<_> = filters.iter().map(|f| &**f).collect();
        #[cfg(feature = "internal-testing")]
        let batches = FilterBatch::compile(&refs);

        // Include repeats and the empty override to catch values left over from earlier states.
        let mut states: Vec<serde_json::Map<String, J>> = (0..5).map(|_| random_state(&mut r)).collect();
        states.insert(2, serde_json::Map::new());
        states.push(states[0].clone());
        states.push(serde_json::Map::new());

        for st in &states {
            let oracle = CompiledLayers::compile(&with_state(&base, &merged_state(&defaults, st))).0;
            let state = GlobalState::from_values(&J::Object(st.clone())).unwrap();
            let env = ml_style_vm::Environment::at_zoom(5.).with_global_state(state.clone());
            let mut layer_scans = [layer_plan.scan(&env)];
            for &z in &zooms {
                let env = ml_style_vm::Environment::at_zoom(z).with_global_state(state.clone());
                let mut filter_scan = filter_plan.scan(&env);
                let mut prop_scans: Vec<_> = prop_plans.iter().map(|p| p.scan(&env)).collect();
                for (l, o) in layers.iter().zip(&oracle) {
                    let ctx = EvalContext::at_zoom(z).with_global_state(state.clone());
                    assert_eq!(
                        l.is_hidden(&ctx),
                        o.is_hidden(&EvalContext::at_zoom(z)),
                        "seed {seed} {} {st:?}",
                        l.id()
                    );
                }
                // Batches never take state filters, so they need no state.
                #[cfg(feature = "internal-testing")]
                if z == 5.0 {
                    for (range, batch) in &batches {
                        for f in &feats {
                            let octx = EvalContext::at_zoom(z).with_feature(f);
                            let geometry = f.geometry_type.unwrap_or(GeometryType::Unknown);
                            let result = batch.evaluate(z, geometry, &f.properties);
                            for (slot, i) in batch.slots().zip(range.clone()) {
                                let Some(got) = result.get(slot) else { continue };
                                assert!(!filters[i].dependencies().contains(Dependencies::GLOBAL_STATE));
                                assert_eq!(
                                    got,
                                    oracle_filter(&oracle, i).evaluate(&octx).is_truthy(),
                                    "batch seed {seed}"
                                );
                                batch_used += 1;
                            }
                        }
                    }
                }
                let mut many = vec![false; filters.len() * feats.len()];
                filter_plan
                    .evaluate_many(&EvalContext::at_zoom(z).with_global_state(state.clone()), &feats, &mut many)
                    .unwrap();
                for (fi, f) in feats.iter().enumerate() {
                    let ctx = EvalContext::at_zoom(z).with_feature(f).with_global_state(state.clone());
                    let octx = EvalContext::at_zoom(z).with_feature(f);
                    let want: Vec<bool> =
                        oracle.iter().filter_map(|l| l.filter()).map(|e| e.evaluate(&octx).is_truthy()).collect();
                    let direct: Vec<bool> = filters.iter().map(|e| e.evaluate(&ctx).is_truthy()).collect();
                    let mut scanned = vec![false; filters.len()];
                    filter_scan.evaluate(f, &mut scanned).unwrap();
                    let msg = format!("seed {seed} z{z} feature {fi} {st:?}");
                    assert_eq!(direct, want, "filter {msg}");
                    assert_eq!(scanned, want, "filter scan {msg}");
                    assert_eq!(&many[fi * filters.len()..(fi + 1) * filters.len()], &want[..], "filter many {msg}");

                    for (li, (l, o)) in layers.iter().zip(&oracle).enumerate() {
                        let props = prop_scans[li].evaluate(f).unwrap().to_vec();
                        for (ki, k) in pkeys[li].iter().enumerate() {
                            let want = key(&o.paint(*k).evaluate(&octx));
                            let msg = format!("{} {k:?} {msg}", l.id());
                            assert_eq!(key(&l.paint(*k).evaluate(&ctx)), want, "direct {msg}");
                            assert_eq!(key(&props[ki]), want, "property scan {msg}");
                            assert_eq!(key(&property_scans[li][ki].evaluate(&ctx)), want, "single property scan {msg}");
                            if let Some(s) = expr_scans[li][ki].as_mut() {
                                assert_eq!(key(&s.evaluate(&ctx)), want, "expression scan {msg}");
                            }
                            checked += 1;
                        }
                    }
                    // Layer scans were prepared at zoom 5.
                    if z == 5.0 {
                        let want: Vec<_> = line_layers
                            .iter()
                            .map(|l| oracle.iter().find(|o| o.id() == l.id()).unwrap())
                            .filter(|o| o.filter().is_none_or(|f| f.evaluate(&octx).is_truthy()))
                            .map(|o| (o.id().to_string(), key(&o.paint(Paint::LineWidth).evaluate(&octx))))
                            .collect();
                        for scan in &mut layer_scans {
                            let mut seen = Vec::new();
                            scan.evaluate(f, |i, v| seen.push((line_layers[i].id().to_string(), key(&v[0])))).unwrap();
                            assert_eq!(seen, want, "layer scan {msg}");
                        }
                    }
                }
            }
        }
    }
    // Guard against a generator change that silently skips the batch paths.
    assert!(checked > 100_000);
    #[cfg(feature = "internal-testing")]
    assert!(batch_used > 0, "{checked} {batch_used}");
}

#[test]
fn override_scans_match_recompiled_defaults() {
    for seed in 1..=10u64 {
        let mut r = Rng(seed.wrapping_mul(0x2545_f491_4f6c_dd1d));
        let base = build_style(&mut r, 10);
        let defaults = random_state(&mut r);
        let layers = CompiledLayers::compile(&with_state(&base, &defaults)).0;
        let feats = features(&mut r, 24);
        let filters: Vec<_> = layers.iter().filter_map(|l| l.filter().cloned()).collect();
        let plan = FilterPlan::new(&filters);

        for _ in 0..4 {
            let st = random_state(&mut r);
            let state = GlobalState::from_values(&J::Object(st.clone())).unwrap();
            let mut scan = plan.scan(&ml_style_vm::Environment::at_zoom(5.).with_global_state(state.clone()));
            let oracle = CompiledLayers::compile(&with_state(&base, &merged_state(&defaults, &st))).0;
            for (l, o) in layers.iter().zip(&oracle) {
                let hidden = l.is_hidden(&EvalContext::at_zoom(5.0).with_global_state(state.clone()));
                assert_eq!(hidden, o.is_hidden(&EvalContext::at_zoom(5.0)), "seed {seed} {st:?}");
            }
            for f in &feats {
                let plain = EvalContext::at_zoom(5.0).with_feature(f);
                let ctx = EvalContext::at_zoom(5.0).with_feature(f).with_global_state(state.clone());
                let want: Vec<bool> =
                    oracle.iter().filter_map(|l| l.filter()).map(|e| e.evaluate(&plain).is_truthy()).collect();
                let mut got = vec![false; filters.len()];
                scan.evaluate(f, &mut got).unwrap();
                assert_eq!(got, want, "filter scan seed {seed} {st:?}");
                let direct: Vec<bool> = filters.iter().map(|e| e.evaluate(&ctx).is_truthy()).collect();
                assert_eq!(direct, want, "filter seed {seed} {st:?}");
                for (l, o) in layers.iter().zip(&oracle) {
                    for k in paint_keys(l) {
                        assert_eq!(
                            key(&l.paint(k).evaluate(&ctx)),
                            key(&o.paint(k).evaluate(&plain)),
                            "{k:?} seed {seed}"
                        );
                    }
                }
            }
        }
    }
}

// Revisions change state defaults, expressions, filters and layer order. Every
// document from the incremental compiler must evaluate like a fresh parse.
#[test]
fn incremental_revisions_match_fresh_parses() {
    let mut compiler = StyleCompiler::default();
    let mut r = Rng(0x5851_f42d_4c95_7f2d);
    let mut style = with_state(&build_style(&mut r, 12), &random_state(&mut r));
    let mut reused = 0;
    for revision in 0..60 {
        let layers = style["layers"].as_array_mut().unwrap();
        let n = layers.len();
        match r.next() % 6 {
            0 => style = with_state(&style, &random_state(&mut r)),
            1 => layers[(r.next() as usize) % n]["paint"]["line-width"] = number_expr(&mut r),
            2 => layers[(r.next() as usize) % n]["filter"] = filter_expr(&mut r),
            3 => layers.swap((r.next() as usize) % n, (r.next() as usize) % n),
            4 if n > 4 => drop(layers.remove((r.next() as usize) % n)),
            _ => layers[(r.next() as usize) % n]["layout"]["visibility"] = visibility_expr(&mut r),
        }
        let (doc, _) = compiler.compile(&style).into_parts();
        reused += compiler.reused_expressions();
        let fresh = Style::parse_lenient(style.clone());
        assert_eq!(doc.layers().len(), fresh.layers().len());
        let feats = features(&mut r, 16);
        for (a, b) in doc.layers().iter().zip(fresh.layers()) {
            assert_eq!(a.id(), b.id());
            for z in [5.0, 12.0] {
                let msg = format!("revision {revision} {} z{z}", a.id());
                assert_eq!(a.is_hidden(&EvalContext::at_zoom(z)), b.is_hidden(&EvalContext::at_zoom(z)), "{msg}");
                for f in &feats {
                    let ctx = EvalContext::at_zoom(z).with_feature(f);
                    let filter = |l: &Layer| l.filter().map(|e| e.evaluate(&ctx).is_truthy());
                    assert_eq!(filter(a), filter(b), "filter {msg}");
                    for k in paint_keys(b) {
                        assert_eq!(key(&a.paint(k).evaluate(&ctx)), key(&b.paint(k).evaluate(&ctx)), "{k:?} {msg}");
                    }
                }
            }
        }
    }
    assert!(reused > 0, "the revisions never exercised reuse");
}
