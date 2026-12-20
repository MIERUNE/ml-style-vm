use ml_style_vm::{
    Environment, Feature, Properties, TagTable, Value, compile_filter,
    plan::FilterPlan,
    style::{Paint, Style},
};
use serde_json::json;
use std::{hint::black_box, sync::Arc, time::Instant};
fn bench(name: &str, n: usize, mut run: impl FnMut(usize)) {
    for i in 0..32 {
        run(i);
    }
    let mut times = vec![];
    for _ in 0..9 {
        let start = Instant::now();
        for i in 0..n {
            run(black_box(i));
        }
        times.push(start.elapsed().as_nanos() / n as u128);
    }
    times.sort();
    println!("{name},{}", times[4]);
}
fn feature(width: usize) -> Feature {
    let keys = (0..width).map(|i| Arc::from(format!("key{i}"))).collect();
    let tags = (0..4).map(|i| [i, i]).chain([[0, 0]]).flatten().collect();
    Feature::new(Properties::tags(
        Arc::new(TagTable::new(keys, (0..4).map(|i| Value::Number(i as f64)).collect(), tags)),
        0..8,
    ))
}
fn main() {
    for path in std::env::args().skip(1) {
        let doc = Style::parse_lenient(serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap());
        let filters: Vec<_> = doc.layers().iter().filter_map(|l| l.filter().cloned()).collect();
        let mut groups = std::collections::BTreeMap::new();
        for l in doc.layers() {
            if let Some(f) = l.filter() {
                groups.entry((l.source(), l.source_layer())).or_insert_with(Vec::new).push(f.clone());
            }
        }
        let plans: Vec<_> = groups.values().map(|v| FilterPlan::new(v)).collect();
        let mut ranges_by_group = vec![];
        for p in &plans {
            let mut seen = vec![];
            for i in 0..60 {
                let r = p.scan(&Environment::at_zoom(14. + i as f64 / 60.)).zoom_range();
                if !seen.contains(&r) {
                    seen.push(r);
                }
            }
            ranges_by_group.push(seen.len());
        }
        eprintln!("ranges per group {ranges_by_group:?}");
        for moving in [false, true] {
            bench(&format!("groups-{}-{moving}", filters.len()), 120, |i| {
                let z = if moving { 14. + (i % 60) as f64 / 60. } else { 14. };
                let env = Environment::at_zoom(z);
                for p in &plans {
                    black_box(p.scan(&env));
                }
            });
        }
        let plan = FilterPlan::new(&filters);
        let mut ranges = vec![];
        for i in 0..60 {
            let range = plan.scan(&Environment::at_zoom(14. + i as f64 / 60.)).zoom_range();
            if !ranges.contains(&range) {
                ranges.push(range);
            }
        }
        eprintln!("{} filters, {} ranges", filters.len(), ranges.len());
        let f = feature(64);
        let mut out = vec![false; filters.len()];
        for i in 0..60 {
            let z = 14. + i as f64 / 60.;
            let mut ctx = ml_style_vm::EvalContext::new(&f);
            ctx.set_zoom(z);
            plan.scan(&Environment::at_zoom(z)).evaluate(&f, &mut out);
            for (filter, actual) in filters.iter().zip(&out) {
                assert_eq!(*actual, matches!(filter.evaluate(&ctx), Value::Bool(true)));
            }
        }
        bench(&format!("style-{}", filters.len()), 120, |i| {
            let env = Environment::at_zoom(14. + (i % 60) as f64 / 60.);
            black_box(plan.scan(&env));
        });
    }
    let f = feature(64);
    for dynamic in [false, true] {
        let filters: Vec<_> = (0..24)
            .map(|i| {
                let pred = json!(["has", format!("key{}", i % 4)]);
                let expr = if dynamic && i % 3 == 0 {
                    json!(["all", ["<", ["zoom"], 14.5], pred])
                } else {
                    json!(["step", ["zoom"], false, 14, pred, 15, false])
                };
                Arc::new(compile_filter(&expr, None).unwrap())
            })
            .collect();
        let plan = FilterPlan::new(&filters);
        for count in [0, 1, 128] {
            bench(&format!("sweep-{dynamic}-{count}"), 300, |i| {
                let env = Environment::at_zoom(14. + (i % 60) as f64 / 60.);
                let mut scan = plan.scan(&env);
                let mut out = [false; 24];
                for _ in 0..count {
                    scan.evaluate(&f, &mut out);
                    black_box(&out);
                }
                black_box(scan);
            });
        }
    }
    let doc = Style::parse_lenient(json!({"layers":[{"id":"a","type":"line","paint":{
        "line-width":["number",["get","key0"]],"line-offset":["number",["get","key1"]],
        "line-blur":["number",["get","key2"]],"line-gap-width":["number",["get","key3"]]
    }}]}));
    let props = doc.layers()[0]
        .prepare_properties([Paint::LineWidth, Paint::LineOffset, Paint::LineBlur, Paint::LineGapWidth])
        .unwrap();
    let filters = FilterPlan::new(
        &(0..4)
            .map(|i| Arc::new(compile_filter(&json!(["has", format!("key{i}")]), None).unwrap()))
            .collect::<Vec<_>>(),
    );
    let env = Environment::at_zoom(14.);
    for width in [4, 16, 64, 256, 1024] {
        bench(&format!("cold-pair-{width}"), 100, |_| {
            let f = feature(width);
            let mut fs = filters.scan(&env);
            let mut ps = props.scan(&env);
            let mut out = [false; 4];
            fs.evaluate(&f, &mut out);
            black_box(out);
            black_box(ps.evaluate(&f));
        });
        let f = feature(width);
        bench(&format!("fresh-pair-{width}"), 1000, |_| {
            let mut fs = filters.scan(&env);
            let mut ps = props.scan(&env);
            let mut out = [false; 4];
            fs.evaluate(&f, &mut out);
            black_box(out);
            black_box(ps.evaluate(&f));
        });
        let mut fs = filters.scan(&env);
        let mut ps = props.scan(&env);
        bench(&format!("warm-pair-{width}"), 10000, |_| {
            let mut out = [false; 4];
            fs.evaluate(&f, &mut out);
            black_box(out);
            black_box(ps.evaluate(&f));
        });
    }
}
