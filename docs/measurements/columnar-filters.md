---
type: Measurement
title: Dictionary-coded filter groups across tiles
status: stable
---

# Dictionary-coded filter groups across tiles

The [benchmark](../../benches/columnar.rs) compares three paths in one executable. Each keeps separate FilterGroup instances. The baseline uses the previous matcher, exact grouping preserves scalar values, and predicate grouping also merges values that every use of that property treats identically. It checks ordered results against the baseline for every tile and participating layer before timing.

The input consists of 12 public OpenFreeMap tiles from Tokyo and Berlin at z14 and the Americana and Liberty snapshots in [the style manifest](../../benches/styles.sha256). Display zoom selects layers at z14 or z16. Filters always evaluate at tile zoom 14. These are repeated scans of decoded inputs with both styles compiled ahead of time. The benchmark excludes clipping, rendering, initial planning and first visits.

## Method

Run on macOS arm64 with Rust 1.100.1, Node 26.13 and Wasm SIMD enabled. Each process rotates the order of the three paths over 48 traversals and discards the first 15. The reported total sums the per-source-layer medians divided by 12. A missing source layer contributes no work. The table uses the median of three process totals in µs per tile.

## Results

| Engine | Style | Display zoom | Baseline | Exact grouping | Predicate grouping | Change from baseline |
|---|---|---:|---:|---:|---:|---:|
| Wasm SIMD | Americana | 14 | 181.97 | 128.06 | 128.28 | −29.5% |
| Wasm SIMD | Americana | 16 | 181.78 | 127.99 | 129.03 | −29.0% |
| Wasm SIMD | Liberty | 14 | 77.02 | 60.05 | 59.76 | −22.4% |
| Wasm SIMD | Liberty | 16 | 450.52 | 434.91 | 118.64 | −73.7% |
| Native | Americana | 14 | 192.24 | 99.26 | 95.34 | −50.4% |
| Native | Americana | 16 | 195.91 | 100.86 | 101.07 | −48.4% |
| Native | Liberty | 14 | 59.65 | 47.09 | 47.11 | −21.0% |
| Native | Liberty | 16 | 341.54 | 324.05 | 78.70 | −77.0% |

Most of the Americana improvement comes from grouping by exact input values. Liberty at z16 benefits from combining ranks between comparison boundaries. Its POI scan took 401.11, 403.06 and 87.13 µs respectively on Wasm. For Liberty at z14, POI reads just one property and keeps the previous implementation. Its baseline and predicate times were 36.61 and 36.56 µs on Wasm, 26.15 and 26.25 µs on native.

## Space and correctness

The allocation test for 10,000 nonmatching tagged features requested 27 bytes in three allocations on the final implementation. The prototype requested 20,029 bytes. The final path appends matches immediately without a per-feature ID array. It retains at most 4,096 groups per matcher, up to 8,192 distinct value codes and separate limits on string and output storage. It discards partial output before retrying on a change of dictionary or an unsupported value. Regression tests cover late fallback, numeric boundaries, changes in filter zoom and 1,500 generated styles each evaluated over two dictionaries.

The release SIMD `tiles` benchmark grew from 1,693,268 to 1,738,645 bytes raw and from 610,435 to 622,774 bytes with gzip level 4 relative to `0f1f175`. This is a 12,339-byte compressed increase. The initial four-width prototype measured 623,451 bytes compressed. The two-width implementation retains the fast path for groups of up to four inputs. The benchmark size depends on compiler inlining and the exported entry points. This measurement does not predict the change in a linked renderer.

## Changing display zoom

A local experiment based on `e553132` tested whether a matcher could keep grouped results when only the display zoom changed. The [0.2 implementation](../../src/style/batch/matcher/columnar.rs) keys reuse on both display and filter zoom. The prototype kept the matcher for the same visible layers and keyed reuse on the effective filter zoom alone. Without an explicit override, the effective filter zoom follows the display zoom. Every variant still translated dictionary indices for each tile.

We alternated display zoom between `z + 0.125` and `z + 0.25` with filter zoom fixed at 14. Three variants of predicate grouping ran in rotation in one binary, each with its own matcher. The third also reused the buffers for key slots and value codes. All three produced the same ordered matches as ordinary scans. Times are medians of three process totals in µs per tile, using the same 12 tiles and timing method as above.

| Engine | Style | z | Both zooms | Filter zoom | Also reuse buffers |
|---|---|---:|---:|---:|---:|
| Wasm SIMD | Americana | 14 | 190.51 | 142.33 | 142.72 |
| Wasm SIMD | Americana | 16 | 190.11 | 137.61 | 138.87 |
| Wasm SIMD | Liberty | 14 | 67.06 | 65.72 | 65.16 |
| Wasm SIMD | Liberty | 16 | 124.97 | 118.93 | 119.11 |
| Native | Americana | 14 | 155.85 | 110.06 | 113.03 |
| Native | Americana | 16 | 158.86 | 111.41 | 111.31 |
| Native | Liberty | 14 | 52.86 | 51.32 | 51.33 |
| Native | Liberty | 16 | 82.70 | 78.87 | 78.98 |

On Wasm, Americana's `transportation` scan alone fell from 59.45 to 20.18 µs at z14 and from 61.02 to 20.66 µs at z16. At fixed display zoom the change in total Wasm scan time ranged from −2.1% to +0.2%. Separate binaries showed more variation, including slower Liberty runs. Buffer reuse cut allocations from three to one in the 10,000-feature test but still required clearing the codes and showed no consistent timing benefit.

The scan improvement did not translate into a clear frame improvement. An offline check with ml2drender `aa81d83` compared the two zoom keys at 512 × 512 across both styles, cities and zooms. All RGBA bytes matched. Both builds had 283 of 284 resources available. With Wasm precompiled, each run discarded two rounds and timed nine rounds of one initial view and four subsequent views at alternating zooms. In opposite build orders, the median change across the eight cases was −0.40% and −0.87% for the initial view including renderer creation, and −0.01% and −0.67% for subsequent views. Individual cases moved in both directions.

## Reproduction

Use `e553132` for the fixed-zoom experiment and `0f1f175` as the size baseline. Set `STYLES` to the directory containing the two JSON snapshots and `CACHE` to the decoded MVT response bodies for planet snapshot `20261220_080001_pt`, with URL separators encoded as `%2F`.

```bash
tiles=("$CACHE"/*20261220_080001_pt%2F14%2F{14549,14550}%2F{6451,6452,6453}.pbf
       "$CACHE"/*20261220_080001_pt%2F14%2F{8802,8803}%2F{5374,5375,5376}.pbf)
test "${#tiles[@]}" -eq 12
inputs=("$STYLES/americana.json" "$STYLES/liberty.json" "${tiles[@]}")
for i in 1 2 3; do
    node benches/columnar.ts "${inputs[@]}"
    cargo bench --locked --bench columnar --features internal-testing -- "${inputs[@]}"
done
cargo test --locked --features internal-testing --test allocations -- --nocapture
cargo test --locked --features internal-testing,archive,internal-verify-vm
```

For the size comparison use the following build on the baseline and on the changed branch. Take the executable path for the tiles target from Cargo's JSON records and compress its bytes with Python `gzip.compress(data, 4)`.

```sh
ML_STYLE_BENCH_SAMPLE=1 RUSTFLAGS='-C target-feature=+simd128' cargo build --release --locked --target wasm32-unknown-unknown --bench tiles --message-format=json
```

The checked-in benchmark runs at fixed zoom. To repeat the alternating-zoom comparison, construct the environment inside the 48-pass loop in [`columnar.rs`](../../benches/columnar.rs), alternating the two display zooms by pass while keeping `with_filter_zoom(14.)`. Compare the merged path with independent matchers for each key strategy. In the filter-only variant retain the finite-zoom checks and match `Warm` on the effective filter zoom bits and grouping mode. For the buffer variant also retain and clear the translation arrays between tiles. Check ordered matches against the ordinary path before timing the first three passes to exercise both zoom directions. The local comparison binary is not part of the benchmark.
