---
type: Issue
title: "Compiler and testing roadmap"
status: draft
---

# Compiler and testing roadmap

The table links each open question to the work already in place. The [renderer roadmap](https://github.com/MIERUNE/ml-style-vm/blob/833b0280710a728a5d7ed1e4e47be3052ca1dd3f/docs/render/integration/renderer-cooperation-and-roadmap.md) covers how these changes affect a host application.

| Area | Next question | Current evidence |
| --- | --- | --- |
| [Filter performance](#filter-performance) | Which optimizations reduce work on real tiles? | [Tile replay](../measurements/tile-replay.md) and [VM diagnostics](../measurements/vm-profile/README.md) |
| [Resource limits](archive-and-dos-hardening.md) | How much CPU and memory can one input consume? | [Evaluation limits](../usage.md#expression-evaluation-limits) and [archive limits](../measurements/archive-dag-dos.md) |
| [Verification](#verification) | Which transformations and cache decisions still need independent checks? | [Property tests](../development.md#property-tests) and [evaluation invariants](../development.md#checking-evaluation-invariants) |
| [Test infrastructure](#test-infrastructure) | Which gaps should be checked on each revision? | [Fuzz coverage](../measurements/fuzz-seeds.md) and [seeded mutations](../measurements/mutation-check.md) |

## Filter performance

### Open questions

- **VM coverage.** Count executions of remaining interpreted sites on
  feature data before adding dynamic color support or raising the
  [256-node limit](../../src/compiler/lower.rs) or [16-slot input limit](../../src/compiler/input.rs).
  The [diagnostics notes](vm-perf-and-tooling.md) distinguish initial
  compilation, preparation at a zoom and runtime fallback.
- **Dispatch.** Measure how often a second property narrows a large
  `FilterPlan` group on OpenMapTiles `transportation` and `poi` tiles.
  Compare binding cost, warm scans and Wasm size with the second level
  disabled. The [combined replay](../measurements/tile-replay.md#compact-bytecode-and-filter-dispatch)
  includes several other optimizations.
- **Reuse.** Check for eviction when a traversal crosses more than four
  step intervals. Measure the cost of indexing wide dictionaries across
  scans. In the [129-tile census](../measurements/zoom-bind/README.md),
  65 of 1,562 dictionaries were in the indexed size range.

### Implemented

- [Compact bytecode](../../src/compiler/bytecode.rs) uses eight-byte
  instructions. `TapeData` stores constants, membership sets and filter
  masks in deduplicated tables with `u16` indices. Constant identity uses
  `to_bits()`. Fused instructions combine a leaf test with setting its
  result mask. The compiler also outlines expression traversal and group
  compilation to reduce Wasm code size.
- [Filter planning](../../src/compiler/fused/plan.rs) can dispatch a group
  of at least 16 filters on a second key if it avoids at least two more
  predicates in the worst case. The [scalar comparison](../../tests/matcher.rs)
  covers this path. The experimental [shared two-key scan](../measurements/vm-profile/README.md#two-key-scan-and-renderer)
  targets a different workload.
- [Zoom specialization](../usage.md#evaluate-multiple-filters-at-a-known-zoom)
  selects direct zoom steps and evaluates other zoom reads at runtime.
  The plan caches up to four intervals. `TagTable::with_key_index()` lets
  scans share key positions while keeping program slots and value encodings local.

## Verification

[VM equivalence](formal-vm-equivalence.md) tracks the structural verifier,
[numeric and filter proofs](../measurements/numeric-cuts.md) and comparisons with Style Spec JS. The
[constraint tests](../../tests/constraints_soundness.rs) check that pruning
keeps every matching input across representative values, widening limits
and exhausted visit budgets. The following questions remain open.

- **Translation validation.** Compare [IR](../../src/compiler/ir.rs) and
  [bytecode](../../src/compiler/bytecode.rs) results for generated programs
  with a bounded model checker or SMT solver. Include signed zero, NaN,
  tag mismatches and fallback, and check common subexpression elimination,
  range splitting and membership tests.
- **Stateful testing.** [Generated revisions](../measurements/fuzz-seeds.md#generated-style-revisions)
  already exercise line layers and references through a retained compiler.
  Combine edits, zoom sweeps, state overrides, dictionary changes, image
  and script callbacks and archive round trips. Compare each step with
  fresh evaluation, including the [last valid revision after rejection](../adr/0002-reactive-state-and-control-api.md).
- **Specification checks.** Extend the [Style Spec refresh](../development.md#updating-the-style-spec)
  to check operator signatures, valid expression contexts and legacy
  function eligibility against [v8](../../reference/v8.json) and the
  [compatibility rules](../../reference/compatibility.json).

## Test infrastructure

- **Differential tests.** [Expression replay](../measurements/expression-replay/README.md)
  reduces individual failures. The [upstream checks](../development.md#upstream-comparisons)
  compare generated filters and existing GL JS styles. Extend generation
  and failure reduction to complete styles compared with JS.
- **Structure-aware fuzzing.** The [typed mutator](../measurements/fuzz-seeds.md#typed-mutations)
  handles numbers, booleans, strings and colors. The document target
  generates GeoJSON line layers with references. Cover other layer types,
  varying tag dictionaries and structured archive mutations.
- **Coverage across revisions.** Track changes in prepared backends and
  [fallback reasons](../benchmarks.md#inspect-a-styles-execution-paths)
  across PRs. Record missed optimizations within compiled programs separately.
- **Scheduled checks.** Evaluate `cargo-mutants` on the compiler, constraints,
  filters and archive code alongside the [seeded mutation results](../measurements/mutation-check.md).
  See [resource and concurrency checks](archive-and-dos-hardening.md) for Miri.
