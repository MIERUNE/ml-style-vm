# Open design questions

Use the [usage guide](../usage.md) for the current API, the
[decision index](../README.md#understand-the-design) for accepted and
proposed designs, and the [measurement index](../measurements/README.md)
for reproduction steps.

## Renderer API and performance

| Topic | Remaining work | Related evidence |
| --- | --- | --- |
| [Renderer API priorities](../render/integration/renderer-cooperation-and-roadmap.md) | Measure typed paint across several data-driven layers, including internal copies and worker transfer. | [Composite paint](../render/integration/composite-endpoints.md) and [Chicago frame replay](../render/integration/typed-paint-frames/README.md) |
| [Spatial evaluation](spatial-evaluation.md) | Compare owned coordinates, borrowed coordinates and host evaluation by row and slot for `within` and `distance`. | [Tile coordinates](../usage.md#supply-tile-coordinates) and [linked Wasm size](../render/integration/renderer-wasm-size.md) |
| [GL JS call sites](../render/integration/gl-js-api.md) | Extend line and fill checks to formatted symbols, scheduling and placement. | [GL JS worker tiles](../render/integration/worker-tiles.md) |
| [Structural edits](../adr/0004-structural-layer-edits.md#open-questions) | Decide how to expose compiled GeoJSON options and report source replacement. | [Whole-style revisions](../measurements/structural-edits/README.md) |
| [VM performance and tools](vm-perf-and-tooling.md) | Investigate missed bytecode optimizations and test dictionary reuse and dispatch thresholds. | [VM diagnostics](../measurements/vm-profile/README.md) and [filter profile](../measurements/filter-profile.md) |
| [Renderer benchmarks](../render/integration/renderer-benchmark.md) | Compare independently built geometry and measure complete worker messages and GPU uploads. | [Geometry peaks and buffer transfer](../render/integration/worker-transfer.md) |

## Hardening and verification

| Topic | Remaining work | Related evidence |
| --- | --- | --- |
| [Resource limits and archive checks](archive-and-dos-hardening.md) | Bound compilation work and evaluate additional checks in CI. | [Shared values and archive limits](../measurements/archive-dag-dos.md) |
| [VM equivalence](formal-vm-equivalence.md) | Extend bounded proofs and compare generated styles with Style Spec JS. | [Expression comparisons](../measurements/expression-differential.md) |
| [Compiler and testing roadmap](perf-hardening-formalization.md) | Isolate second-key dispatch costs and track coverage across revisions. | [Compact bytecode and dispatch](../measurements/tile-replay.md#compact-bytecode-and-filter-dispatch) |

## Deferred spec extensions

- [GeoJSON preprocessing](geojson-geometry.md) considers optional tiling behavior.
  Hosts can already [supply tiled coordinates](../usage.md#supply-tile-coordinates).
- [Locale support](intl.md) tracks localized number formatting.
  [ICU4X collation](../usage.md#locale-sensitive-comparisons) is available with `intl-collator`.
