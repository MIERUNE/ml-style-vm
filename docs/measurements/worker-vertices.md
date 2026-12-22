# From MVT bytes to line and fill vertex buffers

On 2026-12-22, retaining a `PaintScan` per layer reduced Wasm allocation
requests by **64.9% in paint** and **4.2% across the traversal** on Americana.
Paint took 1.40–4.66% less time in the three runs. Total time changed by
−1.40% to +1.42%, comparable to variation on the Liberty control. Geometry
was the largest stage. These runs show no consistent end-to-end speedup.

The [follow-up measurement](worker-pipeline.md) keeps the retained scans
and changes how Wasm and GL JS share tile data and build geometry.

## Work checked

The test used `0fa8560` plus this benchmark and the same 129 tiles as
the [GL JS worker comparison](worker-tiles.md). Both scan lifetimes
matched GL JS byte for byte in every process. The building test also
matched across 59,070 vertices and 2,599,080 bytes of paint on two tiles.
Changing one vertex end, changing an index byte, flipping a paint bit
and withholding an attribute each failed a separate verification run.

| Style | Visible layers | Buckets | Ranges | Vertices | Layout and index bytes | Paint columns | Paint bytes |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| Americana | 340 | 4,802 | 91,821 | 2,864,977 | 42,888,996 | 10,242 | 61,202,276 |
| Liberty subset | 79 | 3,848 | 105,834 | 3,048,639 | 44,629,932 | 0 | 0 |

Bucket, range and vertex counts include geometry once per shared layout,
including layers with uniform paint. Paint counts include each dynamic
column once per layer. Byte counts are used lengths. Liberty has no dynamic
paint in scope, so its two variants do the same work.

## Timing

Each process ran both variants in alternating order, with five warmup
pairs and twelve measured pairs. A sample is elapsed milliseconds per
traversal divided by 129. Times below are the median of three process
medians in ms/tile. Each process first took the median of the twelve
paired percentage changes, calculated as `100 × (reused / fresh − 1)`.
Those changes are independent of the ratio of the displayed times.
The total includes dropping decoded tiles and temporary Rust buffers.

| Stage | Americana fresh | Americana reused | Liberty fresh | Liberty reused |
| --- | ---: | ---: | ---: | ---: |
| Decode | 0.780 | 0.785 | 0.785 | 0.787 |
| Select and sort | 0.129 | 0.126 | 0.042 | 0.042 |
| Geometry and indices | 1.830 | 1.879 | 2.029 | 2.071 |
| Paint and delivery | 0.442 | 0.426 | 0.001 | 0.001 |
| Total | 3.322 | 3.388 | 2.899 | 2.944 |

| Process pair | Americana paint | Americana total | Liberty total |
| --- | ---: | ---: | ---: |
| 1 | −1.40% | +1.42% | +1.44% |
| 2 | −3.72% | +0.11% | +1.13% |
| 3 | −4.66% | −1.40% | −0.59% |

One additional process per style with `WARMUP=10` and `ROUNDS=12` gave
−4.41% for Americana paint, +0.23% for Americana total and −0.25% for
Liberty total. Absolute times varied across processes. The output and
allocation counts stayed identical at both warmup lengths.

## Wasm allocations

An untimed pass counts allocation and reallocation requests and the
requested bytes for a full traversal after warmup. Stage counters sum to
the total. All three processes returned the same counts. Fresh scans
are created for each nonempty bucket and endpoint set. Reused scans
retain their storage across tiles at the same zoom. Initial setup of the
retained scans happens in verification. Both variants allocate the
per-bucket columns and per-vertex output buffers during each traversal.

| Americana stage | Fresh requests | Reused requests | Fresh bytes | Reused bytes |
| --- | ---: | ---: | ---: | ---: |
| Decode | 1,695,802 | 1,695,802 | 168,295,532 | 168,295,532 |
| Select and sort | 27,127 | 27,127 | 6,872,981 | 6,872,981 |
| Paint and delivery | 118,274 | 41,468 | 75,374,261 | 68,507,208 |
| Total | 1,841,203 | 1,764,397 | 250,542,774 | 243,675,721 |

Liberty made 1,719,221 requests for 171,367,522 bytes in both variants.
Geometry uses JS heap storage, which the Wasm counter cannot observe.
The counters also exclude the host copies of the delivered paint
buffers. Requested bytes include short-lived allocations and do not
estimate peak memory.

## What one traversal does

The [Node driver](../../benches/worker-vertices.mjs) reads uncompressed MVT
bytes once and sends them to the [Wasm benchmark](../../benches/worker_vertices.rs)
before timing. It selects visible, non-pattern line and fill layers for
`openmaptiles` at zoom 14. Style compilation, paint plan construction and
GL JS layer recalculation are outside the loop. The source, zoom and layer
selection stay fixed. Each pass starts from the encoded bytes.

1. Rust **decodes the MVT** into features with IDs, geometry types and
   dictionary-backed properties. JS opens the same bytes and creates
   the vector tile features needed by the selected source layers. GL JS
   loads coordinates lazily during geometry construction.
2. To **select and sort** rows, Rust evaluates each `FilterGroup` once
   per tile. Ungrouped layers use their scalar filter or select all rows.
   The VM evaluates sort keys and retains tile order for ties. Layers
   sharing a layout and zoom range share one ordered list.
3. The host **builds geometry** from the ordered feature indices. It passes
   just those rows to GL JS with the filter and sort key removed.
   `LineBucketBuilder` and `FillBucketBuilder` produce layout vertices
   and indices. At each paint write the host records the exclusive
   vertex end in Wasm memory. No GL JS paint evaluation runs here.
4. The VM **evaluates paint** using `PaintScan` in direct mode
   with f64 components. The [shared adapter](../../benches/support/worker_paint.rs)
   selects source paint at zoom 0 and composite paint at zooms 14 and 15,
   including inherited fill outlines. Rust packs the attributes and
   expands each row over its vertex range. JS copies each completed
   column into an owned typed array and retains the output through the
   end of the tile.

Before timing, each variant independently replays all tiles against the
original GL JS families with their filters, sort keys and paint binders.
The host checks every emitted feature index and range end, the used bytes
of the layout and index arrays and all nine supported paint attributes when
present. Missing or extra buckets and columns fail verification. This checks
the adapter's use of GL JS geometry. Both paths use the same tessellator.

The benchmark excludes sprite patterns, symbol placement, feature queries,
GPU uploads, draw calls and pixel output. It measures one specific
JS–Wasm split, including the second MVT reader and synchronous copies.
Changing that boundary can change the result.

## Reproduction

Use the [worker comparison setup](worker-tiles.md#reproduction), including
the [style snapshots](renderer.md#reproduction), GL JS 6.23.0 at `af818e1b7`,
Rolldown 1.3.4 and Style Spec 27.6.0. The run used macOS arm64, Rust 1.100.1,
Node 26.13.0 and Wasm SIMD. Install the `wasm32-unknown-unknown` Rust target.
The input files remain local.

```sh
export ML_GL_JS_ROOT="$GL_JS" ML_STYLE_SPEC="$PKG"
manifest="$PWD/docs/measurements/poi-z14.sha256"
(cd "$TILES" && shasum -a 256 -c "$manifest") || exit 1
set --
while read -r hash tile; do set -- "$@" "$TILES/$tile"; done < "$manifest"
test "$#" -eq 129 || exit 1
export WARMUP=5 ROUNDS=12
for run in 1 2 3; do
    for style in americana liberty; do
        node benches/worker-vertices.mjs "$STYLES/$style.json" "$@" || exit 1
    done
done
```

For a short check of fill sorting, shared geometry and outline fallback,
use the two [building test tiles](worker-tiles.md#fill-bucket-vertex-ranges).

```sh
WARMUP=1 ROUNDS=3 node benches/worker-vertices.mjs tests/compatibility/fill-buildings.json \
    "$TILES/14-8803-5377.mvt" "$TILES/14-14554-6452.mvt"
```
