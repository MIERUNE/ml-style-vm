# ml-style-vm documentation

[How it works](how-it-works.md) introduces the bytecode VM and the stages of
processing a style.

## Use the library or CLI

| Task | Guide |
| --- | --- |
| Load a style and diagnose errors | [Validate a document](usage.md#validate-a-style-document) and [inspect individual layers](usage.md#diagnose-layer-expressions) |
| Run a filter or expression | [Filter syntax](usage.md#compile-a-filter) and [evaluation at a fixed zoom](usage.md#evaluate-expressions-at-a-fixed-zoom) |
| Evaluate many features | [Choose a plan](usage.md#choose-a-plan) for [filters](usage.md#evaluate-multiple-filters-at-a-known-zoom), [properties](usage.md#evaluate-selected-properties) or [layers](usage.md#evaluate-a-group-of-layers) |
| Integrate a renderer | [Evaluation inputs](usage.md#inspect-evaluation-inputs), [tile coordinates](usage.md#supply-tile-coordinates) and [state changes](usage.md#select-updates-by-feature-state-key) |
| Update a style | [Apply layer edits](usage.md#apply-a-batch-of-layer-edits) or [compile successive revisions](usage.md#compile-successive-revisions) |
| Inspect, lint, migrate or optimize JSON | [Style tools and the `ml-style` CLI](style-tools.md) |
| Check behavior across implementations | [MapLibre compatibility](compatibility.md) and [evaluation limits](usage.md#compatibility-and-limits) |

## Work on the evaluator

- [Development](development.md) covers local tests, generated data and CI.
  For differences between engines, start with [upstream comparisons](development.md#upstream-comparisons).
  For differences between Rust evaluation paths, see [fuzzing](development.md#fuzzing).
- The [benchmark guide](benchmarks.md) explains how to run workloads and interpret PR results.
  The [measurement index](measurements/README.md) lists experiments and their reproduction steps.
- [Releasing](releasing.md) covers the first publication and subsequent releases.

## Understand the design

[ADR 0001](adr/0001-bytecode-vm.md) records why native and WebAssembly builds
share a bytecode VM. [ADR 0002](adr/0002-reactive-state-and-control-api.md)
describes how a renderer can reuse compiled styles across declarative updates
and check equivalence with a fresh compile. [ADR 0003](adr/0003-gl-js-compatible-defaults-and-quality-options.md)
keeps the renderer GL JS-compatible by default and adds measured quality
improvements as opt-in options. [ADR 0004](adr/0004-structural-layer-edits.md)
proposes adding, removing and moving layers and sources through the layer
editor without comparing unchanged layers. The [issue index](issues/README.md) tracks the remaining
design questions and links to the evidence behind them.
