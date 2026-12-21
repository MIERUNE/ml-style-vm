# GL JS worker tile comparisons

On 2026-12-22 the [Rust test](../../tests/worker_tiles.rs) matched the
[GL JS worker index](../../scripts/worker-tiles.mjs) on both styles below.
The run used `5d51f7b` plus this test, Rust 1.100.1 and Node 26.13.0 on
macOS arm64. Each style ran across the same 129 uncompressed zoom 14 tiles
in [manifest order](poi-z14.sha256). The compiled groups and the GL JS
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

Rust independently decodes the MVT into [tag tables](../../benches/support/mvt.rs).
It checks each supported `FilterGroup` slot against scalar evaluation, including
hidden members. Within each source layer it compares the ordered families,
their layer IDs and the exact feature index lists with JS. The offline fixture
also covers a nonadjacent `ref` layer, an empty match list, a missing source
layer, another source and both zoom limits.

The comparison ends at filtering. It excludes bucket construction, sorting,
symbol placement and pixels. The harness requires integer minimum zooms
because the worker rounds down for bucket construction and the VM uses the
declared display threshold. It also excludes global state, promoted IDs
and filters that require coordinates or camera data.

## Reproduction

Use a local GL JS 6.23.0 checkout with development dependencies and generated
sources (`npm run codegen`). The tested checkout was
`af818e1b7628f6282aae95a921f033f2a89af543` with Rolldown 1.3.4.
The `src/style`, `src/data` and `src/source` trees match the GL JS corpus
revision `09dcd1c`. The script resolves Style Spec imports to
`ML_STYLE_SPEC`, a built copy of the [pinned package](../../reference/style-spec.json)
at version 27.6.0.

Set `GL_JS` to the checkout, `PKG` to the Style Spec package directory and
`STYLES` and `TILES` to the local data directories. Use the
[renderer style snapshots](renderer.md#reproduction)
and the files in the manifest. The repository contains no external tiles.
The live test takes a platform path list and defaults to source
`openmaptiles` and zoom 14.

```sh
export ML_GL_JS_ROOT="$GL_JS" ML_STYLE_SPEC="$PKG"
export ML_WORKER_SOURCE=openmaptiles ML_WORKER_ZOOM=14
manifest="$PWD/docs/measurements/poi-z14.sha256"
(cd "$TILES" && shasum -a 256 -c "$manifest") || exit 1
export ML_WORKER_TILES="$(awk -v root="$TILES/" '{print root $2}' "$manifest" | paste -sd: -)"
for style in americana liberty; do
    ML_WORKER_STYLE="$STYLES/$style.json" \
      cargo test --locked --release --all-features --test worker_tiles -- --nocapture || exit 1
done
```

To replay a single tile, set `ML_WORKER_TILES` to that file. The live test
also checks the [offline expectations](../../tests/compatibility/worker-tiles.json)
against `node scripts/worker-tiles.mjs --fixture`.
