# ml2drender reports and tools

Start with [Interactive maps with React and Svelte](interactive-map-api.md)
for the renderer API and its relationship to the style evaluator.
These reports cover the [ml2drender source at b8b9f02](https://github.com/MIERUNE/ml2drender/tree/b8b9f02dd619a5f69e3ce8ae1738e495489f1db0)
and the earlier revisions named in individual reports.

See [VM integration](integration/README.md) for the renderer API roadmap, GL JS worker comparisons and frame measurements in this repository.

## Reproduce a measurement

Commands, scripts and patches use the renderer repository layout. Paths like
`docs/measurements` in command examples refer to that checkout. To restore
the original layout, run the following in an ml2drender clone.

```sh
git worktree add --detach ../ml2drender-replay b8b9f02dd619a5f69e3ce8ae1738e495489f1db0
cd ../ml2drender-replay
```

Use the revisions, build options and fixtures listed in the report.
Some experiments also require a local tile snapshot.

## Map sessions and runtime changes

- [MapSession verification](measurements/map-session/README.md)
- [Feature state transfers in MapSession](measurements/map-session/feature-state.md)
- [Unchanged feature state](measurements/feature-state-resend.md)
- [Querying a displayed frame](measurements/feature-queries.md)
- [Layer edit render coverage](measurements/layer-edits.md)
- [Live layer, source and image render tests](measurements/live-layer-edits.md)
- [Inline style replacement](measurements/set-style.md)
- [Timed paint replay in the GL JS render tests](measurements/timed-paint.md)
- [Updating one point in an inline GeoJSON source](measurements/geojson-updates.md)
- [Rendering after the ml-style-vm update](measurements/ml-style-vm-d30f430.md)

## Browser rendering and camera motion

- [Sharing browser demo assets between workers](measurements/browser-assets.md)
- [Browser demo startup in Web Mercator](measurements/browser-startup.md)
- [Browser demo tile size and margin](measurements/browser-tiles.md)
- [Tile edges in the browser demo](measurements/browser-tile-edges.md)
- [Continuous camera replay](measurements/continuous-replay.md)
- [Continuous symbol fades](measurements/continuous-fades.md)
- [Stationary symbol fades](measurements/stationary-fades.md)
- [Coverage during symbol transitions](measurements/icon-crossfade.md)
- [Progressive glyph previews in a Chrome worker](measurements/progressive-glyph-previews.md)

## Globe and projections

- [Globe atmosphere at zero pitch](measurements/globe-atmosphere.md)
- [Globe memory and moving views](measurements/globe-motion.md)
- [Globe geometry during repeated zooms](measurements/globe-camera-cache.md)
- [Globe horizon outline](measurements/globe-limb.md)
- [Globe raster sampling on a projected tile mesh](measurements/globe-raster-mesh/README.md)
- [Sampling tiled rasters on the Globe](measurements/globe-raster-runs.md)
- [Globe fill redraw optimization](measurements/globe-redraw.md)
- [Globe fill and line subdivision](measurements/globe-subdivision.md)
- [Projected path refinement](measurements/adaptive-edges.md)
- [Empty cells in projected tile masks](measurements/empty-projection-cells.md)
- [Projected fill pruning and edge reuse](measurements/projected-fill-pruning.md)
- [Wasm projection batches](measurements/wasm-projection-rows.md)

## Tiles, sources and memory

- [Cache replay](measurements/cache-replay.md)
- [GeoJSON tiling and clustering](measurements/geojson-tiling.md)
- [Output-sized Mercator framebuffers](measurements/mercator-margin.md)
- [Projected MVT export](measurements/mvt-export.md)
- [Overzoom geometry bounds](measurements/overzoom-bounds.md)
- [Memory retained by symbol and fill buckets](measurements/retained-buckets.md)
- [Keeping tiles across zoom changes](measurements/retained-tiles.md)
- [Reserving output for a grid of cached tiles](measurements/tile-output.md)

## Lines, fills, points and rasters

- [Line drawing](measurements/line-drawing.md)
- [Wasm SIMD line profile on Americana](measurements/wasm-lines/README.md)
- [Clipping thin line segments](measurements/thin-line-clipping.md)
- [Skipping offscreen Mercator lines](measurements/mercator-line-clipping.md)
- [Empty line buckets](measurements/empty-line-buckets.md)
- [Empty fill groups](measurements/fill-empty-groups.md)
- [Skipping redundant fill work](measurements/fill-occlusion.md)
- [Polygon scans for opaque fills](measurements/fill-polygon-scan.md)
- [Translucent fill scans and polygon bounds](measurements/translucent-fill-bounds.md)
- [Drawing circles and heatmaps](measurements/point-layers.md)
- [Translucent raster shading and RGBA output](measurements/translucent-raster.md)

## Labels, fonts and glyphs

- [Style-declared OpenType fonts](measurements/font-faces.md)
- [Host-provided glyphs](measurements/host-glyphs.md)
- [Decoding SDF glyph ranges](measurements/glyph-pbf.md)
- [Glyph discovery after a preview](measurements/glyph-preview.md)
- [Japanese label benchmarks](measurements/japanese-labels.md)
- [Short horizontal label shaping](measurements/single-line-shaping.md)
- [Sharing line vertices and label quads](measurements/shared-symbol-geometry.md)
- [Sharing layout inputs during symbol bucket construction](measurements/symbol-layout-inputs.md)
- [Skipping transparent SDF fragments](measurements/sdf-coverage.md)
- [Text edge quality](measurements/text-quality.md)

## Render tests and image quality

- [Render quality limits](measurements/render-quality.md)
- [Flat GL JS render tests](measurements/flat-render-tests.md)
- [Flat camera roll and PNG-backed Canvas fixtures](measurements/static-fixtures.md)
- [Parallel GL JS render tests](measurements/parallel-render-tests.md)
- [Comparing the renderer with MapLibre GL JS on Metal](measurements/gl-js-metal.md)
