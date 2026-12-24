# Open design questions

Use the [usage guide](../usage.md) for the current API, the
[decision index](../index.md#architecture-decisions) for accepted and
proposed designs, and the [measurement index](../measurements/README.md)
for reproduction steps.

## Renderer API and performance

| Topic | Remaining work | Related evidence |
| --- | --- | --- |
| [Renderer API priorities](https://github.com/MIERUNE/ml-style-vm/blob/833b0280710a728a5d7ed1e4e47be3052ca1dd3f/docs/render/integration/renderer-cooperation-and-roadmap.md) | Measure typed paint across several data-driven layers, including internal copies and worker transfer. | [Composite paint](https://github.com/MIERUNE/ml-style-vm/blob/833b0280710a728a5d7ed1e4e47be3052ca1dd3f/docs/render/integration/composite-endpoints.md) and [Chicago frame replay](https://github.com/MIERUNE/ml-style-vm/blob/833b0280710a728a5d7ed1e4e47be3052ca1dd3f/docs/render/integration/typed-paint-frames/README.md) |
| [GL JS call sites](https://github.com/MIERUNE/ml-style-vm/blob/833b0280710a728a5d7ed1e4e47be3052ca1dd3f/docs/render/integration/gl-js-api.md) | Extend line and fill checks to formatted symbols, scheduling and placement. | [GL JS worker tiles](https://github.com/MIERUNE/ml-style-vm/blob/833b0280710a728a5d7ed1e4e47be3052ca1dd3f/docs/render/integration/worker-tiles.md) |
| [Structural edits](../adr/0004-structural-layer-edits.md#open-questions) | Decide when a replacement source can retain feature state if the same IDs refer to different features. | [Whole-style revisions](../measurements/structural-edits/README.md) |
| [VM performance and tools](vm-perf-and-tooling.md) | Investigate missed bytecode optimizations and test dictionary reuse and dispatch thresholds. | [VM diagnostics](../measurements/vm-profile/README.md) and [filter profile](../measurements/filter-profile.md) |
| [Renderer benchmarks](https://github.com/MIERUNE/ml-style-vm/blob/833b0280710a728a5d7ed1e4e47be3052ca1dd3f/docs/render/integration/renderer-benchmark.md) | Compare independently built geometry and measure complete worker messages and GPU uploads. | [Geometry peaks and buffer transfer](https://github.com/MIERUNE/ml-style-vm/blob/833b0280710a728a5d7ed1e4e47be3052ca1dd3f/docs/render/integration/worker-transfer.md) |

## Hardening and verification

| Topic | Remaining work | Related evidence |
| --- | --- | --- |
| [Resource limits and archive checks](archive-and-dos-hardening.md) | Bound compilation work and evaluate additional checks in CI. | [Shared values and archive limits](../measurements/archive-dag-dos.md) |
| [VM equivalence](formal-vm-equivalence.md) | Extend bounded proofs and compare generated styles with Style Spec JS. | [Expression comparisons](../measurements/expression-differential.md) |
| [Compiler and testing roadmap](perf-hardening-formalization.md) | Isolate second-key dispatch costs and track coverage across revisions. | [Compact bytecode and dispatch](../measurements/tile-replay.md#compact-bytecode-and-filter-dispatch) |

## Deferred spec extensions

- [Locale support](intl.md) tracks remaining differences in currency and unit labels. See [number formatting](../usage.md#locale-sensitive-numbers) and [collation](../usage.md#locale-sensitive-comparisons) for the available features.

## Resolved

- [Spatial evaluation](spatial-evaluation.md) keeps a single renderer path in 0.2. See the [frame measurements](https://github.com/MIERUNE/ml-style-vm/blob/833b0280710a728a5d7ed1e4e47be3052ca1dd3f/docs/render/integration/spatial-host.md#recheck-after-source-option-comparisons).
- [GeoJSON preprocessing](geojson-geometry.md) stays with the host that [supplies geometry](../usage.md#supply-tile-coordinates).
