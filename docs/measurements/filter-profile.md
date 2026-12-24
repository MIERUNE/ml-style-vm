---
type: Measurement
title: "Real-tile filter profile, 2026-12-20"
status: stable
---

# Real-tile filter profile, 2026-12-20

c16d560 with the filter harness, macOS arm64, rustc 1.100.1, Node 26.13.0, Wasm SIMD. A and B are OpenMapTiles 14/8803/5377 and 14/14554/6452 from the [renderer fixtures](https://github.com/MIERUNE/ml-style-vm/blob/833b0280710a728a5d7ed1e4e47be3052ca1dd3f/docs/render/integration/renderer.md). Inputs are decoded once. All numbers exclude MVT, style parsing, paint and layout. No evaluation changes.

## Persistent groups on native

The local ml2drender checkout c7a397f creates filter groups at style load
and caches results per group and tile in crates/core/src/render/mod.rs.
It pins a different VM revision (b8ac640). This experiment exercises the
same FilterGroup calling pattern on this repository's VM. It measures a
renderer result-cache miss with persistent groups.

Each visible filtered group alternates A and B with independent dictionaries.
Display and filter zoom are both 14. After 80 alternating warmups, report
61 samples per tile. Sum is the median of per-round sums over groups, in
microseconds. Rows include group lookup, scanning and result destruction.
Absent source layers incur only the benchmark lookup. Unfiltered layers
and external renderer caches are excluded.

| Style | Tile | Sum μs | transportation μs | poi μs |
|---|---|---:|---:|---:|
| Americana | A | 63.83 | 13.75 | 42.67 |
| Americana | B | 55.50 | 14.58 | 27.92 |
| Liberty | A | 16.21 | 11.75 | — |
| Liberty | B | 18.46 | 11.92 | — |

Americana poi accounts for about 50–67% of the summed time. Profile its
class/subclass grouping and tree evaluation separately before changing the
VM. Liberty spends about 65–72% on transportation. Two alternating tiles
can reuse more rows than a long traversal. These are single-process
observations, with no claim about frame time.

## Fresh Matcher by source layer

The direct Matcher experiment includes unfiltered visible layers. Below
are sums of per-source medians in μs (80 warmups, 61 measured). Setup is
Matcher::new. Bind is first scan(), including lazy interval compilation
and worker creation. Cold is first evaluate_many plus result and worker
drop. Repeat includes scan and evaluation on the same Matcher and same
tile. Matcher destruction is excluded. Timings use default features.

| Engine | Fixture | Setup | Bind | Cold | Repeat |
|---|---|---:|---:|---:|---:|
| Native | Americana A | 156.08 | 1097.49 | 215.28 | 73.56 |
| Native | Americana B | 159.62 | 1107.38 | 214.30 | 53.13 |
| Native | Liberty A | 13.46 | 50.84 | 21.12 | 16.12 |
| Wasm | Americana A | 213.11 | 1812.50 | 288.77 | 93.58 |
| Wasm | Americana B | 209.29 | 1758.00 | 308.91 | 87.32 |
| Wasm | Liberty A | 15.96 | 70.58 | 26.05 | 20.09 |

For Americana A, transportation alone spends 1073 μs native and 1777 μs Wasm in bind. The [boundary experiment](https://github.com/MIERUNE/ml-style-vm/blob/833b0280710a728a5d7ed1e4e47be3052ca1dd3f/docs/render/integration/boundary.md) builds fresh matchers inside every evaluation. Retain plans across tiles as a separate control before projecting those results onto a persistent worker.

## Work counts

Separate builds with internal-filter-profile reset counters after binding
and snapshot them after the first evaluation. Native and Wasm agreed.
Pairs count visible filtered layers times features within each source layer.
Shared counts pairs with a repeated filter Arc beyond its first occurrence.
The constraints column tests may_match independently at the exact zoom
for every pair. It is a potential rejection rate. The real dispatcher
uses a subset of constraints. Its denominator counts residual filter slots
on rows reaching interval evaluation after equality routing, sharing and
row reuse. Candidates count slots in the common and selected groups.

| Fixture | Pairs | Shared | Constraints rejected | Before dispatch | Candidates | Dispatch reduction |
|---|---:|---:|---:|---:|---:|---:|
| Americana A | 135008 | 12348 | 130272 (96.5%) | 28256 | 12870 | 54.5% |
| Americana B | 131404 | 12143 | 126018 (95.9%) | 28969 | 13799 | 52.4% |
| Liberty A | 26205 | 8551 | 24702 (94.3%) | 1005 | 569 | 43.4% |

| Fixture | Fused slots / successful batches | Bytecode calls / dispatch attempts | Instructions | Branch ops | Input tags | String ID calls |
|---|---:|---:|---:|---:|---:|---:|
| Americana A | 12608 / 2197 | 2328 / 2459 | 36727 | 32000 | 9524 | 671 |
| Americana B | 13605 / 2448 | 2545 / 2642 | 41183 | 34832 | 10330 | 645 |
| Liberty A | 560 / 41 | 50 / 50 | 582 | 483 | 162 | 54 |

A dispatch attempt counts one batch or individual expression, including
attempts without a compiled program. All bytecode calls returned fast results
on these fixtures. The 131 and 97 remaining Americana attempts were in poi.
There were no reported runtime bailouts. Branch ops count explicit two-way
bytecode instructions, including tests on encoded IDs. Input tags sum tag
slice lengths presented to dictionary fill. String ID calls count
InputLayout::string_id lookups. These counts exclude other paths such as
tree string comparisons. They cannot establish CPU time shares for string
comparison, tag lookup, branching or instruction dispatch.

Every fresh and repeated ordered match list agreed with scalar evaluation.
No true match failed may_match. Pair mode also checked every visible
group member against scalar results on A, B, A before timing.

## Reproduction

Use the same STYLES and TILES as the [renderer benchmark](https://github.com/MIERUNE/ml-style-vm/blob/833b0280710a728a5d7ed1e4e47be3052ca1dd3f/docs/render/integration/renderer.md#reproduction). The original timings used default features. The [current harness](../../benches/filters.rs) requires `internal-testing` because `Matcher` is now internal. The Wasm runner selects this feature automatically. Use `internal-filter-profile` (Wasm `--counts`) for counters in a separate run. Sum counts and phase medians across source layers for the tables above.

```sh
a="$TILES/14-8803-5377.mvt"
b="$TILES/14-14554-6452.mvt"
profile_filters() {
    cargo bench --locked --bench filters --features internal-testing -- --mvt 14 openmaptiles "$@"
    cargo bench --locked --bench filters --features internal-filter-profile -- --mvt 14 openmaptiles "$@"
    node benches/wasm.ts --simd --filters --mvt 14 openmaptiles "$@"
    node benches/wasm.ts --simd --filters --counts --mvt 14 openmaptiles "$@"
}
profile_filters "$a" "$STYLES/americana.json" "$STYLES/liberty.json"
profile_filters "$b" "$STYLES/americana.json"
cargo bench --locked --bench filters --features internal-testing -- --pair 14 openmaptiles "$a" "$b" "$STYLES/americana.json" "$STYLES/liberty.json"
```
