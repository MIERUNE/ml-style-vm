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

## Shared splits in multilingual labels

On 2026-12-25 we compared `0e5e05a` with the [label compiler](../../src/compiler/label.rs) change on macOS arm64, Rust 1.100.1, Node 26.13.0 and Wasm SIMD. The compiler follows a literal `match` through lazy bindings to find a chain of `join(split(...))` calls. When the selected string contains none of the split delimiters, every join returns that string. The existing guard sends separators, failed string assertions and oversized output back to the tree.

### Americana at z14

The [decoded tile traversal](renderer.md#reproduce-the-traversal) verified ordered matches and 429,420 property outputs against the MapLibre style specification evaluator 27.6.0. A separate counter build recorded 17,162 → 5,090 tree evaluations of `text-field`, including 8,295 → 114 for `road_label` and 2,480 → 977 for `park_label`. These counts exclude cache hits.

| Property work over 129 tiles | Baseline (ms) | Changed (ms) | Change |
| --- | ---: | ---: | ---: |
| Fixed and dynamic | 34.835 | 31.851 | −8.6% |
| Dynamic | 29.540 | 26.731 | −9.5% |
| Dynamic `text-field` alone | 10.355 | 7.728 | −25.4% |
| Other dynamic properties alone | 18.980 | 19.048 | +0.4% |

To repeat the comparison, use the Americana snapshot and tile order from the traversal above. Only five tile bodies matched the older manifest. The SHA-256 of the updated manifest in the same format was `5fc8ef16d3a728e88375f2bd15266a48cdcd8a392f1451250aba1f30c91304b4`. Keep the input files identical across builds.

In a local variant of [the benchmark](../../benches/renderer.rs), keep the verification pass and save the matched feature indices per tile and layer before timing. For each pass create fresh scans per tile and layer, evaluate fixed properties once and dynamic properties per match, and pass the returned slices to `black_box`. For the last two rows build separate plans by including or excluding `text-field`. Splitting plans can change cache eligibility, so the times need not add up. Rotate the four passes for six warmups and 15 measured rounds. Alternate the starting revision across four pairs of Node processes and take the median of the process medians. For counts only, record calls to `eval_tree` in [the scan](../../src/scan.rs) per dynamic output of the original plans.

### Names that need splitting

Names containing a delimiter now pay for the guard before the tree evaluates them. On 2026-12-25 we compared `1baca00` with `f3a6f9e` on native macOS arm64, using the nested `let` expression from `normalized_names(-1)` in the [label compiler tests](../../src/compiler/label.rs) with the `formatted` property type. Both sets have 4,096 features with object properties and distinct names. Each process takes the fastest of 15 rounds with eight passes over the features. The table gives the median of six alternating process pairs.

| Names | Baseline (ns) | Changed (ns) | Change |
| --- | ---: | ---: | ---: |
| Without a delimiter | 232.3 | 125.7 | −45.9% |
| All with `;` or `;;` | 382.1 | 435.5 | +14.0% |

The change pays off once about a third of the evaluated names have no delimiter. In the Americana traversal above, 70% of the `text-field` evaluations no longer reached the tree.

### Effect on rendering

With [ml2drender at 22950cd](https://github.com/MIERUNE/ml2drender/tree/22950cdb7b9b2a0781d1c011716072f93af09ef9/docs/measurements/integration/vm-replays) we found **no consistent frame time improvement**. Across Americana and Liberty in Tokyo and Berlin the changes in median thread CPU time ranged from −1.85% to +1.38% on first frames and −0.27% to +0.80% on subsequent frames. All 1,760 pairs of RGBA buffers matched, including warmups. Both builds used the same offline snapshot with 283 of 284 resources available. The linked Wasm grew from 4,996,256 to 4,997,712 bytes raw and from 1,767,962 to 1,768,551 bytes with `gzip -9 -n`.

For this check use the [12-tile inputs](columnar-filters.md) and the linked renderer's Wasm profile with SIMD. At each of z14 and z16 render five 512 × 512 frames alternating offsets +0.125 and +0.25, starting with a fresh renderer and retaining its cache through the other four frames. Include initialization in the first frame. Alternate build order per frame and round, discard two warmup rounds and measure nine rounds. Reverse the starting order across four Node processes and compare medians as above.
