//! Cold matcher cost by tile source layer. Build separately with
//! internal-filter-profile for counters instead of timings.
#[path = "support/mvt.rs"]
mod mvt;
#[path = "support/style_runner.rs"]
mod runner;
#[cfg_attr(feature = "internal-filter-profile", allow(dead_code))]
#[path = "support/timing.rs"]
mod timing;

use ml_style_vm::{EvalContext, Value, internal_testing::Matcher, style::Style};
use timing::report;

fn main() {
    #[cfg(not(any(target_arch = "wasm32", feature = "internal-filter-profile")))]
    {
        let args: Vec<_> = std::env::args().skip(1).filter(|a| a != "--bench").collect();
        if args.first().is_some_and(|a| a == "--pair" || a == "--pair-poi") {
            assert!(args.len() >= 6, "--pair ZOOM SOURCE TILE_A TILE_B STYLE...");
            let decode =
                |file| mvt::Input::decode(&std::fs::read(file).unwrap(), args[2].clone(), args[1].parse().unwrap());
            let tiles = [decode(&args[3]), decode(&args[4])];
            for file in &args[5..] {
                report(file);
                pair(&std::fs::read(file).unwrap(), &tiles, args[0] == "--pair-poi");
            }
            return;
        }
    }
    runner::run();
}

fn measure(bytes: &[u8], tile: Option<&mvt::Input>) {
    let tile = tile.expect("use --mvt ZOOM SOURCE TILE");
    let z = tile.zoom;
    assert_eq!(z.fract(), 0.);
    let ctx = EvalContext::at_zoom(z);
    let style = Style::parse_lenient(serde_json::from_slice::<serde_json::Value>(bytes).unwrap());
    let mut total = 0;
    for (name, features) in &tile.layers {
        let layers: Vec<_> = style
            .layers()
            .iter()
            .filter(|l| {
                l.source() == Some(tile.source.as_str())
                    && l.source_layer() == Some(name.as_str())
                    && !l.is_hidden(&ctx)
            })
            .collect();
        if layers.is_empty() || features.is_empty() {
            continue;
        }
        let build = || Matcher::new(layers.iter().copied()).unwrap();
        fn parts(f: &ml_style_vm::Feature) -> (&ml_style_vm::Properties, ml_style_vm::GeometryType) {
            (&f.properties, f.geometry_type.unwrap())
        }
        let matcher = build();
        let mut first = matcher.scan(ctx.environment());
        #[cfg(feature = "internal-filter-profile")]
        {
            ml_style_vm::filter_profile::take();
            ml_style_vm::internal_testing::counts();
        }
        let matches = first.evaluate_many(features, parts);
        drop(first);
        #[cfg(feature = "internal-filter-profile")]
        {
            let p = ml_style_vm::filter_profile::take();
            let [_, _, attempts, fast, bail] = ml_style_vm::internal_testing::counts();
            assert!(p.before_dispatch >= p.candidates && p.candidates >= p.fused);
            report(&format!("{name} {p:?} attempts={attempts} fast={fast} bail={bail}"));
        }
        let repeated = matcher.scan(ctx.environment()).evaluate_many(features, parts);
        let mut rejected = 0;
        let mut pairs = 0;
        let mut shared = 0;
        let mut seen = std::collections::HashSet::new();
        for (i, l) in layers.iter().enumerate() {
            let ids = matches.features(i);
            assert_eq!(ids, repeated.features(i));
            total += ids.len();
            let Some(filter) = l.filter() else {
                assert!(ids.iter().copied().eq(0..features.len()));
                continue;
            };
            pairs += features.len();
            if !seen.insert(std::sync::Arc::as_ptr(filter)) {
                shared += features.len();
            }
            let bounds = filter.filter_constraints(z..z.next_up());
            let mut hits = ids.iter().copied();
            for (j, f) in features.iter().enumerate() {
                let keep = bounds.may_match(z, &f.properties);
                rejected += usize::from(!keep);
                if matches!(filter.evaluate(&ctx.clone().with_feature(f)), Value::Bool(true)) {
                    assert!(keep, "{} feature {j} rejected", l.id());
                    assert_eq!(hits.next(), Some(j), "{}", l.id());
                }
            }
            assert_eq!(hits.next(), None);
        }
        report(&format!(
            "{name} features={} layers={} pairs={pairs} shared={shared} rejected={rejected}",
            features.len(),
            layers.len()
        ));
        #[cfg(not(feature = "internal-filter-profile"))]
        {
            use std::hint::black_box;
            use timing::now;
            let mut setup = Vec::new();
            let mut bind = Vec::new();
            let mut cold = Vec::new();
            let mut repeat = Vec::new();
            for i in 0..141 {
                let start = now();
                let m = build();
                let split = now();
                let mut worker = m.scan(ctx.environment());
                let bound = now();
                drop(black_box(worker.evaluate_many(features, parts)));
                drop(worker);
                let end = now();
                drop(black_box(m.scan(ctx.environment()).evaluate_many(features, parts)));
                let last = now();
                if i >= 80 {
                    setup.push(split - start);
                    bind.push(bound - split);
                    cold.push(end - bound);
                    repeat.push(last - end);
                }
            }
            let median = |mut x: Vec<f64>| {
                x.sort_by(f64::total_cmp);
                x[x.len() / 2] * 1000.
            };
            report(&format!(
                "{name} setup={:.2} bind={:.2} cold={:.2} repeat={:.2} us",
                median(setup),
                median(bind),
                median(cold),
                median(repeat)
            ));
        }
    }
    assert!(total > 0);
    report(&format!("matches={total}"));
}

// Mirror a renderer's persistent FilterGroup and alternate two real dictionaries.
// Check every visible member, including multiple layers sharing one slot.
#[cfg(not(any(target_arch = "wasm32", feature = "internal-filter-profile")))]
fn pair(bytes: &[u8], tiles: &[mvt::Input; 2], profile_poi: bool) {
    use ml_style_vm::{Environment, style::CompiledLayers};
    use std::hint::black_box;
    let z = tiles[0].zoom;
    let env = Environment::at_zoom(z).with_filter_zoom(z);
    let ctx = EvalContext::at_zoom(z);
    let (layers, _) = CompiledLayers::compile(&serde_json::from_slice(bytes).unwrap());
    let groups = layers.filter_groups();
    let mut seen = std::collections::HashSet::new();
    let mut totals = vec![0.; 122];
    for (layer, group) in layers.iter().zip(&groups) {
        let (Some(g), Some(name)) = (group, layer.source_layer()) else { continue };
        if layer.source() != Some(tiles[0].source.as_str()) || layer.is_hidden(&ctx) || !seen.insert(g.index()) {
            continue;
        }
        let run = |i: usize| {
            tiles[i].layers.get(name).map(|fs| g.evaluate_many(&env, fs, |f| (&f.properties, f.geometry_type.unwrap())))
        };
        for i in [0, 1, 0] {
            let Some(matches) = run(i) else { continue };
            let fs = &tiles[i].layers[name];
            for (l, b) in layers.iter().zip(&groups) {
                let Some(b) = b else { continue };
                if b.index() != g.index() || l.is_hidden(&ctx) {
                    continue;
                }
                let filter = l.filter().unwrap();
                let expected = fs.iter().enumerate().filter_map(|(j, f)| {
                    matches!(filter.evaluate(&ctx.clone().with_feature(f)), Value::Bool(true)).then_some(j)
                });
                assert!(matches.features(b.slot()).iter().copied().eq(expected), "{}", l.id());
            }
        }
        if profile_poi && name == "poi" {
            let members: Vec<_> = layers
                .iter()
                .zip(&groups)
                .filter_map(|(l, b)| (b.as_ref()?.index() == g.index() && !l.is_hidden(&ctx)).then_some(l))
                .collect();
            for (i, tile) in tiles.iter().enumerate() {
                let mut included = std::collections::HashSet::new();
                let others: Vec<_> = layers
                    .iter()
                    .zip(&groups)
                    .filter_map(|(l, b)| {
                        let b = b.as_ref()?;
                        if b.index() == g.index()
                            || l.source() != Some(tile.source.as_str())
                            || l.is_hidden(&ctx)
                            || !included.insert(b.index())
                        {
                            return None;
                        }
                        Some((b, tile.layers.get(l.source_layer()?)?))
                    })
                    .collect();
                let rest = || {
                    for (b, features) in &others {
                        drop(black_box(b.evaluate_many(&env, features, |f| (&f.properties, f.geometry_type.unwrap()))));
                    }
                };
                poi::profile(&members, &tile.layers[name], z, || run(i).unwrap(), rest);
            }
        }
        let mut samples = vec![0.; 122];
        for i in 0..202 {
            let start = timing::now();
            drop(black_box(run(i % 2)));
            if i >= 80 {
                samples[i - 80] = (timing::now() - start) * 1000.;
                totals[i - 80] += samples[i - 80];
            }
        }
        report(&format!("{name} {}", summary(&samples)));
    }
    assert!(!seen.is_empty());
    report(&format!("sum {}", summary(&totals)));
    fn summary(samples: &[f64]) -> String {
        let median = |i| {
            let mut a: Vec<_> = samples.iter().skip(i).step_by(2).copied().collect();
            a.sort_by(f64::total_cmp);
            a[a.len() / 2]
        };
        format!("A={:.2} B={:.2} us", median(0), median(1))
    }
}

#[cfg(not(any(target_arch = "wasm32", feature = "internal-filter-profile")))]
#[path = "support/poi.rs"]
mod poi;
