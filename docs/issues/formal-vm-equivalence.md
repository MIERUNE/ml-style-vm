---
type: Issue
title: "VM equivalence and differential testing"
status: draft
---

# VM equivalence and differential testing

The tree evaluator, compiled programs, zoom specializations, batched plans
and archive-restored programs must agree on values and errors. This includes
floating-point edge cases such as NaN, signed zero and infinities.
Full-program proofs and generated comparisons of complete styles remain open.

## Existing checks

| What must hold | Coverage |
| --- | --- |
| Each bytecode path has valid jumps, operands and initialized temporaries | The [structural verifier](../development.md#bytecode-verification-and-testing-features) runs on emission in debug builds, tests and `internal-verify-vm`, and on restoration in every build. |
| Range masks and pruning preserve binary64 comparisons | [Kani proofs](../measurements/numeric-cuts.md) check property bounds, interval composition, clipped zoom ranges, sorted insertion and lookup for up to four cuts. [Boundary tests](../../tests/boundary_soundness.rs) sample complete plans. |
| Packed fields and masks preserve filter decisions | [Kani proofs](../measurements/numeric-cuts.md#vm-and-filter-invariants) cover slot isolation, comparison decoding, ordered mask iteration and fallback. |
| Archive LEB128 scalars and JS numeric helpers preserve edge cases | [Kani proofs](../measurements/numeric-cuts.md#archive-leb128-and-javascript-numeric-operations) cover canonical `u16`/`u32`/`u64` LEB128 round-trips and prefix injectivity, plus `js_round`, `js_min` and `js_max` over all binary64 inputs. |
| Filter constraints keep every matching feature | [Lattice tests](../../src/constraints/mod.rs) and [generated and exhaustive cases](../../tests/constraints_soundness.rs) cover representative values, widening and visit limits. |
| Changing an unreported input leaves results unchanged | [Dependency tests](../../tests/dependency_noninterference.rs) also check that optimization preserves results and does not widen dependencies. |
| Filtered rows agree with the tree | [Mixed outputs](../../tests/filtered_rows.rs) cover color and layout values, dictionary reuse, split/join, optimization and archive restoration. |

See [property tests](../development.md#property-tests) and
[evaluation invariants](../development.md#checking-evaluation-invariants)
for local commands.

## Primitive type predicates

The [compiler checks](../../src/compiler/checks.rs) compare `in` on
`typeof(get("x"))` for all 16 subsets of the four primitive type names.
They also check `==` and `!=` in both operand orders. Each expression runs
against object and dictionary inputs, including missing and null values.
The checks call the IR and bytecode programs directly so a fallback to the
tree evaluator cannot conceal a disagreement. Non-primitive names still
require the tree because arrays and objects share one VM tag.
For each primitive type, singleton membership must use the same number
of bytecode instructions as equality in either operand order.

Run `cargo test --locked --lib -- primitive_type_tests typeof_in_rejects`.

Equivalent programs can still have different execution times. A wider
refactor changed assertion handling and the lowering of ordinary comparisons.
The [first](https://github.com/MIERUNE/ml-style-vm/actions/runs/51126792805)
and [second](https://github.com/MIERUNE/ml-style-vm/actions/runs/51129045270)
benchmarks both measured higher native evaluation times for `object/step`,
`object/global_scale` and `object/global_filter`. The narrower change leaves
those paths alone. To compare the emitted programs, build `0fc4a35` and
`c29c5fb` in separate target directories with `archive`. Pass the nine
expressions in `benches/evaluate.rs::cases` and its three global expressions
to `compile_expression` with the benchmark's property types and state.
The bytes from `to_archive()?.to_bytes()?` matched in all 12 cases (4,606
bytes total). The archive does not capture the native machine code.

## State-dependent numeric paint

[State equivalence tests](../../tests/state_equivalence.rs) generate nested numeric expressions for `line-offset`.
The unoptimized tree supplies the expected result for direct and scanned
evaluation of the original, optimized and archive-restored styles. It checks
numeric bits and runtime errors, then checks the property default on paths
that consume errors. The same scans see state changes, dictionary switches
and zoom stops approached from both directions. Bulk scans must reject plans
requiring per-feature state before emitting any rows.

Run `PROPTEST_CASES=4096 cargo test --locked --features "internal-testing archive" --test state_equivalence`.
The test also runs without archive support. A fixed compiled case covers a
missing state key used both as a branch condition and as a number. Changing
the VM input for an absent state key from null to true in a temporary build
made the generator shrink a failure to this branch pattern.

The generator covers a bounded subset of numeric paint. Its oracle shares
the parser with the VM, so independent Style Spec comparisons still matter.

## Open work

### Bounded verification

Check mask construction in `Ranges::build`, including the 64-cut limit and fallback. The [Kani proofs](../measurements/numeric-cuts.md) check insertion and representative selection separately for up to four cuts. Verify stored zoom ranges and compound pruning against tree semantics. See also [translation validation](perf-hardening-formalization.md#verification).

### Generated styles

[Typed mutations](../measurements/fuzz-seeds.md#typed-mutations) generate and
edit expressions in the tree vs. VM, filter batch, filter and property plan,
and style optimizer checks. [Generated style revisions](../measurements/fuzz-seeds.md#generated-style-revisions)
cover line layers and references, ordered `LayerPlan` results and archive
round-trips against a model. Extending this check to other layer types and
grouped matchers remains open.

### Style Spec JS differences

The [expression replay example](../measurements/expression-replay/README.md)
compares generated or saved JSONL requests, checks boolean properties and
reduces failing inputs for replay. The first 20,000 generated expressions
produced five small HCL differences in debug mode. The
[extended generators](../measurements/expression-differential.md) add
six contexts, typed operator combinations and rejection cases. The
210,000-request run found differences for inherited JS property names,
RGBA array conversion and numeric precision. The [compatibility guide](../compatibility.md#property-names-and-match-labels)
and [regression tests](../../tests/compatibility.rs) record the decisions
for lookups, labels and color arrays. The [remaining 261 reports](../measurements/expression-replay/compatibility.md#precision-recheck)
are near-zero rounding and a one-ULP `libm` `tan` difference. The
[legacy replay](../measurements/legacy-replay/README.md) extends generation
to legacy filters and to stop functions, both loaded in a one-layer style
and converted to expressions. Its 180,000 requests found three ml-style-vm
evaluation differences and a validation gap. `$id` ordering against null,
identity array strings and identity `base`/`colorSpace` validation are
fixed. Identity images with an empty name give no image, and composite
array outputs that Style Spec JS turns into NaN keep the lower stop, as the
converted expression does.

The [style migration replay](../measurements/style-replay/README.md)
crosses legacy filters with line paint functions in 240 single-layer styles.
All 22 changes in evaluated paint came from the same exponential composite
function after migration by Style Spec JS. The reducer can narrow the
evaluation contexts while keeping the style intact.

Decide whether to match V8's `tan`. Extend generation to multi-layer styles
and reduce the style documents themselves when a comparison fails.

## Checks before adoption

- Bytecode verification runs in linear time with zero impact on steady-state
  evaluation throughput and catches synthetic malformed bytecode in unit tests.
- Bounded verification proofs run deterministically in CI (or a scheduled
  workflow if proof runtime exceeds PR budget) with reproducible toolchain pins.
- Differential fuzzing reports zero discrepancies across all execution paths on
  the style corpus plus generated inputs.
