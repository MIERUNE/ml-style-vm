---
type: Measurement
title: "MVT bytes to JS typed arrays, 2026-12-20"
status: stable
---

# MVT bytes to JS typed arrays, 2026-12-20

Experimental harness on c16d560 with this benchmark added. macOS arm64,
Node 26.13.0, Rust 1.100.1, Wasm SIMD. Use the [renderer snapshots and
SHA-256 hashes](renderer.md). A is 14/8803/5377 and B is 14/14554/6452.

Americana clears the provisional 2× threshold in both modes. Liberty falls
below it, with input taking about 71–72% of Wasm time. Byte transfer alone
takes under 0.01 ms at the median. Profile decoding and attribute construction
on more light workloads before committing to a public input API.

## Results

Medians in ms/tile. Build includes tag validation, TagTable and Feature
construction. Wasm input includes transfer, prost and build. Speedup is
the paired JS/Wasm total ratio with interquartile range. Independent
medians need not add up. One process per fixture, view then slice in
separate instances, 80 warmups and 61 measured pairs each, alternating
engine order. Differences between modes include warmup and allocator
effects and cannot isolate the cost of slice by subtraction.

| Fixture | Mode | JS in | JS eval | JS out | JS total | Transfer | prost | Build | Wasm in | Wasm eval | Wasm out | Wasm total | Speedup |
|---|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| Americana A | view | 0.5123 | 11.3980 | 0.0373 | 11.9554 | 0.0054 | 0.3380 | 0.2242 | 0.5680 | 2.9180 | 0.0660 | 3.5575 | 3.3781 (3.2158–3.5227) |
| Americana A | slice | 0.5058 | 11.5229 | 0.0345 | 12.0671 | 0.0058 | 0.3390 | 0.1788 | 0.5261 | 2.9327 | 0.0705 | 3.5299 | 3.4240 (3.2976–3.5743) |
| Americana B | view | 0.4958 | 12.3198 | 0.0520 | 12.8717 | 0.0063 | 0.2448 | 0.1563 | 0.4077 | 3.1258 | 0.0748 | 3.6091 | 3.5786 (3.4814–3.6809) |
| Americana B | slice | 0.4856 | 12.2427 | 0.0495 | 12.7921 | 0.0069 | 0.2522 | 0.1279 | 0.3895 | 3.0568 | 0.0745 | 3.5297 | 3.6536 (3.5115–3.7612) |
| Liberty A | view | 0.4545 | 0.8549 | 0.0011 | 1.3192 | 0.0035 | 0.3187 | 0.2131 | 0.5360 | 0.1907 | 0.0272 | 0.7540 | 1.7752 (1.7146–1.8527) |
| Liberty A | slice | 0.4455 | 0.8548 | 0.0010 | 1.3049 | 0.0035 | 0.3261 | 0.1558 | 0.4882 | 0.1568 | 0.0277 | 0.6754 | 1.9305 (1.8766–1.9936) |

| Fixture | Composite properties on present layers | Matched property-feature pairs at each endpoint | Total values including upper endpoint |
|---|---:|---:|---:|
| Americana A | 617 | 1523 | 4511 |
| Americana B | 617 | 1955 | 5737 |
| Liberty A | 0 | 0 | 324 |

## Scope and checks

- Both engines start with the same uncompressed bytes, materialize all
  layers' attributes and skip geometry. JS uses vector-tile and pbf.
  Wasm copies into reusable linear memory. Style setup and initial
  discovery of present layers are outside timing.
- Same selection as the decoded benchmark, using Style Spec predicates
  and normalized expressions in Node. Fixed properties run once per layer.
  Dynamic number, color and formatted properties run for matched rows at z.
  Only composite properties repeat at z+1, keeping the z matches. Evaluation
  includes writing match indices, creating Wasm matchers and staging values
  (Rust clones and JS references). Americana triggers missing-property
  fallback warnings during preflight.
- Both pack reusable numeric and premultiplied RGBA f32 arrays, UTF-8
  label bodies with u32 end offsets and per-layer counts with row indices.
  Wasm output includes synchronous JS views or copies of all five arrays,
  clearing staged values and dropping the tile. JS reclamation depends on GC.
  Every pair checks all buffers outside timing, exact for integers and
  bytes, float tolerance 1e-6 times max(1, absolute JS value).
- This measures a style evaluation pipeline. It omits layout families,
  rich section metadata, inline images, vertex generation, worker transfer
  and rendering. A GL JS worker that also needs JS features may incur
  duplicate decoding. Validate that integration separately.

## Reproduction

Set STYLES and TILES as in the renderer benchmark.

```sh
deps=$(mktemp -d)
npm install --prefix "$deps" --ignore-scripts @maplibre/maplibre-gl-style-spec@27.6.0 @mapbox/vector-tile@3.0.0 pbf@5.2.0
modules="$deps/node_modules"
spec="$modules/@maplibre/maplibre-gl-style-spec"
for tile in 14-8803-5377 14-14554-6452; do
    node benches/boundary.ts "$spec" "$STYLES/americana.json" openmaptiles 14 "$TILES/$tile.mvt" "$modules"
done
node benches/boundary.ts "$spec" "$STYLES/liberty.json" openmaptiles 14 "$TILES/14-8803-5377.mvt" "$modules"
```
