---
type: Measurement
title: "Bounded geometry caches"
status: stable
---

# Bounded geometry caches

The [streaming experiment](worker-dashes.md) found that successive road
families can keep an entire tile's projected lines alive. Releasing the
lines after every dashed use nearly doubled the number of geometry loads.
With a 2,048-point cache, **first fit avoided 8,797 reloads and the
longest-first policy avoided 1,813**. Both cut the median sampled peak
JS heap by more than half compared with retaining all reusable lines.
Neither consistently reduced traversal time.

## Policies

The [worker benchmark](../../../benches/worker-vertices.mjs) runs three
variants with `--bounded`. All three reuse the same Wasm selection and
last-use flags, stream dashed features through a synchronous bucket-local
atlas and release each row at its last use.

- **Stream** keeps every row with a later use.
- **First fit** keeps a row if the remaining budget covers it.
- **Longest** can make room by dropping strictly shorter rows, starting
  with the shortest. Ties evict the newest entry first. A row that still
  cannot fit leaves the cache unchanged.

The [cache](../../../benches/support/worker-cache.mjs) shares one point
budget across all line and fill families in a tile. Source layer and row
index identify a feature even when MVT IDs repeat or are absent. Size
is the number of projected points across all parts of the row. This
approximates the cost of decoding coordinates. It excludes fixed costs
such as reopening the feature and reading attributes.

`WORKER_CACHE_POINTS` defaults to 2,048 for the two bounded variants.
Zero disables retention in both. A row has to be projected before the
cache knows its size. The active row can therefore coexist with a full
cache, including when the row alone exceeds the limit.

## Loads across 129 tiles

The [dynamic line style](../../../tests/compatibility/worker-lines.json)
visits 52,575 distinct rows and reuses 51,660 of them once. The table
counts every projection (`geometryLoads`) and every point projected
(`pointLoads`), including repeated reads.

| Point limit | First fit loads | Longest loads | First fit points | Longest points |
| --- | ---: | ---: | ---: | ---: |
| 0 | 104,235 | 104,235 | 1,585,775 | 1,585,775 |
| 512 | 99,804 | 103,684 | 1,521,074 | 1,521,100 |
| 2,048 | 95,438 | 102,422 | 1,333,392 | 1,333,458 |
| 4,096 | 88,795 | 97,284 | 1,101,061 | 1,101,196 |
| 16,384 | 52,575 | 52,575 | 795,693 | 795,693 |

Stream always loads 52,575 rows and 795,693 points. Both bounded
policies match it when the limit exceeds the largest retained set
of 13,906 points. Each point retained until the second use saves one
projection on this workload. Giving priority to longer geometries
spends the same budget on fewer rows. At 2,048 points, longest
projected 66 more points and reopened 6,984 more rows than first fit.

## Peaks with a 2,048-point limit

| Mode | Maximum cached points | Median live points | p95 live points | Maximum live points |
| --- | ---: | ---: | ---: | ---: |
| Stream | 13,906 | 6,141 | 10,962 | 13,906 |
| First fit | 2,048 | 2,979 | 4,414 | 5,919 |
| Longest | 2,048 | 2,774 | 4,773 | 6,393 |

`peakCachedPoints` counts retained points after admission.
`geometryPeak.points` summarizes the highest live point count on each
tile, including the active feature before any eviction. A cache hit
counts the same geometry once. The largest retained row counts were
1,326 for stream and 254 for both bounded policies. No variant kept a
pending list of dashed features.

| Mode | Median sampled peak (bytes) | p95 sampled peak (bytes) | Change in median vs stream |
| --- | ---: | ---: | ---: |
| Stream | 1,110,408 | 1,928,784 | Baseline |
| First fit | 458,512 | 682,936 | −59.2% to −58.7% |
| Longest | 401,808 | 702,224 | −64.7% to −63.4% |

Each value is the median of three process medians or nearest-rank p95s
over tiles. The ranges compare each process's median with its own stream
baseline. Longest had the smallest median heap increase, while first fit
had the smaller p95 and the smaller maximum live point count.

The [profiler](../../../benches/support/worker-peak.mjs) samples the increase
in JS `heapUsed` above the tile's starting value after forced collection.
It runs separately from timing, every 128 visits, on the first visit
with the highest live point count and at each bucket end. It can miss
short-lived allocations and excludes typed array backing stores, Wasm
memory and GPU resources.

## Traversal time

| Stage (ms/tile) | Stream | First fit | Longest | First fit vs stream | Longest vs stream | Longest vs first fit |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Geometry | 9.176 | 9.689 | 8.117 | +7.5% to +15.0% | −5.4% to +18.1% | −5.4% to −1.2% |
| Total | 9.658 | 10.072 | 8.460 | +6.6% to +13.0% | −5.3% to +17.8% | −5.5% to −0.9% |

Each fresh process ran three warmups and six timed rounds, covering all
six orderings. Times are the median of three process medians. Each
percentage range spans the three within-process medians of six paired
changes, computed as `100 × (candidate / baseline − 1)` per round.

The times varied substantially. For example, the stream medians ranged
from 5.344 to 10.129 ms/tile. Longest had a lower aggregate time but its
paired changes against stream were +17.8%, +11.2% and −5.3%. Neither
bounded policy consistently improved traversal time over stream.

Total time covers encoded tile bytes through delivery of JS-owned
buffers. It excludes worker messages and GPU uploads. Each variant made
208,966 Wasm allocation requests for 37,368,934 bytes per traversal.

## Correctness

Each variant checks 362 buckets, 104,235 ranges, 4,102,724 vertices,
66,820,296 layout bytes, 6,484,144 paint bytes and 130,927,552 dash bytes
against GL JS. The checks include atlas key order and pixels, both zoom
directions, line clips and vertex ends.

An untimed [replay](../../../benches/support/worker-cache.mjs) derives final
uses from GL JS ranges in VM bucket order. It reconstructs the eviction
order from a map, independently of the measured cache's sorted entries.
Each tile must match on geometry loads, projected points and both point
peaks. Every tile ends with an empty cache.

The [tests](../../../scripts/worker-vertices.test.mjs) include multipart
geometry, duplicate and missing IDs, empty ranges, ties, oversized rows,
repeated hits, failed evictions and budgets from zero to full reuse.

As separate controls, all three variants matched GL JS on 129 Americana
tiles (4,802 buckets and 2,864,977 vertices) and two [building fill](../../../tests/compatibility/fill-buildings.json)
tiles (59,070 vertices). At 2,048 points, Americana needed 47,811 loads
with stream, 60,278 with first fit and 65,476 with longest. The fill
fixture visited 216 rows once each and retained no points in any mode.

## Reproduction

The run used `fd14111` plus this change on 2026-12-23. Follow the
[local worker setup](worker-vertices.md#reproduction) with GL JS 6.23.0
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

export WORKER_PEAK=0 WARMUP=0 ROUNDS=1
for points in 0 512 2048 4096 16384; do
    WORKER_CACHE_POINTS="$points" node benches/worker-vertices.mjs --bounded \
        tests/compatibility/worker-lines.json "$@" || exit 1
done

export WORKER_PEAK=1 WORKER_CACHE_POINTS=2048 WARMUP=3 ROUNDS=6
for run in 1 2 3; do
    node --expose-gc benches/worker-vertices.mjs --bounded \
        tests/compatibility/worker-lines.json "$@" || exit 1
done
```

For the controls use the same manifest and the [Americana snapshot](renderer.md#reproduction)
with SHA-256 `00d3c2602a5cd452838eb17bd0c562a46591798075bfa17ce12f921a6711180e`.

```sh
export WARMUP=0 ROUNDS=1 WORKER_CACHE_POINTS=2048
WORKER_PEAK=1 node --expose-gc benches/worker-vertices.mjs --bounded \
    tests/compatibility/fill-buildings.json "$TILES/14-8803-5377.mvt" "$TILES/14-14554-6452.mvt"
WORKER_PEAK=0 node benches/worker-vertices.mjs --bounded "$STYLES/americana.json" "$@"
```
