#[allow(dead_code)]
#[path = "../benches/support/mvt.rs"]
mod mvt;
use ml_style_vm::{EvalContext, Feature, Value, internal_testing::Matcher, style::Style};
#[cfg(not(feature = "internal-filter-profile"))]
use std::{hint::black_box, time::Instant};
fn parts(f: &Feature) -> (&ml_style_vm::Properties, ml_style_vm::GeometryType) {
    (&f.properties, f.geometry_type.unwrap())
}
fn main() {
    let mut args = std::env::args().skip(1);
    let dir = args.next().unwrap();
    let tiles: Vec<_> =
        args.map(|f| mvt::Input::decode(&std::fs::read(f).unwrap(), "openmaptiles".into(), 14.)).collect();
    assert_eq!(tiles.len(), if cfg!(feature = "internal-filter-profile") { 1 } else { 12 });
    let ctx = EvalContext::at_zoom(14.);
    for style_name in ["americana", "liberty"] {
        let style = Style::parse_lenient(
            serde_json::from_slice(&std::fs::read(format!("{dir}/{style_name}.json")).unwrap()).unwrap(),
        );
        let names: std::collections::BTreeSet<_> = tiles.iter().flat_map(|t| t.layers.keys()).collect();
        let mut plans = Vec::new();
        for name in names {
            let layers: Vec<_> = style
                .layers()
                .iter()
                .filter(|l| {
                    l.source() == Some("openmaptiles") && l.source_layer() == Some(name.as_str()) && !l.is_hidden(&ctx)
                })
                .collect();
            if layers.is_empty() {
                continue;
            }
            for t in &tiles {
                let Some(fs) = t.layers.get(name) else { continue };
                if fs.is_empty() {
                    continue;
                }
                let m = Matcher::new(layers.iter().copied()).unwrap();
                let mut worker = m.scan(ctx.environment());
                #[cfg(feature = "internal-filter-profile")]
                ml_style_vm::filter_profile::take();
                let got = worker.evaluate_many(fs, parts);
                #[cfg(feature = "internal-filter-profile")]
                {
                    let p = ml_style_vm::filter_profile::take();
                    println!(
                        "P,{style_name},{name},{},{},{},{},{},{},{}",
                        p.candidates, p.batches, p.instructions, p.branches, p.input_tags, p.vm_bails, p.vm_calls
                    );
                }
                let again = m.scan(ctx.environment()).evaluate_many(fs, parts);
                for (i, l) in layers.iter().enumerate() {
                    assert_eq!(got.features(i), again.features(i));
                    let expected: Vec<_> = fs
                        .iter()
                        .enumerate()
                        .filter(|(_, f)| {
                            l.filter()
                                .is_none_or(|q| matches!(q.evaluate(&ctx.clone().with_feature(f)), Value::Bool(true)))
                        })
                        .map(|(j, _)| j)
                        .collect();
                    assert_eq!(got.features(i), &expected, "{} {}", name, l.id());
                }
            }
            plans.push((name, layers));
        }
        #[cfg(not(feature = "internal-filter-profile"))]
        {
            let ms: Vec<_> = plans.iter().map(|(n, l)| (*n, Matcher::new(l.iter().copied()).unwrap())).collect();
            for round in 0..41 {
                let start = Instant::now();
                let fresh: Vec<_> = plans.iter().map(|(_, l)| Matcher::new(l.iter().copied()).unwrap()).collect();
                let ready = Instant::now();
                for m in &fresh {
                    black_box(m.scan(ctx.environment()));
                }
                let bound = Instant::now();
                let mut roads = 0;
                for (name, m) in &ms {
                    let a = Instant::now();
                    for t in &tiles {
                        if let Some(fs) = t.layers.get(*name) {
                            black_box(m.scan(ctx.environment()).evaluate_many(fs, parts));
                        }
                    }
                    if *name == "transportation" {
                        roads = a.elapsed().as_nanos();
                    }
                }
                let end = Instant::now();
                if round >= 8 {
                    println!(
                        "T,{style_name},{round},{},{},{},{roads}",
                        (ready - start).as_nanos(),
                        (bound - ready).as_nanos(),
                        (end - bound).as_nanos()
                    );
                }
            }
        }
    }
}
