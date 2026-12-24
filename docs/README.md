# ml-style-vm documentation

Start with [one filter in Rust](../README.md#example) or follow the same
five roads from the [illustrated walkthrough](how-it-works.md) to
[CLI inspection](style-tools.md#inspect-the-example-style) and
[batch evaluation in Rust](usage.md#evaluate-five-roads).

## Use the library or CLI

| Task | Guide |
| --- | --- |
| Load a style and diagnose errors | [JSON text or parsed values](usage.md#choose-a-json-entry-point), [validation](usage.md#validate-a-style-document) and [layer diagnostics](usage.md#diagnose-layer-expressions) |
| Run a filter or expression | [Filter syntax](usage.md#compile-a-filter) and [evaluation at a fixed zoom](usage.md#evaluate-expressions-at-a-fixed-zoom) |
| Evaluate many features | [Choose a plan](usage.md#choose-a-plan), [visit matching layers](usage.md#evaluate-a-group-of-layers) or [retain feature indices](usage.md#retain-matches-by-layer) |
| Prepare tile data | [Source metadata](usage.md#read-source-metadata), [properties and feature IDs](style-tools.md#choose-which-tile-inputs-to-keep), [MVT attributes](usage.md#read-vector-tile-attributes) and [coordinates](usage.md#supply-tile-coordinates) |
| Draw a tile at a different zoom | [Layer visibility and filter zoom](usage.md#configure-a-layer-scan), [overzoom](style-tools.md#account-for-overzoom) and [scan reuse](usage.md#reuse-a-layer-scan-across-tiles) |
| Decide what to reevaluate | [Evaluation inputs](usage.md#inspect-evaluation-inputs), [global state](usage.md#select-updates-by-global-state-key) and [feature state](usage.md#select-updates-by-feature-state-key) |
| Update a style | [Choose between state changes, layer edits and whole-document revisions](usage.md#choose-an-update-path) |
| Reuse compiled styles between runs | [Archive a style and handle cache invalidation](usage.md#cache-compiled-styles-and-expressions) |
| Inspect, lint, migrate or optimize JSON | [Style tools and the `ml-style` CLI](style-tools.md), [exit status and diagnostics](style-tools.md#check-the-exit-status) |
| Investigate unexpected results | [Plan and scan errors](usage.md#diagnose-a-plan-or-scan-error), [runtime fallbacks](usage.md#error-handling), [MapLibre compatibility](compatibility.md) and [evaluation limits](usage.md#compatibility-and-limits) |
| Configure a build | [Locale support](usage.md#locale-sensitive-comparisons) and [`no_std` with `alloc`](usage.md#using-no_std-with-alloc) |

## Work on the evaluator

- [Development](development.md) covers local tests, generated data and CI.
  For differences between engines, start with [upstream comparisons](development.md#upstream-comparisons).
  For differences between Rust evaluation paths, see [fuzzing](development.md#fuzzing).
- To investigate performance, [inspect execution paths](benchmarks.md#inspect-a-styles-execution-paths),
  [run benchmarks](benchmarks.md) or [interpret PR results](benchmarks.md#pull-request-comparisons).
  The [measurement index](measurements/README.md) lists experiments and reproduction steps.
- See [renderer integration](render/integration/README.md) for VM benchmarks and GL JS worker comparisons. The [ml2drender reports](render/INDEX.md) cover rendering, image comparisons and the interactive map API.
- The [OKF bundle index](index.md) lists design decisions, issues and measurements.
- [Releasing](releasing.md) covers the first publication and subsequent releases.

## Understand the design

| Architecture decision record | Status | Scope |
| --- | --- | --- |
| [0001 · Bytecode VM](adr/0001-bytecode-vm.md) | Accepted | Native and WebAssembly builds share an evaluator. |
| [0002 · Declarative map updates](adr/0002-reactive-state-and-control-api.md) | Proposed | Incremental updates should agree with a fresh compile. |
| [0003 · Rendering quality](render/integration/0003-gl-js-compatible-defaults-and-quality-options.md) | Accepted | ml2drender follows GL JS defaults and offers opt-in quality settings. |
| [0004 · Structural edits](adr/0004-structural-layer-edits.md) | Proposed | Apply layer changes, simple GeoJSON source declarations and state defaults in one batch. |
| [0005 · Open Knowledge Format](adr/0005-open-knowledge-format.md) | Accepted | Use OKF v0.3 YAML frontmatter on ADRs, issues and measurements. |
| [0006 · Backend-independent evaluation](adr/0006-backend-independent-evaluation.md) | Proposed | Review VM APIs for rendering, tileset queries and GIS editing. Use GL JS as a design check. |

The [issue index](issues/README.md) tracks open questions and the evidence
behind them. For structural changes today, use a retained
[`StyleCompiler`](usage.md#compile-successive-revisions).
