---
type: Measurement
title: "Hybrid tile transfer"
status: stable
---

# Hybrid tile transfer

The [concurrent tile replay](worker-concurrent.md) found that transferring
original buffers left the receiver with over twice the capacity needed
for the [line style](../../../tests/compatibility/worker-lines.json).
Can we recover most of that space without copying every byte?

**Packing only stores that shrink by at least half saved 51.3% of the
receiver capacity compared with direct transfer.** It copied 80.05 MB
across 129 tiles, 60.8% fewer bytes than fully packed transfer. The
receiver got 214.96 MB of backing stores for 204.23 MB of output.
These totals count each tile once, regardless of the number of trials.
One MB is 1,000,000 bytes.

## Which buffers to pack

The [driver](../../../benches/support/worker-concurrent.mjs) groups byte
views by backing `ArrayBuffer`. For each group it takes the span from
the first used byte through the last, including any gaps. If removing
the unused ends saves at least `WORKER_SPARE_PERCENT` of the original
capacity, it copies that span once. Sibling views keep their order,
relative offsets and overlaps. Otherwise the worker transfers the
original store. Every transfer list includes each store once.

| Minimum saving | Stores copied out of 1,498 | Copied bytes | Receiver bytes |
| ---: | ---: | ---: | ---: |
| 0% | 1,052 | 109,670,024 | 204,231,992 |
| 25% | 861 | 93,839,022 | 206,646,494 |
| 50% | 644 | 80,052,192 | 214,955,280 |
| 75% | 321 | 39,311,542 | 305,753,446 |
| 100% | 0 | 0 | 441,068,976 |

The four-worker sweep used one round per setting. At 0% the driver
still skips stores with no saving. At 100% all nonempty stores pass
through unchanged. The default for `--hybrid` is 50%. Raising it to
75% saved another 40.74 MB of copying at the cost of 90.80 MB more
receiver capacity. The best trade-off depends on how long tiles stay
in memory.

## Peak output buffers per batch

| Workers | Direct | Hybrid | Fully packed | Hybrid receiver | Fully packed receiver |
| ---: | ---: | ---: | ---: | ---: | ---: |
| 1 | 7.44 | 9.22 | 10.64 | 3.92 | 3.55 |
| 2 | 14.53 | 17.78 | 20.84 | 6.69 | 6.32 |
| 4 | 27.81 | 34.03 | 39.35 | 11.94 | 11.54 |
| 8 | 40.44 | 49.27 | 57.46 | 17.20 | 17.02 |

All values are MB. The first three columns of measurements count
simultaneous output buffers across workers and receiver. Each worker
keeps the original stores that it copies until the acknowledgement.
A transferred original changes owners and counts once. Direct transfer
therefore has the same peak for the receiver and the whole batch.
Hybrid adds only the copied spans to the original capacity. Fully
packed transfer adds a copy of every used view.

We sum across active workers before taking each maximum, including
the final partial batch. Peaks can occur in different batches. These
logical counts exclude the reference traversal, inputs, atlas, heap,
Wasm, temporary runtime allocations and GPU memory.

## Per-tile cost

| Workers | Direct | Hybrid at 50% | Fully packed |
| ---: | ---: | ---: | ---: |
| 1 | 36.10 / 379.42 | 123.75 / 1072.42 | 168.60 / 1146.17 |
| 2 | 43.63 / 429.83 | 141.94 / 919.96 | 210.50 / 1268.96 |
| 4 | 63.27 / 612.92 | 176.00 / 1057.50 | 254.54 / 1422.75 |
| 8 | 81.81 / 1090.62 | 162.60 / 1041.25 | 246.77 / 1972.79 |

Direct transfer had the shortest median at every worker count.
Hybrid reduced median cost by 27–34% compared with fully packed transfer.
At four workers its preparation alone took 86 µs at the median, compared
with 4 µs for direct and 151 µs for fully packed transfer. The eight-worker
p95 varied across runs. Direct ranged from 940 to 1,417 µs and hybrid
from 938 to 1,338 µs, with the order changing between runs.

Each cell reports **median / p95 in microseconds**. For every trial the
driver adds the worker's preparation time to the interval from just
before `postMessage` to receipt on the parent. Preparation includes
deciding which stores to copy, copying and making the transfer list.
The sum excludes the wait at the barrier between these two phases.
The JSON retains the separate intervals and reports the per-trial
sums as `directCost`, `hybridCost` and `transferCost` in milliseconds.

Each process warms up on the first batch and then rotates through all
six method orders, giving 774 samples per method. Each cell takes the
median of three process medians and the median of their nearest-rank
p95s. The driver excludes construction, atlas requests, heap sampling,
verification and acknowledgement. These synchronized Node workers
cannot predict browser frame time, tile retention or GPU upload cost.

## Verification

The parent checks the GL JS reference, atlas request order, positions
and pixels. The workers predict receiver capacity from their own
original views before timing. The parent checks capacity and compares
every received view byte for byte on each trial. An untimed reply
returns the transferred stores. The worker restores only the originals
that moved so later trials start from the same layout.

All worker counts matched the `--concurrent` control across 362 buckets,
104,235 ranges, 4,102,724 vertices and 1,498 nonempty views per traversal.
Two additional styles needed no dash positions. Both had less spare
capacity to recover at the same 50% threshold.

| Control | Used bytes | Direct receiver | Hybrid receiver | Bytes copied |
| --- | ---: | ---: | ---: | ---: |
| Building fills, 2 tiles | 3,304,556 | 3,943,080 | 3,625,950 | 162,870 |
| Americana, 129 tiles | 104,091,272 | 160,931,940 | 113,321,944 | 21,704,564 |

## Reproduction

Use the [worker setup](worker-vertices.md#reproduction) and the
[Americana snapshot](renderer.md#reproduction) with SHA-256
`00d3c2602a5cd452838eb17bd0c562a46591798075bfa17ce12f921a6711180e`.
We ran `965823c` plus this change on 2026-12-23 with GL JS 6.23.0
at `af818e1b7`, Rolldown 1.3.4, Style Spec 27.6.0, Node 26.13.0,
Rust 1.100.1, macOS arm64 and Wasm SIMD.

```sh
export ML_GL_JS_ROOT="$GL_JS" ML_STYLE_SPEC="$PKG"
node --test scripts/worker-vertices.test.mjs
manifest="$PWD/docs/measurements/poi-z14.sha256"
(cd "$TILES" && shasum -a 256 -c "$manifest") || exit 1
set --
while read -r hash tile; do set -- "$@" "$TILES/$tile"; done < "$manifest"
test "$#" -eq 129 || exit 1
export WORKER_CACHE_POINTS=2048 WORKER_IN_FLIGHT=4 WORKER_HEAP=0 ROUNDS=1
for percent in 0 25 50 75 100; do
    WORKER_SPARE_PERCENT="$percent" node benches/worker-vertices.mjs \
        --hybrid tests/compatibility/worker-lines.json "$@" || exit 1
done

export WORKER_SPARE_PERCENT=50 WORKER_HEAP=1 ROUNDS=6
for workers in 1 2 4 8 8 4 2 1 2 8 1 4; do
    WORKER_IN_FLIGHT="$workers" node --expose-gc benches/worker-vertices.mjs \
        --hybrid tests/compatibility/worker-lines.json "$@" || exit 1
done

export WORKER_HEAP=0 ROUNDS=1
node benches/worker-vertices.mjs --hybrid tests/compatibility/fill-buildings.json \
    "$TILES/14-8803-5377.mvt" "$TILES/14-14554-6452.mvt"
node benches/worker-vertices.mjs --hybrid "$STYLES/americana.json" "$@"
node benches/worker-vertices.mjs --concurrent tests/compatibility/worker-lines.json "$@"
```
