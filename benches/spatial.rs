use ml_style_vm::GeometryType;
use ml_style_vm::{CanonicalTileId, EvalContext, Feature, compile_expression};
use serde_json::{Value, json};
use std::{f64::consts::TAU, hint::black_box, time::Instant};
#[path = "support/ci.rs"]
mod ci;

const CALLS: usize = 10_000;

fn ring(center: f64, radius: f64) -> Vec<[f64; 2]> {
    (0..=256)
        .map(|i| {
            let angle = (i % 256) as f64 * TAU / 256.;
            [center + radius * angle.cos(), center + radius * angle.sin()]
        })
        .collect()
}

fn measure(input: &Value, ty: GeometryType, geometry: Vec<Vec<[f64; 2]>>) {
    let expr = compile_expression(input, &json!({}), None).unwrap();
    let mut feature = Feature::default();
    feature.geometry_type = Some(ty);
    let paths = geometry;

    let ctx = EvalContext::default().with_feature(&feature);
    let shape = Shape::new(&feature, CanonicalTileId { z: 0, x: 0, y: 0 }, paths);

    let expected = expr.try_evaluate_spatial(&ctx, &shape.row()).unwrap();
    assert!(expected.is_truthy(), "{input} returned {expected:?}");
    let mut times = Vec::new();
    let rounds = if ci::SAMPLING { 3 } else { 9 };
    for _ in 0..rounds {
        let start = Instant::now();
        for _ in 0..CALLS {
            black_box(expr.try_evaluate_spatial(black_box(&ctx), &shape.row()).unwrap());
        }
        times.push(start.elapsed());
    }
    times.sort_unstable();
    let elapsed = times[rounds / 2];
    let op = input[0].as_str().unwrap();
    if ci::SAMPLING {
        ci::record(&format!("{op}/{ty}"), elapsed.as_secs_f64() * 1e9 / CALLS as f64);
    } else {
        println!("{op} {ty}, {CALLS} calls: {elapsed:?}");
    }
}

fn main() {
    if !std::env::args().any(|arg| arg == "--bench") {
        return;
    }
    let within = json!(["within", {"type": "Polygon", "coordinates": [ring(0., 10.)]}]);
    measure(&within, GeometryType::Point, vec![vec![[4096., 4096.]]]);
    measure(&within, GeometryType::LineString, vec![vec![[4096., 4096.], [4100., 4100.]]]);
    let distance = json!(["distance", {"type": "Point", "coordinates": [20., 10.]}]);
    measure(&distance, GeometryType::Polygon, vec![ring(4096., 200.)]);
}

#[path = "../tests/support/spatial.rs"]
mod spatial;
use spatial::Shape;
