//! Share of composite paint/layout evaluation spent at z+1 on matched real-tile features.
//! Usage: cargo run --release --example p1zoom -- STYLE.json TILE.mvt [ZOOM]
#[path = "../benches/support/mvt.rs"]
mod mvt;
use ml_style_vm::{EvalContext, plan::{Matcher, PropertyPlan}, style::Style};
use std::{hint::black_box, time::Instant};
fn main() {
    let a: Vec<String> = std::env::args().collect();
    let z: f64 = a.get(3).map_or(14., |s| s.parse().unwrap());
    let style = Style::parse_lenient(serde_json::from_slice(&std::fs::read(&a[1]).unwrap()).unwrap());
    let tile = mvt::Input::decode(&std::fs::read(&a[2]).unwrap(), "openmaptiles".into(), z);
    let ctx = EvalContext::at_zoom(z);
    let env = ctx.environment();
    // Per source-layer: visible layers, matcher, composite plan and source plan per layer.
    let mut work = vec![];
    let (mut composite_props, mut source_props) = (0, 0);
    for (name, features) in &tile.layers {
        let layers: Vec<_> = style.layers().iter().filter(|l| l.source() == Some("openmaptiles") && l.source_layer() == Some(name.as_str()) && !l.is_hidden(&ctx) && !l.needs_geometry()).collect();
        if layers.is_empty() { continue; }
        let m = Matcher::new(layers.iter().copied()).unwrap().scan(env).evaluate_many(features, |f| (&f.properties, f.geometry_type.unwrap()));
        let mut per = vec![];
        for (i, l) in layers.iter().enumerate() {
            // Source: every feature-dependent value without zoom, plus composite layout (one zoom in GL JS).
            // Composite: paint values that also vary with zoom; GL JS packs both endpoints for these.
            let dynamic = |v: &&ml_style_vm::PropertyValue| !v.is_feature_constant();
            let c: Vec<_> = l.paint_properties().values().filter(dynamic).filter(|v| !v.is_zoom_constant()).collect();
            let s: Vec<_> = l.paint_properties().values().filter(dynamic).filter(|v| v.is_zoom_constant())
                .chain(l.layout_properties().values().filter(dynamic)).collect();
            composite_props += c.len(); source_props += s.len();
            per.push((m.features(i).to_vec(), PropertyPlan::new(c), PropertyPlan::new(s)));
        }
        work.push((features, per));
    }
    let env1 = EvalContext::at_zoom(z + 1.);
    let env1 = env1.environment();
    let (mut pairs, mut srcrows) = (0, 0);
    for (_, per) in &work { for (ids, c, s) in per { if c.output_count() > 0 { pairs += ids.len() * c.output_count(); } if s.output_count() > 0 { srcrows += ids.len() * s.output_count(); } } }
    let run = |which: u8| {
        let t = Instant::now();
        for (features, per) in &work {
            for (ids, c, s) in per {
                if ids.is_empty() { continue; }
                match which {
                    0 => if s.output_count() > 0 { let mut sc = s.scan(env); for &i in ids { black_box(sc.evaluate(&features[i])); } },
                    1 => if c.output_count() > 0 { let mut sc = c.scan(env); for &i in ids { black_box(sc.evaluate(&features[i])); } },
                    _ => if c.output_count() > 0 { let mut sc = c.scan(env1); for &i in ids { black_box(sc.evaluate(&features[i])); } },
                }
            }
        }
        t.elapsed().as_secs_f64() * 1e6
    };
    let mut s = vec![[0.; 3]; 0];
    for r in 0..120 { let mut x = [0.; 3]; for k in if r % 2 == 0 { [0u8, 1, 2] } else { [2, 1, 0] } { x[k as usize] = run(k); } if r >= 20 { s.push(x); } }
    let med = |k: usize| { let mut v: Vec<f64> = s.iter().map(|x| x[k]).collect(); v.sort_by(f64::total_cmp); v[v.len() / 2] };
    println!("props: composite paint {composite_props}, other dynamic {source_props}; matched outputs: composite {pairs} per endpoint, source {srcrows}");
    println!("us/tile: other dynamic {:.1} | composite paint at z {:.1} | composite at z+1 {:.1} | z+1 share of property time {:.0}%",
        med(0), med(1), med(2), 100. * med(2) / (med(0) + med(1) + med(2)));
}
