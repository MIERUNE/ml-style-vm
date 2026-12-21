#![no_main]

#[cfg(not(fuzz_raw))]
mod mutator;

use ml_style_vm::{CanonicalTileId, EvalContext, Feature, GeometryType, Properties, Value, compile_expression};
use serde_json::{Value as Json, json};
use std::sync::LazyLock;
use std::time::{Duration, Instant};

// Flag unusually slow compilations or evaluations separately from libFuzzer's
// per-input timeout. Allow headroom for scheduling delays under load.
const SLOW: Duration = Duration::from_secs(1);
static FEATURES: LazyLock<Vec<Feature>> = LazyLock::new(features);
static SPECS: LazyLock<[Json; 4]> =
    LazyLock::new(|| [json!({}), json!({"type":"number"}), json!({"type":"boolean"}), json!({"type":"string"})]);

fn features() -> Vec<Feature> {
    let Value::Object(props) = Value::from_json(&json!({"x": 2, "y": -0.0, "class": "road", "name": "ab"})) else {
        unreachable!()
    };
    let shapes: [(GeometryType, Vec<Vec<[f64; 2]>>); 4] = [
        (GeometryType::Point, vec![vec![[4096.0, 4096.0]]]),
        (GeometryType::LineString, vec![vec![[0.0, 0.0], [8192.0, 8192.0], [100.0, 8000.0]]]),
        (GeometryType::Polygon, vec![vec![[0.0, 0.0], [8192.0, 0.0], [8192.0, 8192.0], [0.0, 0.0]]]),
        // Rings without area, which classify into no polygon.
        (
            GeometryType::Polygon,
            vec![vec![[1.0, 1.0], [1.0, 1.0], [1.0, 1.0]], vec![[2.0, 2.0], [2.0, 2.0], [2.0, 2.0]]],
        ),
    ];
    shapes
        .into_iter()
        .map(|(ty, geometry)| {
            let mut input = Feature::new(Properties::Object(props.clone()));
            input.geometry_type = Some(ty);
            input = input.with_geometry(geometry);
            input
        })
        .collect()
}

/// # Safety
/// libFuzzer supplies a readable buffer of `size` bytes for this call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn LLVMFuzzerTestOneInput(data: *const u8, size: usize) -> i32 {
    if size == 0 {
        return -1;
    }
    let bytes = unsafe { std::slice::from_raw_parts(data, size) };
    let Ok(input) = serde_json::from_slice::<Json>(bytes) else { return -1 };
    let canonical = Some(CanonicalTileId { z: 3, x: 4, y: 2 });
    for spec in SPECS.iter() {
        let start = Instant::now();
        let compiled = compile_expression(&input, spec, None);
        assert!(start.elapsed() < SLOW, "compiling took {:?}", start.elapsed());
        let Ok(expr) = compiled else { continue };
        for feature in FEATURES.iter() {
            for zoom in [0., 2., 14.5] {
                let ctx = {
                    let mut input = EvalContext::at_zoom(zoom).with_feature(feature);
                    input.canonical = canonical;
                    input
                };
                let start = Instant::now();
                let _ = expr.try_evaluate(&ctx);
                assert!(start.elapsed() < SLOW, "evaluating took {:?}", start.elapsed());
            }
        }
    }
    0
}
