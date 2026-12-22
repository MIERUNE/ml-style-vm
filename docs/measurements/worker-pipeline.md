# Sharing MVT decoding and geometry between worker buckets

On 2026-12-22, the time from encoded tiles to JS-owned line and fill
buffers fell **32.6–33.0% on Americana** and **28.9–30.1% on the Liberty
subset** across three processes per style. These are paired time changes
for a worker prototype. The run used `c78734a` plus the changes described
here and the same 129 zoom-14 tiles as the [scan lifetime experiment](worker-vertices.md).

## What changed

All variants retain the same paint scans, filter groups, tile bytes,
source, zoom and style. Each starts with an empty tile cache.

- **Reuse** is the retained-scan baseline. Wasm reads all MVT layers and
  JS reads the layers and feature properties it needs for GL JS buckets.
- **Shared** uses [one reader](../../benches/support/worker_mvt.rs) for
  feature metadata and tags. It skips the rest of an unused layer when
  its name is known. Wasm builds the usual VM features and sends JS
  three 32-bit words per source row. These give the start and exclusive
  end of the packed geometry field in the original tile and the geometry
  type. JS copies this index before Wasm memory can grow. For a selected
  row it opens only that field with `VectorTileFeature`. This moves some
  work from decode to geometry. The comparison includes both stages
  and the savings from skipping layers.
- **Direct** also passes ordered indices straight to the GL JS builders'
  `addFeature` methods. It avoids creating and filtering another array
  of indexed features. It calls GL JS `loadGeometry` once per distinct
  source row and reuses the scaled points across families in the tile.
  Each bucket still builds its own vertices, indices and paint buffers.

The [driver](../../benches/worker-vertices.mjs) independently replays the
original GL JS filters, sorting, geometry and paint on the original MVT
before timing. Every variant matched the [same counts and bytes](worker-vertices.md#work-checked)
for both styles. Checks include ordered feature indices, vertex ends,
layout arrays, offset distances when present, triangle and line indices
and the nine supported paint attributes. The direct path also compares
its load count with the number of distinct GL JS features in the reference
ranges of each tile. Shared style layers in a single family already use
one geometry build.

| Style | Ranges | Direct geometry loads | Repeated loads avoided |
| --- | ---: | ---: | ---: |
| Americana | 91,821 | 47,811 | 44,010 (47.9%) |
| Liberty subset | 105,834 | 84,175 | 21,659 (20.5%) |

The two-tile building case also matched on 59,070 vertices and 2,599,080
paint bytes. Six separate changes to the direct path each failed
verification. They doubled the extent, inflated the load count, changed
a range end, flipped an index byte, flipped a paint bit or omitted a
paint column. Buffer errors report the first different byte and both
values so a large mismatch stays readable.

## Time to deliver the buffers

Each process ran five warmup rounds and twelve measured rounds, with one
traversal per variant per round. All six orders occur twice in the measured
rounds. Times are medians of three process medians in ms/tile. The total
includes releasing the decoded tile and intermediate Rust buffers.

| Style | Stage | Reuse | Shared | Direct |
| --- | --- | ---: | ---: | ---: |
| Americana | Decode | 0.820 | 0.078 | 0.078 |
| Americana | Select and sort | 0.126 | 0.119 | 0.117 |
| Americana | Geometry and indices | 1.726 | 1.720 | 1.509 |
| Americana | Paint and delivery | 0.418 | 0.413 | 0.409 |
| Americana | Total | 3.122 | 2.321 | 2.121 |
| Liberty subset | Decode | 0.821 | 0.086 | 0.089 |
| Liberty subset | Select and sort | 0.043 | 0.038 | 0.039 |
| Liberty subset | Geometry and indices | 2.093 | 2.080 | 1.990 |
| Liberty subset | Paint and delivery | 0.001 | 0.001 | 0.001 |
| Liberty subset | Total | 3.003 | 2.216 | 2.128 |

For each process the percentages are medians over twelve within-round
ratios, `100 × (later variant / earlier variant − 1)`. Each step includes
all changes described above for that variant. Ratios use the total time
except in the geometry column.

| Style | Run | Shared vs reuse | Direct vs shared | Direct vs reuse | Geometry, direct vs shared |
| --- | ---: | ---: | ---: | ---: | ---: |
| Americana | 1 | −25.46% | −10.08% | −32.99% | −13.48% |
| Americana | 2 | −25.39% | −12.02% | −33.00% | −14.55% |
| Americana | 3 | −25.38% | −9.54% | −32.60% | −12.83% |
| Liberty subset | 1 | −25.62% | −3.80% | −28.87% | −3.87% |
| Liberty subset | 2 | −24.84% | −4.70% | −30.08% | −4.92% |
| Liberty subset | 3 | −26.73% | −4.53% | −28.88% | −4.69% |

## Wasm allocations

An untimed traversal after warmup counts requests including reallocations.
Both shared variants give identical Wasm counts. The per-style savings
come entirely from decoding. Selection and paint counts match the baseline
and the JS geometry stage makes no Wasm allocations.

| Scope, per 129 tiles | Reuse calls | Shared or direct calls | Reuse requested bytes | Shared or direct requested bytes |
| --- | ---: | ---: | ---: | ---: |
| Decode, either style | 1,695,802 | 297,278 | 168,295,532 | 29,623,845 |
| Americana total | 1,764,397 | 365,873 | 243,675,721 | 105,004,034 |
| Liberty subset total | 1,719,221 | 320,697 | 171,367,522 | 32,695,835 |

## Scope

The fast paths in this run required feature-independent line caps, joins,
miter and round limits and dash patterns. They rejected GeoJSON-VT clip
keys on selected source layers. The [follow-up experiment](worker-cache.md)
covers these inputs and measures cache retention. Filters, sort keys and
supported paint can still use IDs and tags. The [original workload limits](worker-vertices.md#what-one-traversal-does)
apply. All three paths use GL JS tessellation. The cache trades tile-local
JS memory for fewer coordinate loads. Allocation counts exclude the JS
heap and say nothing about peak memory. Worker transfer, GPU uploads and
frame time remain unmeasured.

## Reproduction

Use the [same environment and local inputs](worker-vertices.md#reproduction).
The comparison uses Node 26.13.0, Rust 1.100.1 with Wasm SIMD, GL JS 6.23.0
at `af818e1b7`, Rolldown 1.3.4 and Style Spec 27.6.0 on macOS arm64.

```sh
cargo test --locked --test mvt
export ML_GL_JS_ROOT="$GL_JS" ML_STYLE_SPEC="$PKG"
manifest="$PWD/docs/measurements/poi-z14.sha256"
(cd "$TILES" && shasum -a 256 -c "$manifest") || exit 1
set --
while read -r hash tile; do set -- "$@" "$TILES/$tile"; done < "$manifest"
test "$#" -eq 129 || exit 1
export WARMUP=5 ROUNDS=12
for run in 1 2 3; do
    for style in americana liberty; do
        node benches/worker-vertices.mjs --pipeline "$STYLES/$style.json" "$@" || exit 1
    done
done
```

The JSON field `change` compares direct with reuse. The other two comparisons
are `sharedVsReuse` and `directVsShared`. The original command without
`--pipeline` continues to compare fresh and retained scans.

For the shorter building check, use the same environment and two tiles
from the manifest.

```sh
WARMUP=1 ROUNDS=3 node benches/worker-vertices.mjs --pipeline tests/compatibility/fill-buildings.json \
    "$TILES/14-8803-5377.mvt" "$TILES/14-14554-6452.mvt"
```
