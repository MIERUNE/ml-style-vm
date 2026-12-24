---
type: Measurement
title: "Waiting for a shared dash atlas"
status: stable
---

# Waiting for a shared dash atlas

The [streaming benchmark](worker-dashes.md) could resolve dash positions
immediately in a bucket-local atlas. GL JS 6.23.0 collects a tile's requests
and waits for the style's shared atlas before tessellating dashed lines.

The [worker diagnostic](../../../benches/worker-vertices.mjs) now exercises
a third ordering with `--atlas`. It builds geometry and ordinary paint
first, then fills the two dash buffers when the positions arrive. Across
129 tiles this left **zero projected rows waiting for a reply**. The
largest table of pending dash ranges used 640 bytes. The output buffers
already built at that point account for much more memory.

## What waits for the reply

The [GL JS adapter](../../../scripts/worker-buckets.mjs) computes dependencies
for every selected row, including degenerate lines. A line with no vertices
can still put a new pattern into the atlas. The adapter records one end
vertex and three pattern IDs for each nonempty range of each dash binder.
Adjacent ranges with the same IDs share an entry. The IDs refer to the
previous, current and next integer zoom.

The [replay](../../../benches/support/worker-atlas.mjs) owns the four 32-bit
words per entry, independent of Wasm memory. It assembles requests in GL JS
source-layer and family order even when the VM emits buckets in a different
order. One Node worker owns a 256 × 512 GL JS `LineAtlas` for the whole
traversal. Each cache policy starts with an empty atlas. Tiles with no
dependencies skip the request.

Once the worker replies, the adapter gives the saved ranges and positions
to the GL JS binders. Their zoom-in and zoom-out arrays start empty.
No geometry is decoded again to populate them.

## Results on 129 zoom-14 tiles

The [dynamic line fixture](../../../tests/compatibility/worker-lines.json)
made 129 requests with 810 keys in total. Seven distinct patterns occupied
63 atlas rows. The 103,320 nonempty binder ranges collapsed to 1,101 entries,
or 17,616 bytes over the traversal. The same encoding without coalescing
would take 1,653,120 bytes. A style that changes pattern on every feature
would get no reduction.

| Quantity at the request boundary | Maximum per tile |
| --- | ---: |
| Projected feature rows staged by GL JS across dashed families | 2,652 |
| Projected points in those rows | 27,812 |
| Projected points retained by the streaming path | 0 |
| Packed dash range tables | 640 bytes |
| Layout, index and ordinary paint buffers, used bytes | 1,276,824 bytes |
| Distinct backing stores of those buffers, including spare capacity | 3,003,928 bytes |

The reference sums the pending lists observed after GL JS populates each
family. Two families can stage separate copies of the same road. The
streaming path checks that all cache entries and live projected rows have
been released before each request. It retains the output buffers through
the reply. The two buffer rows describe the same storage and the maxima
are independent. The range table count excludes the string keys and JS
objects. These counts exclude the reference buffers used for verification,
worker messaging overhead, Wasm memory and GPU resources. They do not
establish a reduction in total memory or frame time.

## Geometry before the request

The three [cache policies](worker-bounded.md) produced the same buffers
and atlas at all limits. Peak live points during tessellation include the
active row before any eviction.

| Retained point limit | Stream peak | First fit peak | Longest peak |
| --- | ---: | ---: | ---: |
| 0 | 13,906 | 4,345 | 4,345 |
| 2,048 | 13,906 | 5,919 | 6,393 |
| 16,384 | 13,906 | 13,906 | 13,906 |

At 2,048 points the policies loaded 52,575, 95,438 and 102,422 geometries
respectively. The counts match the synchronous replay. The limit applies
to first fit and longest. Stream keeps each row until its last use.

## Verification

The independent GL JS path uses the original filters, sort order and
builders. Its atlas resolves dependencies in family order. The atlas
appends entries, so later families cannot change earlier positions.
Every policy checks the tile's ordered keys and returned positions, then
the final atlas entries, row count and pixels. The bucket checks cover
362 buckets, 104,235 vertex ranges, 4,102,724 vertices, 66,820,296 layout
bytes, 6,484,144 ordinary paint bytes and 130,927,552 dash bytes.

The [tests](../../../scripts/worker-vertices.test.mjs) cover numeric layer
IDs, multiple binders, empty ranges, missing replies for individual keys,
clipped lines, a tile with no dashes and atlas reuse across sparse tiles.
Both the two-tile building fill fixture (59,070 vertices) and the full
129-tile Americana control (2,864,977 vertices) matched GL JS without
issuing a dash request.

## Reproduction

We ran `d428e32` plus this change on 2026-12-23 with GL JS 6.23.0
at `af818e1b7`, Rolldown 1.3.4, Style Spec 27.6.0, Node 26.13.0,
Rust 1.100.1, macOS arm64 and Wasm SIMD. Use the
[local worker setup](worker-vertices.md#reproduction).

```sh
export ML_GL_JS_ROOT="$GL_JS" ML_STYLE_SPEC="$PKG"
export WORKER_HEAP=0 WORKER_PEAK=0 WORKER_TRANSFER=0
node --test scripts/worker-vertices.test.mjs
manifest="$PWD/docs/measurements/poi-z14.sha256"
(cd "$TILES" && shasum -a 256 -c "$manifest") || exit 1
set --
while read -r hash tile; do set -- "$@" "$TILES/$tile"; done < "$manifest"
test "$#" -eq 129 || exit 1
for points in 2048 0 16384; do
    WORKER_CACHE_POINTS="$points" node benches/worker-vertices.mjs --atlas \
        tests/compatibility/worker-lines.json "$@" || exit 1
done
```

Use the same manifest and the [Americana snapshot](renderer.md#reproduction)
with SHA-256 `00d3c2602a5cd452838eb17bd0c562a46591798075bfa17ce12f921a6711180e`
for the controls.

```sh
export WORKER_CACHE_POINTS=2048
node benches/worker-vertices.mjs --atlas tests/compatibility/fill-buildings.json \
    "$TILES/14-8803-5377.mvt" "$TILES/14-14554-6452.mvt"
node benches/worker-vertices.mjs --atlas "$STYLES/americana.json" "$@"
WARMUP=0 ROUNDS=1 node benches/worker-vertices.mjs --bounded \
    tests/compatibility/worker-lines.json "$@"
```

The host waits for one tile at a time and starts a new Wasm traversal
for each tile, including style setup. This pass checks output and counts.
Use the separate bounded benchmark for traversal timings. A renderer
with several tiles in flight can hold several sets of buffers at once.
