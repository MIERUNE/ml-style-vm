---
type: Measurement
title: "Concurrent tile delivery"
status: stable
---

# Concurrent tile delivery

The [shared atlas replay](worker-atlas.md) held a single tile through
each atlas reply. The [concurrent benchmark](../../../benches/worker-vertices.mjs)
builds batches of one, two, four or eight tiles on separate Node workers.
Each worker has its own Wasm instance and a 2,048-point
[first-fit cache](worker-bounded.md). The parent owns one GL JS atlas.

**Direct transfer minimized the simultaneous output buffers, but left
the receiver with more than twice as much capacity.** The [line style](../../../tests/compatibility/worker-lines.json)
produced 204,231,992 used bytes across 129 tiles. The same views occupied
441,068,976 bytes of backing stores. The choice depends on how long the
receiver keeps the data.

## Three ways to deliver the same tile

- **Clone** copies the used ranges into compact arrays. Structured clone
  gives the parent another copy.
- **Packed transfer** makes the same compact arrays and transfers their
  backing stores to the parent.
- **Direct transfer** sends the original typed views and transfers each
  distinct backing store once. This preserves offsets and spare capacity.

The parent checks every byte in order against a separate traversal
validated with GL JS. When the parent acknowledges the batch it returns
the original buffers for the next trial. Both ends check that transferred
buffers detach and cloned buffers remain available to the sender.

## Simultaneous output memory

All builders in a batch finish geometry before the parent assigns dash
positions in manifest order. This keeps atlas placement independent of
which worker finishes first. After the reply, each worker populates both
dash arrays and keeps the completed source buffers for repeated trials.

| Workers | Waiting for atlas | Ready, used | Direct transfer | Packed transfer | Clone |
| ---: | ---: | ---: | ---: | ---: | ---: |
| 1 | 3.00 | 3.55 | 7.44 | 10.64 | 14.19 |
| 2 | 5.98 | 6.32 | 14.53 | 20.84 | 27.16 |
| 4 | 11.54 | 11.54 | 27.81 | 39.35 | 50.89 |
| 8 | 18.29 | 17.02 | 40.44 | 57.46 | 74.48 |

Values are maximum MB (1,000,000 bytes) across batches. The waiting
column counts layout, index and ordinary paint backing stores. The
largest additional dash range table totals were 640, 832, 1,408 and
2,720 bytes respectively. Ready, used counts the live output ranges
including dash paint. Direct transfer counts their full backing capacity.

For each batch the [driver](../../../benches/support/worker-concurrent.mjs)
sums the workers' distinct output capacities. It adds one compact payload
for packed transfer and two for clone, since all senders hold the original
views and wait for an acknowledgement. It then takes the largest sum
for each column. Maxima can occur in different batches. The packed
methods leave only the used bytes on the receiver. Direct transfer leaves
the full capacity there until the receiver releases it.

These are logical buffer counts at synchronization points. They exclude
temporary runtime copies, the verification traversal, the shared atlas,
input tiles, object metadata, JS heap, Wasm and GPU memory.

## Worker heap and Wasm

| Workers | Heap increase while waiting (bytes) | Heap increase when ready (bytes) | Wasm linear memory (bytes) |
| ---: | ---: | ---: | ---: |
| 1 | 158,184 | 120,600 | 3,276,800 |
| 2 | 252,152 | 168,824 | 5,636,096 |
| 4 | 406,080 | 328,120 | 10,158,080 |
| 8 | 766,560 | 706,224 | 18,284,544 |

With `WORKER_HEAP=1` each builder samples its own `heapUsed` after forced
collection before building, while waiting and after finishing the dash
arrays. Each column reports the median across three processes of the
largest batch sum of changes from the pre-build sample. These checkpoints
can miss transient allocations. Wasm bytes sum the final linear memory
sizes of the whole pool, including idle workers in a partial batch.
Heap changes and Wasm capacity describe different quantities. Neither
measures the pool's total resident memory.

## Preparation and delivery

Times below are **median / p95 in microseconds**. Each cell takes the
median of three fresh process medians and the median of their nearest-rank
p95s. Each process warms up with the first batch and then sends every
tile six times per method, covering all six method orderings. The exact
buffer counts were identical across processes at each worker count.

### Per-tile preparation

| Workers | Clone | Packed transfer | Direct transfer |
| ---: | ---: | ---: | ---: |
| 1 | 68.25 / 160.25 | 68.44 / 169.17 | 1.12 / 5.54 |
| 2 | 82.77 / 279.29 | 84.25 / 291.83 | 1.92 / 8.79 |
| 4 | 96.85 / 379.58 | 98.31 / 288.88 | 2.00 / 8.67 |
| 8 | 137.69 / 349.96 | 140.65 / 366.04 | 4.88 / 10.54 |

Preparation covers copying compact views where applicable and making
the transfer list. Direct transfer only constructs a list of unique stores.

### Per-tile delivery

| Workers | Clone | Packed transfer | Direct transfer |
| ---: | ---: | ---: | ---: |
| 1 | 92.27 / 241.79 | 12.65 / 44.25 | 15.06 / 52.17 |
| 2 | 136.23 / 647.42 | 22.85 / 92.96 | 26.00 / 206.96 |
| 4 | 180.90 / 908.79 | 27.08 / 115.29 | 30.75 / 496.88 |
| 8 | 431.02 / 1,462.17 | 58.52 / 227.21 | 71.73 / 1,593.00 |

Each worker reads the process monotonic clock just before `postMessage`.
The parent records receipt before any byte checks. The 774 samples per
method include the partial last batch. Packed transfer had the shortest
median delivery interval at each width. Its preparation took longer than
the delivery itself.

### Full-batch delivery

| Workers | Clone | Packed transfer | Direct transfer |
| ---: | ---: | ---: | ---: |
| 1 | 92.27 / 241.79 | 12.65 / 44.25 | 15.06 / 52.17 |
| 2 | 178.15 / 916.75 | 33.75 / 183.79 | 37.56 / 373.92 |
| 4 | 261.98 / 1,391.08 | 49.00 / 228.00 | 51.58 / 909.54 |
| 8 | 906.50 / 2,377.75 | 151.29 / 1,472.00 | 309.35 / 3,662.88 |

This interval runs from the first worker send to the last parent receipt
in each complete batch. At eight workers, the direct transfer p95 ranged
from 1.49 to 4.03 ms across runs. Scheduling and queueing matter, especially
in the tail. The three timing tables have separate intervals. Adding their
percentiles would not give an end-to-end percentile.

Worker startup, style setup, tile input, geometry construction, atlas
requests, heap sampling, acknowledgements and verification are outside
these intervals. The benchmark synchronizes workers at each phase. It
cannot predict browser frame time, GPU uploads or the best pool size
under continuous scheduling.

## Verification

The parent checks the same 129 tiles against the GL JS builders and
allocates atlas positions in manifest order on a separate shared atlas.
It compares request key order, positions and atlas pixels. All deliveries
matched the verified buffers across 362 buckets, 104,235 ranges,
4,102,724 vertices and 1,498 nonempty output views per traversal.

[Tests](../../../scripts/worker-vertices.test.mjs) cover shared backing
stores, nonzero offsets, empty tiles, partial batches, invalid limits
and out-of-order bytes. Separate controls sent 3,304,556 used bytes
for two building fill tiles and 104,091,272 for Americana across the
manifest. Neither needed dash positions.

## Reproduction

Use the [local worker setup](worker-vertices.md#reproduction). We ran
`bed6a46` plus this change on 2026-12-23 with GL JS 6.23.0 at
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
export WORKER_HEAP=1 WORKER_CACHE_POINTS=2048 ROUNDS=6
for workers in 1 2 4 8 8 4 2 1 2 8 1 4; do
    WORKER_IN_FLIGHT="$workers" node --expose-gc benches/worker-vertices.mjs \
        --concurrent tests/compatibility/worker-lines.json "$@" || exit 1
done
```

Keep the manifest order and use the [Americana snapshot](renderer.md#reproduction)
with SHA-256 `00d3c2602a5cd452838eb17bd0c562a46591798075bfa17ce12f921a6711180e`
for the controls.

```sh
export WORKER_HEAP=0 WORKER_IN_FLIGHT=4 ROUNDS=1
node benches/worker-vertices.mjs --concurrent tests/compatibility/fill-buildings.json \
    "$TILES/14-8803-5377.mvt" "$TILES/14-14554-6452.mvt"
node benches/worker-vertices.mjs --concurrent "$STYLES/americana.json" "$@"
node benches/worker-vertices.mjs --atlas tests/compatibility/worker-lines.json "$@"
```
