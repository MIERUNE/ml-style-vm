---
type: Measurement
title: "GL JS worker tile comparisons"
status: stable
---

# GL JS worker tile comparisons

On 2026-12-22 the [Rust test](../../../tests/worker_tiles.rs) matched the
[GL JS worker index](../../../scripts/worker-tiles.mjs) on both styles below.
The run used `5d51f7b` plus this test, Rust 1.100.1 and Node 26.13.0 on
macOS arm64. Each style ran across the same 129 uncompressed zoom 14 tiles
in [manifest order](../../measurements/poi-z14.sha256). The compiled groups and the GL JS
index persisted through each traversal.

| Style | Visible families | Visible layers | Family hits | Layer hits |
| --- | ---: | ---: | ---: | ---: |
| Americana | 44,211 | 45,624 | 122,348 | 124,614 |
| Liberty subset | 7,321 | 10,030 | 118,927 | 138,069 |

A family contains one or more layers that share a layout and zoom bounds.
Counts include each tile once, including visible families with no hits.
A feature matching a family of three layers contributes one family hit
and three layer hits. The test checks the live and archive-restored
programs against the same reference and counts each result once.

For a negative control, replay the JS result for Americana on 14/8803/5377.
The unchanged result passed. Reversing the IDs of a shared family, reversing
the hit list for `cemetery-fill` and dropping an empty family each failed
the test independently.

## What is compared

GL JS builds `StyleLayerIndex` from dereferenced layers for the selected
source. For each source layer present in the tile, the script checks the
family head's visibility with `isHidden(zoom, true)` and applies its
`getTileFilter()` to features in tile order. The JS decoder uses
`@mapbox/vector-tile` 3.0.0 and `pbf` 5.2.0. Missing attributes in Americana
triggered fallback warnings in GL JS. Their returned results were included.

Rust independently decodes the MVT into [tag tables](../../../benches/support/mvt.rs).
It checks each supported `FilterGroup` slot against scalar evaluation, including
hidden members. Within each source layer it compares the ordered families,
their layer IDs and the exact feature index lists with JS. The offline fixture
also covers a nonadjacent `ref` layer, an empty match list, a missing source
layer, another source and both zoom limits.

The default comparison ends at filtering. The harness requires integer minimum zooms
because the worker rounds down for bucket construction and the VM uses the
declared display threshold. It also excludes global state, promoted IDs
and filters that require coordinates or camera data.

## Line paint attributes

On 2026-12-22, the same two traversals with `internal-testing` also checked
the line attributes written by GL JS 6.23.0. Both freshly compiled and
archive-restored VM programs matched every bit. The run used `89f818d`
plus the line paint test, with the toolchain and inputs above.

| Style | Layer and tile pairs | Columns | Source rows | Composite rows | Float32 words |
| --- | ---: | ---: | ---: | ---: | ---: |
| Americana | 3,886 | 10,119 | 6,258 | 191,129 | 470,419 |
| Liberty subset | 0 | 0 | 0 | 0 | 0 |

The [GL JS adapter](../../../scripts/worker-paint.mjs) recalculates
each matched line layer and uses its `ProgramConfiguration.populatePaintArrays`
to write one vertex per ordered filter hit. It reads the used portion of
each attribute buffer as 32-bit words. The [Rust test](../../../tests/worker_tiles/paint.rs)
independently selects feature-dependent width, gap width, offset, blur,
opacity and color. It evaluates those columns with `write_paint_rows`
in direct mode. The fixture covers all six properties, including a shared
layout with different paint and a zoom-only blur that stays uniform.

Each row counts one property on one matching feature. Source expressions
run at zoom 0 and composite expressions at tile zoom and tile zoom + 1.
The filter always runs at tile zoom. Each numeric endpoint takes one Float32
word. Colors use two. The test keeps premultiplied channels in f64 until it
multiplies by 255, floors, clamps to a byte and packs the RG and BA pairs
as GL JS does. The counts include only layer and tile pairs with at least
one such column and hit. The Liberty subset exercises the absence of dynamic
line attributes.

For a negative control on Americana 14/8803/5377, the unchanged
reference passed. Flipping one color bit, changing a binder kind, exchanging
the two width endpoints and removing one word each failed independently.

## Line bucket vertex ranges

On 2026-12-22 the [bucket adapter](../../../scripts/worker-buckets.mjs)
ran GL JS 6.23.0's `LineBucketBuilder` on the same tiles. The VM at
`16960ac` plus this test matched GL JS in both compiled and archive-restored
form. The counts cover layers with at least one hit and a dynamic column
from the six properties above. A shared bucket contributes once per such
layer. The Liberty subset had no qualifying layer.

| Style | Layer and tile pairs reordered | Feature ranges | Vertices | Float32 words |
| --- | ---: | ---: | ---: | ---: |
| Americana | 85 | 77,145 | 2,524,662 | 15,237,309 |
| Liberty subset | 0 | 0 | 0 | 0 |

The adapter records the original feature index and exclusive vertex end
at each call to `populatePaintArrays`. Rust evaluates `line-sort-key`,
preserves tile order on ties and checks the index at every draw position.
For each nonempty range, the adapter checks every word against the first
vertex and compares that vertex to the sample for the original filter hit.
This connects the VM column comparison to the full GL JS buffer without
sending millions of repeated words to Rust.

GL JS supplies the geometry and vertex counts. The test uses overscaling 1
and disables subdivision. It does not compare tessellators, query indexes,
pattern or dash attributes, symbol placement or pixels. Paint and sort keys
that require coordinates are unsupported.

## Fill bucket vertex ranges

On 2026-12-22 the same comparison on `b3faa7b` plus the fill test used GL JS
`FillBucketBuilder` for `fill-color`, `fill-outline-color` and `fill-opacity`.
Both freshly compiled and archive-restored programs matched every word.
Rust evaluates `fill-sort-key` and uses `PropertyMap::fallback_key` for
an omitted outline. GL JS gives that outline its own attribute buffer.
The test assumes non-polar tiles with no corner rounding or subdivision.

| Style | Tiles | Dynamic layer and tile pairs | Reordered | Ranges | Vertices | Float32 words |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Americana | 129 | 123 | 0 | 1,567 | 31,630 | 63,260 |
| Liberty subset | 129 | 0 | 0 | 0 | 0 | 0 |
| [Building test style](../../../tests/compatibility/fill-buildings.json) | 2 | 4 | 4 | 432 | 118,140 | 649,770 |

Only Americana's water color contributed dynamic fill attributes in the
two original styles. The building test orders 216 features by decreasing
height on two real tiles. Its two layers share geometry. The first writes
composite fill and inherited outline colors plus source opacity. The second
writes an explicit source outline. Counts include shared ranges once per
layer. The original line totals above were unchanged.

## Sparse feature state updates

The [line fixture](../../../tests/compatibility/line-bucket.json) shares
geometry across two layers with different paint. It includes tied sort
keys, a multiline feature, a filtered row, ID zero, an absent ID and a
degenerate line. GL JS emits 22 vertices. Two nonadjacent ranges with
ID 7 account for 14 of them. The degenerate line stays in the draw order
with an empty range.

The adapter serializes and restores GL JS's `FeaturePositionMap` and calls
`LineBucket.update` with replacement states. The [recorded output](../../../tests/compatibility/line-bucket.expected.json)
contains the initial frame and four updates, each with one sample per
nonempty range for each column. The [Rust test](../../../tests/worker_tiles/state.rs)
compares full evaluation against every frame. It also evaluates just the
changed rows, uses `feature_state_keys()` to select attributes to rewrite,
and checks the entire retained buffer against full evaluation.

| Frame | Change | Float32 words written by the Rust test |
| --- | --- | ---: |
| 0 | Initial population | 176 |
| 1 | Set hover and extra width on ID 7 | 98 |
| 2 | Set hover on ID 0, remove hover and change width on ID 7 | 118 |
| 3 | Update an unknown ID and the empty range | 0 |
| 4 | Clear IDs 7 and 0 | 48 |

These counts describe a test renderer's writes. They do not measure GL JS
uploads or imply a batched VM state API. For negative controls, rerun the
fixture with each change in isolation. Keeping tile order, skipping the
second range for ID 7, ignoring removed keys and rewriting every stateful
attribute on changed rows each failed. Flipping a bit in the second vertex
of the GL JS width buffer also failed before the adapter reduced the range
to one sample.

The [fill fixture](../../../tests/compatibility/fill-bucket.json) uses the
same update sequence with opacity in place of width. Its [GL JS frames](../../../tests/compatibility/fill-bucket.expected.json)
cover 24 vertices and 16 triangles. ID 7 has two ranges of eight vertices,
one for a polygon with a hole and one for two disjoint polygons. The
initial frame writes 312 words. The updates write 176, 216, zero and 56
words respectively, including both endpoints of the inherited outline.
Reversing the hole's winding left all paint words unchanged but reduced
the triangle count to 12. Changing one duplicate ID, adding an explicit
outline to the first layer and dropping the sort key each changed the
live replay independently.

## Reproduction

Run from the repository root in a fresh shell. The worker benchmarks share
the [GL JS setup](#gl-js-setup) and [traversal inputs](#traversal-inputs).
Keep the same shell open for the benchmark you choose.

### Offline checks

With Cargo dependencies cached, these checks need no external style or tile
files. Rust replays the ordered hits, line and fill fixtures. The live Rust
test returns early when `ML_WORKER_TILES` is unset. Node runs the geometry
and buffer transfer tests and skips the generated Wasm fixture.

```sh
cargo test --offline --locked --all-features --test mvt --test worker_tiles
node --test scripts/worker-vertices.test.mjs
```

### GL JS setup

Use a local GL JS 6.23.0 checkout with development dependencies and generated
sources (`npm run codegen` in that checkout). The run used
`af818e1b7628f6282aae95a921f033f2a89af543` with Rolldown 1.3.4.
The `src/style`, `src/data` and `src/source` trees match the GL JS corpus
revision `09dcd1c`. Point `ML_STYLE_SPEC` at the built
[Style Spec package](../../../reference/style-spec.json) at version 27.6.0.

```sh
export ML_GL_JS_ROOT=/absolute/path/to/maplibre-gl-js
export ML_STYLE_SPEC=/absolute/path/to/maplibre-gl-style-spec
```

Rerun the [offline checks](#offline-checks) with these variables set to
compare the recorded state frames with GL JS and run the generated MVT
fixture. The Wasm fixture and benchmarks require the `wasm32-unknown-unknown`
Rust target. To inspect the frames directly, run
`node scripts/worker-tiles.mjs --line-buckets --fixture` or
`node scripts/worker-tiles.mjs --fill-buckets --fixture`.

### Traversal inputs

Use the [single-tile renderer snapshots](renderer.md#reproduction). The
worker runs used the Liberty subset from [these style checksums](../../measurements/layer-edits/styles.sha256).
The Liberty file in `benches/styles.sha256` has a different hash.
The repository includes the [tile manifest](../../measurements/poi-z14.sha256) only. Supply
the 129 uncompressed tiles locally. This block checks both styles and
all tiles, then sets the shell's positional arguments (`"$@"`) in manifest order.

```sh
STYLES=/absolute/path/to/styles
TILES=/absolute/path/to/tiles
checksums="$PWD/docs/measurements/layer-edits/styles.sha256"
manifest="$PWD/docs/measurements/poi-z14.sha256"
(cd "$STYLES" && shasum -a 256 -c "$checksums") || exit 1
(cd "$TILES" && shasum -a 256 -c "$manifest") || exit 1
set --
while read -r digest tile; do set -- "$@" "$TILES/$tile"; done < "$manifest"
test "$#" -eq 129 || exit 1
```

### Live tile comparisons

On macOS and Linux, join the paths with `:` for the Rust test. It defaults
to source `openmaptiles` and zoom 14. Keep the tile list and style local
to each invocation. A later test that inherits only the tile list will fail.

```sh
worker_tiles=$(IFS=:; printf '%s' "$*")
for style in americana liberty; do
    ML_WORKER_STYLE="$STYLES/$style.json" ML_WORKER_TILES="$worker_tiles" \
      cargo test --locked --release --all-features --test worker_tiles -- --nocapture || exit 1
done
ML_WORKER_STYLE=tests/compatibility/fill-buildings.json \
  ML_WORKER_TILES="$TILES/14-8803-5377.mvt:$TILES/14-14554-6452.mvt" \
  cargo test --locked --release --all-features --test worker_tiles -- --nocapture
```

To replay a single tile, replace `"$worker_tiles"` with that file's path. With
`internal-testing` the live test checks the [ordered hit expectations](../../../tests/compatibility/worker-tiles.json)
against `node scripts/worker-tiles.mjs --line-paint --fixture` and runs
`--buckets` on the tiles. Default Cargo features cover families and
ordered hits only.
