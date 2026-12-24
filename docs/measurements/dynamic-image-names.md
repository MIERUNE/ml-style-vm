---
type: Measurement
title: "Dynamic image names"
status: stable
---

# Dynamic image names

Measured on macOS arm64 with Rust 1.100.1 on 2026-12-23 against fcaf81e.
The specialized label evaluator can build image names from literal text,
feature properties and global state. It uses the typed expression's existing
branch tables. A failed conversion returns to the tree before resolving the
name. Multiple image candidates in a coalesce still use the tree so an
earlier lookup cannot be replayed on a later failure.

## Synthetic evaluation

Median CPU time per evaluation fell from 130.8 to 114.5 ns. The median
paired change was −12.9%, with 15 of 15 pairs faster. This measures name
construction and resolution without a host callback. It does not estimate
end-to-end rendering time.

Build the same example in both checkouts with
`cargo build --release --locked --no-default-features --example image_probe`.
Put the following in a new `examples/image_probe.rs` for this measurement.

```rust
use ml_style_vm::{EvalContext, Feature, Properties, Value, compile_expression};
use serde_json::json;
use std::hint::black_box;

fn main() {
    let expr = compile_expression(
        &json!([
            "image",
            ["concat", "marker-", ["get", "rank"], "-", ["get", "name"]]
        ]),
        &json!({"type":"resolvedImage"}),
        None,
    )
    .unwrap();
    let data: Vec<_> = (0..64)
        .map(|i| {
            let Value::Object(values) = Value::from_json(&json!({"rank":i,"name":"city"})) else {
                panic!()
            };
            Feature::new(Properties::Object(values))
        })
        .collect();
    for i in 0..262144 {
        black_box(expr.try_evaluate(&EvalContext::new(&data[i % 64])).unwrap());
    }
}
```

Run each executable once per pair, alternating order. Discard three warmup
pairs and collect 15 pairs. Divide each child process's user plus system
CPU time (including startup) by 262,144. Compute the median of the ratios
separately from the two medians.

## Wasm size

Build the existing evaluation benchmark in each checkout.

```sh
RUSTFLAGS="-C target-feature=-simd128" cargo build --locked --release \
  --target wasm32-unknown-unknown --no-default-features --bench evaluate
find target/wasm32-unknown-unknown/release -name 'evaluate*.wasm'
```

The raw size changed from 1,103,278 to 1,109,252 bytes.
With `gzip -nc4` the size changed from 408,554 to 410,873 bytes (+2,319).
