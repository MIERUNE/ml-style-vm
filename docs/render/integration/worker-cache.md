---
type: Measurement
title: "Dynamic lines and tile cache lifetime"
status: stable
---

# Dynamic lines and tile cache lifetime

On 2026-12-22, releasing each source row after its last use cut the
median JS heap retained by tile inputs at the end of geometry and paint
by 96.1–97.1% across the three styles. Both cache policies loaded
coordinates exactly once per selected source row. The amount of memory
saved during tessellation depends on how long different families share
those rows.

## What the worker does

This extends the [shared MVT decoder](worker-pipeline.md) at `752d65b`.
The [driver](../../../benches/worker-vertices.mjs) runs three variants in
`--cache` mode. All retain paint scans and start with the same encoded
tiles and precompiled styles.

- **Reuse** decodes MVT metadata separately in Wasm and JS. GL JS loads
  coordinates while populating each bucket.
- **Direct** shares the Wasm index with JS and passes ordered rows directly
  to the GL JS builders. Each row stays cached through the tile.
- **Last use** walks selected buckets in reverse order. The first visit
  to a source row in that walk marks its final use in draw order. Wasm
  places that flag in the slot that JS will overwrite with the vertex
  end. JS skips caching single-use rows and removes reused rows at their
  last lookup. The key is the source layer and row number. Two features
  with the same ID remain distinct. The extra scan and its scratch
  storage count towards selection time and Wasm allocations.

Both shared paths pass additional data when a source layer has a
feature-dependent cap, join, miter limit, round limit or dash pattern,
or when its dictionary includes GeoJSON-VT clip keys. The [adapter](../../../benches/support/worker_mvt.rs)
sends keys and scalar values once per source layer, plus tag indices and
IDs. Numbers stay in f64. JS reconstructs properties only for selected
rows. The ordinary constant-layout path copies just the geometry index.

## GL JS comparison

The [new style](../../../tests/compatibility/worker-lines.json) applies
different caps and joins to roads, sorts them, draws two kinds of
data-driven dashes, offsets dashed lines and reads streams with a fixed
layout. The original GL JS path decodes the MVT independently. Verification
checks IDs and properties on reconstructed rows, draw order, range ends,
layout and index bytes, clip intervals, maximum line length and paint
buffers. It also checks that last-use eviction leaves no cached rows
and causes no repeated coordinate loads.

The VM writes the nine previously supported numeric and color columns
when present. GL JS still evaluates line layouts, gathers dash dependencies
and writes the two dash attribute arrays. The [bucket adapter](../../../scripts/worker-buckets.mjs)
uses the pinned GL JS builder's internal `addLineDashDependencies` method
in direct mode. The reference uses normal `populate` and `build`. Checks
cover the ordered atlas keys and every used byte for both zoom directions.
Each bucket uses a fresh 1024 × 1024 test atlas. Atlas exhaustion fails
the replay.

| Style | Vertices | Geometry loads with either cache | Maximum cached rows, direct | Maximum cached rows, last use |
| --- | ---: | ---: | ---: | ---: |
| Americana | 2,864,977 | 47,811 | 1,281 | 976 |
| Liberty subset | 3,048,639 | 84,175 | 1,815 | 776 |
| Dynamic lines | 4,102,724 | 52,575 | 1,341 | 1,326 |

The 129 real tiles provided 130,927,552 bytes of dash arrays for the
new style and no clipped lines. The [generated MVT test](../../../scripts/worker-vertices.test.mjs)
covers a complete clip interval and a partial pair, repeated, zero and
missing IDs, a filtered point, a multipart line, sort ties and a 2048
extent. Its six selected rows yield ten ranges. They produced 106
vertices and 3,072 dash bytes. Separate negative controls in the last-use
path dropped ID zero, modified a clip boundary, flipped one byte in each
zoom direction, retained every row or evicted every row prematurely.
All six failed verification.

## Retained inputs at tile completion

| Style | Direct median | Last use median | Direct p95 | Last use p95 | Index bytes, median |
| --- | ---: | ---: | ---: | ---: | ---: |
| Americana | 642,648 | 24,760 | 1,140,040 | 80,072 | 8,508 |
| Liberty subset | 1,409,048 | 40,392 | 2,397,800 | 103,024 | 8,508 |
| Dynamic lines | 1,115,312 | 36,944 | 1,849,896 | 96,928 | 21,492 |

Values are bytes per tile. Each cell is the median of three process
statistics. A separate pass after timing and Wasm allocation counting
forces a collection, samples Node's `heapUsed`, releases the JS source
rows and reader while retaining the output, then repeats the collection
and sample. The difference estimates live JS heap tied to the inputs.
The p95 is the nearest-rank 95th percentile over the 129 tiles. GC and
runtime bookkeeping add noise.

The index column separately counts JS-owned typed arrays for geometry
spans, row IDs and tag indices. Both cache policies copy the same bytes.
Counts exclude the original encoded tiles, shared style objects, Wasm
memory and the delivered buffers. The maximum cached row count measures
entries in the row cache. The active feature and rows waiting for dash
atlas positions may also retain coordinates. These measurements do not
establish peak process memory.

## Traversal time and Wasm allocations

| Style | Reuse | Direct | Last use | Last use vs reuse | Last use vs direct |
| --- | ---: | ---: | ---: | ---: | ---: |
| Americana | 4.487 | 3.033 | 3.051 | −34.59% to −30.60% | −1.13% to +47.00% |
| Liberty subset | 5.123 | 4.223 | 3.666 | −32.62% to −26.10% | −4.23% to −1.19% |
| Dynamic lines | 13.835 | 10.926 | 9.982 | −32.70% to −24.28% | −10.74% to +5.61% |

Times are ms/tile from MVT bytes through delivery of JS-owned line and
fill buffers. Each process ran three warmup rounds and six timed rounds.
All six orders occur once in the timed rounds. Displayed times are medians
of three process medians. Percentage ranges cover each process's median of
six paired changes, calculated as `100 × (candidate / baseline − 1)`.
`change` compares last use with reuse and `lastUseVsDirect` isolates the
eviction policy.

The reverse scan added these requests per traversal of 129 tiles
compared with direct mode.
Geometry and paint allocation counts stayed unchanged.

| Style | Extra Wasm requests | Extra bytes requested |
| --- | ---: | ---: |
| Americana | 896 | 122,083 |
| Liberty subset | 941 | 122,212 |
| Dynamic lines | 362 | 66,131 |

The last-use policy reduced retained inputs in all three workloads.
Its effect on time varied. Americana's paired changes against direct
were −1.13%, +47.00% and +2.87%. Even the unchanged reuse baseline
varied from 3.210 to 9.776 ms/tile across those processes. The
measurement supports a memory trade-off. It gives no consistent speed
advantage for eviction. In the dynamic style, two families need most road
rows, so the maximum number of cached entries changed by only 15.
The existing benchmark modes keep their original cache lifetimes.
The [follow-up measurement](worker-transfer.md) tracks pending geometry
and worker transfer. GPU uploads and full frame time remain unmeasured.

## Reproduction

The run used Node 26.13.0, Rust 1.100.1 and Wasm SIMD on macOS arm64.
With the [GL JS setup](worker-tiles.md#gl-js-setup), the generated test
uses `@maplibre/vt-pbf` from that checkout and needs no downloaded tiles.

```sh
cargo test --locked --test mvt
node --test scripts/worker-vertices.test.mjs
```

For the full run, prepare the [traversal inputs](worker-tiles.md#traversal-inputs)
in the same shell. Scope `WORKER_HEAP` to the command that enables garbage
collection so later benchmarks can run without `--expose-gc`.

```sh
for run in 1 2 3; do
    for style in "$STYLES/americana.json" "$STYLES/liberty.json" tests/compatibility/worker-lines.json; do
        WORKER_HEAP=1 WARMUP=3 ROUNDS=6 \
          node --expose-gc benches/worker-vertices.mjs --cache "$style" "$@" || exit 1
    done
done
```
