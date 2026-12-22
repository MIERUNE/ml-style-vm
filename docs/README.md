# ml-style-vm documentation

Start with the [Rust example](../README.md#example) to evaluate one expression
or [How it works](how-it-works.md) for an illustrated tour of the bytecode VM.

## Use the library or CLI

| Task | Guide |
| --- | --- |
| Load a style and diagnose errors | [JSON text or parsed values](usage.md#choose-a-json-entry-point), [validation](usage.md#validate-a-style-document) and [layer diagnostics](usage.md#diagnose-layer-expressions) |
| Run a filter or expression | [Filter syntax](usage.md#compile-a-filter) and [evaluation at a fixed zoom](usage.md#evaluate-expressions-at-a-fixed-zoom) |
| Evaluate many features | [Choose a plan](usage.md#choose-a-plan), [visit matching layers](usage.md#evaluate-a-group-of-layers) or [retain feature indices](usage.md#retain-matches-by-layer) |
| Prepare tile data | [Source metadata](usage.md#read-source-metadata), [tile coordinates](usage.md#supply-tile-coordinates) and [required properties](usage.md#find-the-feature-properties-a-style-reads) |
| Decide what to reevaluate | [Evaluation inputs](usage.md#inspect-evaluation-inputs), [global state](usage.md#select-updates-by-global-state-key) and [feature state](usage.md#select-updates-by-feature-state-key) |
| Update a style | [Apply layer edits](usage.md#apply-a-batch-of-layer-edits) or [compile successive revisions](usage.md#compile-successive-revisions) |
| Reuse compiled styles between runs | [Archive a style and handle cache invalidation](usage.md#cache-compiled-styles-and-expressions) |
| Inspect, lint, migrate or optimize JSON | [Style tools and the `ml-style` CLI](style-tools.md) |
| Check behavior across implementations | [MapLibre compatibility](compatibility.md) and [evaluation limits](usage.md#compatibility-and-limits) |
| Configure a build | [Locale support](usage.md#locale-sensitive-comparisons) and [`no_std` with `alloc`](usage.md#using-no_std-with-alloc) |

## Work on the evaluator

- [Development](development.md) covers local tests, generated data and CI.
  For differences between engines, start with [upstream comparisons](development.md#upstream-comparisons).
  For differences between Rust evaluation paths, see [fuzzing](development.md#fuzzing).
- To investigate performance, [inspect execution paths](benchmarks.md#inspect-a-styles-execution-paths),
  [run benchmarks](benchmarks.md) or [interpret PR results](benchmarks.md#pull-request-comparisons).
  The [measurement index](measurements/README.md) lists experiments and reproduction steps.
- [Releasing](releasing.md) covers the first publication and subsequent releases.

## Understand the design

| Architecture decision record | Status | Scope |
| --- | --- | --- |
| [0001 · Bytecode VM](adr/0001-bytecode-vm.md) | Accepted | Native and WebAssembly builds share an evaluator. |
| [0002 · Declarative map updates](adr/0002-reactive-state-and-control-api.md) | Proposed | Incremental updates should agree with a fresh compile. |
| [0003 · Rendering quality](adr/0003-gl-js-compatible-defaults-and-quality-options.md) | Accepted | ml2drender follows GL JS defaults and offers opt-in quality settings. |
| [0004 · Structural edits](adr/0004-structural-layer-edits.md) | Proposed | Use incremental moves and simple state defaults. Define the proposed operations for layer and source membership. |

The [issue index](issues/README.md) tracks open questions and the evidence
behind them. For structural changes today, use a retained
[`StyleCompiler`](usage.md#compile-successive-revisions).
