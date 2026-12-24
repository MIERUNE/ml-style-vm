---
type: Measurement
title: "Label expressions with `let` and `split`"
status: stable
---

# Label expressions with `let` and `split`

Measured 2026-12-18 on macOS arm64 (Apple M4 Pro) with Rust 1.100.1.
The change is a85a705 (#16) and its parent 57d3b3a is the baseline.
It evaluates `let` bindings that are read once in place and lets `join`
and `at` consume `split` without building an array when the text does
not contain the delimiter.

The workload is the `text-field` that 15 layers of OSM Americana share.
It binds a name with `let` and normalizes separators with three nested
`split` and `join` pairs. The tree evaluator runs it. The style is the
`americana.json` snapshot in `benches/styles.sha256`. The tile is an
uncompressed OpenMapTiles tile at zoom 14 with SHA-256 `2bb2a821…a877f68`.
Its coordinates were not recorded.

| Source layer | Features | 57d3b3a | a85a705 |
| --- | ---: | ---: | ---: |
| `poi` | 5,483 | 953 ns | 428 ns |
| `transportation_name` | 193 | 1,143 ns | 529 ns |

Times are per feature. Each cell is the median of three processes that
alternated between the revisions. Each process reports the best of seven
rounds of 20 passes over the layer. The three results per cell spanned
953 to 963, 422 to 430, 1,141 to 1,285 and 527 to 532 ns.

The machine was busy during these runs, so read the ratio and not the
absolute times. An earlier run of the same loop on a quieter machine gave
860 to 306 ns for `poi` and 809 to 442 ns for `transportation_name`.

## Checks

- Every feature-dependent filter, layout and paint expression of eight
  public styles was evaluated on the same tile with both revisions, about
  1.15 million evaluations. Values, error messages and error paths were
  identical. The comparison driver is not in the repository.
- The CI benchmark for #16 reported no metric past both thresholds. Its
  suites contain no expression of this shape.
- The CI size report for #16 showed the release `styles.wasm` 1,647 bytes
  larger gzip-compressed (0.28%) and 2,677 bytes smaller uncompressed.

## Reproduction

Save the driver below as `examples/text_field.rs` in a checkout of each
revision. It is not part of the repository.

```sh
tile=/absolute/path/to/14-x-y.pbf
style=/absolute/path/to/americana.json
cargo run --release --example text_field -- "$tile" "$style" poi transportation_name
```

Use a separate build directory per revision and alternate the two
binaries. Any uncompressed OpenMapTiles tile with named POIs exercises the
same path, with different feature counts.

```rust
#[path = "../benches/support/mvt.rs"]
mod mvt;
use ml_style_vm::{EvalContext, compile_property_expression};
use serde_json::{Value, json};
use std::{collections::BTreeMap, hint::black_box, time::Instant};

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let tile = mvt::Input::decode(&std::fs::read(&a[0]).unwrap(), "openmaptiles".into(), 14.);
    let style: Value = serde_json::from_slice(&std::fs::read(&a[1]).unwrap()).unwrap();
    // The text-field shared by the most layers.
    let mut count = BTreeMap::<String, usize>::new();
    for layer in style["layers"].as_array().unwrap() {
        if let Some(field) = layer["layout"].get("text-field") {
            *count.entry(field.to_string()).or_default() += 1;
        }
    }
    let (field, layers) = count.iter().max_by_key(|(_, n)| **n).unwrap();
    let spec = json!({"type": "formatted", "default": "", "tokens": true, "property-type": "data-driven",
        "expression": {"interpolated": false, "parameters": ["zoom", "feature"]}});
    let e = compile_property_expression(&serde_json::from_str(field).unwrap(), &spec, None).unwrap();
    println!("text-field shared by {layers} layers");
    for layer in &a[2..] {
        let features = &tile.layers[layer];
        let mut best = f64::MAX;
        for _ in 0..7 {
            let t = Instant::now();
            for _ in 0..20 {
                let mut ctx = EvalContext::at_zoom(14.);
                for f in features {
                    ctx.set_feature(f);
                    black_box(e.evaluate(&ctx));
                }
            }
            best = best.min(t.elapsed().as_secs_f64() * 1e9 / (20 * features.len()) as f64);
        }
        println!("{layer}: {} features, {best:.0} ns/feature", features.len());
    }
}
```
