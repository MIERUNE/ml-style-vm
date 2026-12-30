//! One fill opacity and color, using the same benchmark loop on native and Wasm.
use ml_style_vm::{
    Environment, EvalContext, Feature, Properties, TagTable, Value,
    plan::{PaintColumn, PaintScan},
    style::{CompiledLayers, Paint},
};
use serde_json::json;
use std::{hint::black_box, sync::Arc};
#[allow(dead_code)]
#[path = "../../benches/support/timing.rs"]
mod timing;

#[cfg(target_arch = "wasm32")]
use timing::now;

// Exclude time descheduled on a busy host. Only the standalone native
// measurement package depends on libc.
#[cfg(not(target_arch = "wasm32"))]
fn now() -> f64 {
    let mut t = std::mem::MaybeUninit::uninit();
    // SAFETY: clock_gettime initializes the supplied timespec on success.
    let t = unsafe {
        assert_eq!(libc::clock_gettime(libc::CLOCK_THREAD_CPUTIME_ID, t.as_mut_ptr()), 0);
        t.assume_init()
    };
    t.tv_sec as f64 * 1000. + t.tv_nsec as f64 / 1e6
}

#[cfg_attr(target_arch = "wasm32", unsafe(no_mangle))]
pub extern "C" fn run_benchmarks() {
    const N: usize = 100_000;
    let env = Environment::at_zoom(12.);
    for kind in ["id", "property", "tags", "several", "computed"] {
        let input = match kind {
            "property" | "tags" => json!(["get", "key"]),
            "computed" => json!(["+", 1, ["id"]]),
            _ => json!(["id"]),
        };
        let expr = if kind == "several" {
            json!([
                "interpolate",
                ["linear"],
                input,
                0,
                "red",
                20000,
                "blue",
                50000,
                "lime",
                80000,
                "black",
                100000,
                "white"
            ])
        } else {
            json!(["interpolate", ["linear"], input, 0, "#e41a1c", 100000, "#377eb8"])
        };
        let (layers, errors) = CompiledLayers::compile(&json!({"version":8,"layers":[
            {"id":"p","type":"fill","source":"s","paint":{"fill-opacity":0.7,"fill-color":expr}}
        ]}));
        assert!(errors.is_empty());
        let layer = &layers[0];
        let plan = layer.property_plan([Paint::FillOpacity, Paint::FillColor]);
        let mut scan = PaintScan::<1>::new(&plan, &env).unwrap();
        let tags = Arc::new(TagTable::new(
            vec!["key".into()],
            (0..8).map(|i| Value::Number(i as f64 * 12000.)).collect(),
            (0..8).flat_map(|i| [0, i]).collect(),
        ));
        let empty = Properties::default();
        let features: Vec<_> = (0..N)
            .map(|i| {
                let p = match kind {
                    "property" => {
                        let Value::Object(o) = Value::from_json(&json!({"key":i})) else { unreachable!() };
                        Properties::Object(o)
                    }
                    "tags" => {
                        let start = (i % 8) as u32 * 2;
                        Properties::tags(tags.clone(), start..start + 2)
                    }
                    _ => empty.clone(),
                };
                Feature::new(p).with_id(Value::Number(i as f64))
            })
            .collect();
        let mut color = vec![[[0f64; 4]; 1]; N];
        let mut opacity = vec![[0f64]; N];
        let mut times = [0.; 9];
        for i in 0..11 {
            let start = now();
            scan.write(
                features.iter().map(|f| (f, None)),
                &mut [PaintColumn::Number(&mut opacity), PaintColumn::Color(&mut color)],
            )
            .unwrap();
            black_box((&opacity, &color));
            let elapsed = now() - start;
            if i >= 2 {
                times[i - 2] = elapsed;
            }
        }
        times.sort_unstable_by(f64::total_cmp);
        for ((f, &[o]), &[rgba]) in features.iter().zip(&opacity).zip(&color) {
            let ctx = EvalContext::new(f);
            assert_eq!(o, 0.7);
            assert_eq!(
                rgba.map(f64::to_bits),
                layer.paint(Paint::FillColor).evaluate(&ctx).as_color().unwrap().premultiplied_rgba().map(f64::to_bits)
            );
        }
        timing::report(&format!("[\"{kind}\",{}]", times[4]));
    }
}
fn main() {
    #[cfg(not(target_arch = "wasm32"))]
    run_benchmarks();
}
