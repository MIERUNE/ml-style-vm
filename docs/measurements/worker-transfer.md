# Geometry peaks and worker transfer

On 2026-12-22 we replayed the [same 129 zoom-14 tiles](poi-z14.sha256)
as the [cache lifetime experiment](worker-cache.md), using `c1c1e6c`
plus the diagnostics in this change. Keeping rows until the end of a tile
is **direct**. Evicting each row at its final lookup is **last use**.
The two policies produced identical line and fill buffers in the GL JS
comparison.

Last-use eviction cut the median peak point count by 39% on Americana
and 72% on the Liberty subset. The reduction on dynamic lines was only
0.2%. For dynamic lines, transferring ownership of the buffers reduced
median delivery time from about 106 to 13 µs per tile.

## Coordinates held during tessellation

| Style | Median rows, direct → last use | Median points, direct → last use | p95 points, direct → last use | Maximum points, direct → last use |
| --- | ---: | ---: | ---: | ---: |
| Americana | 366 → 224 | 3,502 → 2,149 | 6,492 → 4,688 | 7,248 → 5,487 |
| Liberty subset | 624 → 143 | 8,861 → 2,488 | 15,513 → 4,823 | 19,058 → 6,418 |
| Dynamic lines | 391 → 381 | 6,152 → 6,141 | 10,982 → 10,962 | 13,995 → 13,906 |

The [counter](../../benches/support/worker-peak.mjs) tracks the union of
cached rows, the current feature and projected geometry waiting for the
dash atlas. Each source row enters once on its first coordinate load.
A final lookup releases the row after use. For a dashed family the
[builder](../../scripts/worker-buckets.mjs) holds all pending geometries
through the bucket, including rows already evicted from the cache.
We count the points in every part of a geometry. The table summarizes
each tile's highest count for each metric separately.

For Liberty the maximum of 776 cached rows became 777 live rows with
the active feature included. For dynamic lines the pending list alone
reached 1,326 rows and 13,906 points. Its median was 381 rows and 6,141
points under either policy. The [previous reduction in retained inputs](worker-cache.md#retained-inputs-at-tile-completion)
occurs largely after this work. Neither of the other styles had pending
dash rows.

The [streaming follow-up](worker-dashes.md) measures removing the pending
list and releasing rows shared with later families separately.

## Sampled JS heap during geometry

| Style | Direct median | Last use median | Direct p95 | Last use p95 | Change in median across runs |
| --- | ---: | ---: | ---: | ---: | ---: |
| Americana | 870,480 | 530,616 | 1,493,576 | 915,440 | −39.7% to −39.0% |
| Liberty subset | 1,532,952 | 320,080 | 2,533,536 | 622,096 | −79.5% to −78.9% |
| Dynamic lines | 1,204,928 | 1,188,160 | 2,030,528 | 2,044,856 | −2.4% to +1.2% |

Values are bytes of JS heap above the start of a tile. We force a
collection before decoding, on every 128th row visit, after resolving
dash dependencies while pending features are still reachable, and at
the end of each bucket. We take the largest observed increase in
`process.memoryUsage().heapUsed` per tile. The median and nearest-rank
p95 summarize those 129 tile peaks. The byte columns report the median
of three process statistics. The range uses
`100 × (last-use median / direct median − 1)` within each process.
The coordinate counts above cover every load independently
of the heap sampling interval and were stable across runs.

The heap includes JS inputs, builder objects and output wrappers.
The samples can miss short-lived allocations between collections and
vary with V8 bookkeeping. They exclude Wasm linear memory, external
backing stores and GPU resources. This is a live JS heap estimate. On
dynamic lines neither the median nor the p95 consistently decreased.

## Worker to parent delivery

| Style | Buffers | Used bytes | Clone median / p95 (µs) | Transfer median / p95 (µs) | Reduction in median across runs |
| --- | ---: | ---: | ---: | ---: | ---: |
| Americana | 20,373 | 104,091,272 | 113.94 / 317.79 | 61.10 / 126.58 | 41.7–46.8% |
| Liberty subset | 8,661 | 44,629,932 | 59.44 / 133.17 | 30.21 / 72.12 | 48.2–49.2% |
| Dynamic lines | 1,498 | 204,231,992 | 105.60 / 444.92 | 12.65 / 70.38 | 88.0–89.0% |

Buffer and byte counts cover one traversal. Timings are per tile message.
Each process sent all 129 tiles twice per method, alternating which method
ran first by tile and reversing the order in the second round. Each cell
is the median of three process statistics. The range uses
`100 × (1 − transfer median / clone median)` within each process.
The dynamic style had the most bytes and the fewest buffers. Its two dash
arrays per dashed layer accounted for 130,927,552 bytes. The workloads
vary in both respects, so these data cannot isolate a per-buffer cost.

The [driver](../../benches/worker-vertices.mjs) runs an additional last-use
pass after all heap sampling. It packs the used part of each nonempty
geometry, index, dash and paint buffer into an independent `ArrayBuffer`.
Total bytes must match the three verified byte counts. A [Node worker](../../benches/support/worker-transfer.mjs)
receives a fresh copy for each trial. After one warmup message per method,
it sends the buffers to the parent in a single message with structured
clone or a transfer list. Only one tile is in flight.

The worker reads `process.hrtime.bigint()` just before `postMessage` and
the parent reads the same monotonic clock on receipt. This includes
serialization, scheduling and deserialization. The sender checks
detachment for transfer and continued ownership for clone. The parent
compares every returned byte in order. Startup, packing, provisioning
the worker, the ownership acknowledgement and byte checks are outside
the interval. The JSON fields `cloneMs` and `transferMs` use milliseconds.

The experiment covers the buffer payload in Node. A browser renderer
also needs bucket metadata, atlas and query data, queueing and GPU
uploads. The transfer pass retains compact copies for all input tiles,
so its process memory cannot be used to estimate memory per tile.

## Reproduction

Use the [local worker inputs](worker-vertices.md#reproduction) on macOS
arm64 with Node 26.13.0, Rust 1.100.1, Wasm SIMD, GL JS 6.23.0 at
`af818e1b7`, Rolldown 1.3.4 and Style Spec 27.6.0. The two standalone
tests run without a GL JS checkout. With the checkout and package set,
the generated MVT fixture also checks 18 projected points, 13 pending
points and 5,056 bytes delivered by each method.

```sh
export ML_GL_JS_ROOT="$GL_JS" ML_STYLE_SPEC="$PKG"
cargo test --locked --test mvt
node --test scripts/worker-vertices.test.mjs

manifest="$PWD/docs/measurements/poi-z14.sha256"
(cd "$TILES" && shasum -a 256 -c "$manifest") || exit 1
set --
while read -r hash tile; do set -- "$@" "$TILES/$tile"; done < "$manifest"
test "$#" -eq 129 || exit 1
export WARMUP=0
for run in 1 2 3; do
    for style in "$STYLES/americana.json" "$STYLES/liberty.json" tests/compatibility/worker-lines.json; do
        WORKER_PEAK=1 ROUNDS=1 node --expose-gc benches/worker-vertices.mjs --cache "$style" "$@" || exit 1
        WORKER_TRANSFER=1 ROUNDS=2 node benches/worker-vertices.mjs --cache "$style" "$@" || exit 1
    done
done
```

The profiling passes run after verification, traversal timing and Wasm
allocation counts. The short traversal rounds here only set up the
diagnostics. For throughput use the [balanced cache benchmark](worker-cache.md#reproduction).
