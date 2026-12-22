# Open design questions

These notes track proposals and remaining work. For the current API, see
the [usage guide](../usage.md). [ADR 0001](../adr/0001-bytecode-vm.md) records
the VM decision. The [measurement index](../measurements/README.md) links to
experiments and reproduction steps.

## Renderer API and performance

| Topic | Remaining work | Related evidence |
| --- | --- | --- |
| [Renderer API priorities](renderer-cooperation-and-roadmap.md) | Check drawable row selection, worker transfer costs and frame time with typed paint columns. | [Composite paint](../measurements/composite-endpoints.md) |
| [GL JS call sites](gl-js-api.md) | Check worker scheduling, layout sharing and symbol handling. | [Layer edits](../measurements/layer-edits/README.md) |
| [VM performance and tools](vm-perf-and-tooling.md) | Investigate missed bytecode optimizations and test dictionary reuse and dispatch thresholds. | [VM diagnostics](../measurements/vm-profile/README.md) and [filter profile](../measurements/filter-profile.md) |
| [Renderer benchmarks](renderer-benchmark.md) | Validate comparable workloads on dense and sparse tiles. | [Decoded inputs](../measurements/renderer.md) and [JS output](../measurements/boundary.md) |

## Hardening and verification

| Topic | Remaining work | Related evidence |
| --- | --- | --- |
| [Resource limits and archive checks](archive-and-dos-hardening.md) | Bound compilation work and evaluate additional checks in CI. | [Shared values and archive limits](../measurements/archive-dag-dos.md) |
| [VM equivalence](formal-vm-equivalence.md) | Verify pruning rules, broaden generation and classify differences with Style Spec JS. | [Expression comparisons](../measurements/expression-differential.md) |
| [Compiler and testing roadmap](perf-hardening-formalization.md) | Investigate bytecode size, multi-key dispatch and coverage across revisions. | [VM fallback census](../measurements/vm-fallback-census.md) |

## Deferred spec extensions

- [GeoJSON preprocessing](geojson-geometry.md) considers optional tiling behavior.
  Hosts can already [supply tiled coordinates](../usage.md#supply-tile-coordinates).
- [Locale support](intl.md) tracks localized number formatting.
  [ICU4X collation](../usage.md#locale-sensitive-comparisons) is available with `intl-collator`.
