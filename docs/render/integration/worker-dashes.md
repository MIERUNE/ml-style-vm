---
type: Measurement
title: "Streaming dashed lines"
status: stable
---

# Streaming dashed lines

The [worker transfer measurement](worker-transfer.md) found that pending
dashes held up to 13,906 projected points. Drawing one feature at a time
eliminated the pending list. The next road family still needed the same
coordinates, so **streaming alone left the peak point count unchanged**.
Releasing each dashed row immediately cut that peak to 4,345 points,
at the cost of 51,660 additional coordinate loads.

## What changes

The [worker benchmark](../../../benches/worker-vertices.mjs) adds a separate
`--dashes` experiment. The three variants use the same Wasm selection,
stable draw order, last-use flags, JS builders and paint scans.

- **Last use** gathers the projected features for a dashed family, builds
  the atlas and then tessellates the whole family. A source row stays
  cached until its final lookup.
- **Stream** asks the GL JS builder for one feature's dependencies and
  places new patterns at first use in layer order, then zoom order.
  The local `LineAtlas` appends entries and leaves earlier positions
  valid. The builder can write both cross-fade arrays immediately.
- **Reread** also releases the row at every dashed use. A later family
  reads its tags and coordinates from the indexed MVT again. Ordinary
  families still reuse rows until the last lookup.

The [adapter](../../../scripts/worker-buckets.mjs) uses one 1024 × 1024
atlas per dashed bucket. This depends on synchronous access to positions.
A renderer that requests a shared atlas asynchronously needs its own
test. The existing `--cache` mode keeps the original staging behavior.

## Geometry and memory

| Mode | Coordinate loads | Peak pending points | Median live points | p95 live points | Maximum live points |
| --- | ---: | ---: | ---: | ---: | ---: |
| Last use | 52,575 | 13,906 | 6,141 | 10,962 | 13,906 |
| Stream | 52,575 | 0 | 6,141 | 10,962 | 13,906 |
| Reread | 104,235 | 0 | 1,602 | 3,002 | 4,345 |

Loads span the traversal. The live point columns summarize each tile's
highest count across the cache, current feature and pending list. The
first two modes held up to 1,326 rows. Reread needed one row at a time
for this style.

| Mode | Median sampled peak (bytes) | p95 sampled peak (bytes) | Median change across runs |
| --- | ---: | ---: | ---: |
| Last use | 1,197,976 | 2,004,664 | Baseline |
| Stream | 1,123,176 | 1,863,224 | −6.8% to −4.1% |
| Reread | 217,048 | 396,472 | −82.3% to −80.8% |

For each mode, verification identifies the first visit with the most
live points. The [profiler](../../../benches/support/worker-peak.mjs)
samples that visit on a separate traversal and checks that the peak
recurs at the same row. This catches a long line that lives for only
one iteration between regular samples. The [existing sampling points](worker-transfer.md#sampled-js-heap-during-geometry)
still apply. Heap values are the largest observed increases in
`heapUsed` above each tile's starting value after forced collection.
They can miss temporary allocations, and exclude Wasm memory, typed
array backing stores and GPU resources.

The table reports the median of three process medians and the median
of three nearest-rank p95s across tiles. The range compares the heap
medians within each process against last use.

## Traversal time

| Stage | Last use | Stream | Reread | Stream vs last use | Reread vs last use |
| --- | ---: | ---: | ---: | ---: | ---: |
| Geometry | 11.073 | 10.603 | 12.585 | −10.7% to +16.6% | +3.4% to +37.8% |
| Total | 11.831 | 11.261 | 13.108 | −11.4% to +13.3% | +1.6% to +36.8% |

Each fresh process ran three warmups and six timed rounds covering
every ordering of the three variants. Times in ms/tile are the median
of three process medians. The ranges show the median of six paired
changes within each process, using `100 × (candidate / last use − 1)`.
The traversal starts with encoded tile bytes and ends with JS-owned
geometry and paint. The timing excludes heap samples, worker transfer
and GPU uploads. All three modes made 208,966 Wasm allocation requests
for 37,368,934 bytes per traversal.

Performance varied substantially. Paired median traversal changes for
reread were +23.1%, +36.8% and +1.6%. A ratio of the separately
aggregated times can differ from the paired result. Reread is useful
as a memory trade-off for this workload. Neither alternative showed
a consistent speed improvement.

## Correctness

Across 129 verified zoom-14 tiles the [dynamic style](../../../tests/compatibility/worker-lines.json)
produced 362 buckets, 104,235 ranges, 4,102,724 vertices and 130,927,552
dash bytes. All modes matched independently decoded GL JS buckets,
including atlas key order, atlas pixels, both zoom directions, line
clips, vertex ends, layout and paint bytes. Expected load counts come
from replaying the GL JS ranges in VM bucket order.

The [generated tile tests](../../../scripts/worker-vertices.test.mjs) check
duplicate and missing IDs, clipped lines and multipart geometry. A
[second style](../../../tests/compatibility/worker-dash-order.json) uses
two dashed siblings with numeric IDs `20` and `10`. The VM uses the
first layer in style order to identify the family. GL JS enumerates
integer keys in numeric order. The adapter keeps the VM's identifier
and GL JS's binder order. A degenerate row reserves atlas positions
before the first visible line. Two subsequent solid families share
the reloaded rows.

For a separate check on styles without data-driven dashes, the three
variants each loaded 47,811 rows on Americana and 84,175 on the Liberty
subset. Vertex, range and buffer totals matched the previous replay.
The original Liberty subset was unavailable for this check. We used a
local snapshot with 79 selected layers and SHA-256
`4382b16564bf7d6e193983f8db69ff596f12ad933389fad4a0540fa748986bb8`.
The memory and timing tables use only the checked-in dynamic line style.

## Reproduction

The run used `beafdd8` plus this change on 2026-12-23. Use the
[local worker setup](worker-vertices.md#reproduction) with GL JS 6.23.0 at
`af818e1b7`, Rolldown 1.3.4, Style Spec 27.6.0, Node 26.13.0,
Rust 1.100.1, macOS arm64 and Wasm SIMD.

```sh
export ML_GL_JS_ROOT="$GL_JS" ML_STYLE_SPEC="$PKG"
node --test scripts/worker-vertices.test.mjs
manifest="$PWD/docs/measurements/poi-z14.sha256"
(cd "$TILES" && shasum -a 256 -c "$manifest") || exit 1
set --
while read -r hash tile; do set -- "$@" "$TILES/$tile"; done < "$manifest"
test "$#" -eq 129 || exit 1
export WORKER_PEAK=1 WARMUP=3 ROUNDS=6
for run in 1 2 3; do
    node --expose-gc benches/worker-vertices.mjs --dashes \
        tests/compatibility/worker-lines.json "$@" || exit 1
done
```

For the output controls, use the same tile arguments with the Americana
snapshot and the Liberty subset identified above.

```sh
for style in "$STYLES/americana.json" "$LIBERTY"; do
    WORKER_PEAK=0 WARMUP=0 ROUNDS=1 node benches/worker-vertices.mjs --dashes "$style" "$@" || exit 1
done
```
