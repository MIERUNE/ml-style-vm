//! Allocation budgets for warmed evaluation, isolated from library and benchmark builds.
//! The verification backend also evaluates a reference tree and has different costs.
#![cfg(all(feature = "std", not(feature = "internal-verify-vm"), not(target_arch = "wasm32")))]

use ml_style_vm::{
    EvalContext, Feature, Properties, TagTable, Value, compile_expression, compile_filter,
    plan::FilterPlan,
    style::{CompiledLayers, Paint},
};
use serde_json::json;
use std::{
    alloc::{GlobalAlloc, Layout, System},
    cell::Cell,
    hint::black_box,
    sync::Arc,
};

thread_local! {
    // Allocator callbacks must not allocate or unwind, including during thread teardown.
    static COUNTS: Cell<Option<(usize, usize)>> = const { Cell::new(None) };
}

struct Counter;
#[global_allocator]
static ALLOCATOR: Counter = Counter;

fn record(bytes: usize) {
    let _ = COUNTS.try_with(|counts| {
        if let Some((n, total)) = counts.get() {
            counts.set(Some((n.saturating_add(1), total.saturating_add(bytes))));
        }
    });
}

// SAFETY: every request is forwarded unchanged to System, including the original
// layout for deallocation and reallocation. The counter never accesses the pointers.
unsafe impl GlobalAlloc for Counter {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        record(layout.size());
        unsafe { System.alloc(layout) }
    }
    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        record(layout.size());
        unsafe { System.alloc_zeroed(layout) }
    }
    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        record(size);
        unsafe { System.realloc(ptr, layout, size) }
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        unsafe { System.dealloc(ptr, layout) }
    }
}

fn measure(name: &str, mut f: impl FnMut()) -> (usize, usize) {
    f();
    COUNTS.set(Some((0, 0)));
    f();
    let counts = COUNTS.replace(None).unwrap();
    eprintln!("{name}: {} allocations, {} bytes requested", counts.0, counts.1);
    counts
}

#[test]
fn warmed_feature_evaluation() {
    assert!(
        measure("counter check", || {
            black_box(vec![1u8; 256]);
        })
        .1 >= 256
    );
    let style = json!({"version":8,"sources":{"s":{"type":"vector","tiles":["local://tiles"]}},
        "layers":[{"id":"roads","source":"s","source-layer":"roads","type":"line",
            "paint":{"line-width":["step",["number",["get","rank"]],1,5,3],"line-color":["match",["get","class"],"road","red","blue"]}}]});
    measure("compile layers", || {
        black_box(CompiledLayers::compile(&style));
    });
    let (layers, diagnostics) = CompiledLayers::compile(&style);
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    let paint = layers[0].prepare_properties([Paint::LineWidth, Paint::LineColor]).unwrap();
    let filters = [json!(["==", ["get", "class"], "road"]), json!([">", ["get", "rank"], 5])]
        .map(|f| Arc::new(compile_filter(&f, None).unwrap()));
    let plan = FilterPlan::new(&filters);
    let label =
        compile_expression(&json!(["concat", "road: ", ["get", "class"]]), &json!({"type": "string"}), None).unwrap();
    let table = Arc::new(TagTable::new(
        vec!["class".into(), "rank".into()],
        vec!["road".into(), "path".into(), Value::Number(3.), Value::Number(8.)],
        vec![0, 0, 1, 2, 0, 1, 1, 3],
    ));
    let tags = [0, 4].map(|i| Feature::new(Properties::tags(table.clone(), i..i + 4)));
    let objects = tags.each_ref().map(|f| Feature::new(Properties::Object(f.properties.to_object())));
    let ctx = EvalContext::at_zoom(12.);
    for (name, rows) in [("object", objects), ("tags", tags)] {
        let mut scan = plan.scan(ctx.environment());
        let mut properties = paint.scan(ctx.environment());
        let mut out = [false; 2];
        // Generated text may allocate. Report the cost without fixing an allocator-specific budget.
        measure(&format!("{name} labels"), || {
            for i in 0..10_000 {
                let input = ctx.clone().with_feature(black_box(&rows[i % 2]));
                black_box(label.evaluate(&input));
            }
        });
        let direct = measure(&format!("{name} direct"), || {
            for i in 0..10_000 {
                let input = ctx.clone().with_feature(black_box(&rows[i % 2]));
                assert_eq!(filters[0].evaluate(&input).is_truthy(), i % 2 == 0);
            }
        });
        let batch = measure(&format!("{name} filters"), || {
            for i in 0..10_000 {
                scan.evaluate(black_box(&rows[i % 2]), &mut out);
                assert_eq!(out, [i % 2 == 0, i % 2 != 0]);
            }
        });
        let features: Vec<_> = rows.iter().cycle().take(10_000).cloned().collect();
        let mut results = vec![false; features.len() * filters.len()];
        let many = measure(&format!("{name} evaluate_many"), || {
            scan.evaluate_many(black_box(&features), &mut results);
        });
        assert!(results.as_chunks::<4>().0.iter().all(|v| *v == [true, false, false, true]));
        let values = measure(&format!("{name} paint"), || {
            for i in 0..10_000 {
                let row = properties.evaluate(black_box(&rows[i % 2]));
                assert_eq!(row[0].as_f64(), Some(if i % 2 == 0 { 1. } else { 3. }));
            }
        });
        assert_eq!([direct, batch, many, values], [(0, 0); 4], "{name}");
    }
}

#[test]
fn scalar_color_ramps_return_values_without_allocating() {
    let table = Arc::new(TagTable::new(vec!["x".into()], vec![Value::Number(0.5)], vec![0, 0]));
    let f = Feature::new(Properties::tags(table, 0..2));
    let mut ctx = EvalContext::new(&f);
    for input in [json!(["zoom"]), json!(["number", ["get", "x"]])] {
        let e = compile_expression(
            &json!(["interpolate", ["linear"], input, 0, "red", 1, "blue"]),
            &json!({"type":"color"}),
            None,
        )
        .unwrap();
        let counts = measure("direct color", || {
            for i in 0..1024 {
                ctx.set_zoom(i as f64 / 1023.);
                black_box(e.evaluate_color(&ctx).unwrap());
            }
        });
        assert_eq!(counts, (0, 0));
    }
}
