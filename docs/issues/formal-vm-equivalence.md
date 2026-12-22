# Formal verification and differential testing of VM equivalence

Status — partially addressed by the [structural verifier](https://github.com/MIERUNE/ml-style-vm/pull/39) and differential tests.

The structural verifier now checks compiled functions in debug builds, unit
tests and `internal-verify-vm`, and restored functions in every build. It also
checks that every path to a temporary read initializes the slot first.
It checks cached field metadata, ordered match labels and single-input range
probes before use. Run
`cargo test --lib --features archive -- compiler::bytecode expr::tests::restored_match`
on `main` to cover emission and archive restoration. Bounded
proofs, broader differential generation and counterexample reduction remain open.

`ml-style-vm` maintains multiple execution and optimization paths that must agree
on values, error conditions, and edge-case IEEE 754 semantics (`NaN`, `-0.0`,
`±∞`):

- the reference tree evaluator (`src/expr/`),
- IR lowering, CSE, range splitting (`Ranges::build`), and the bytecode VM
  (`src/compiler/`),
- zoom-interval specialization and pruning (`src/compiler/zoom.rs`,
  `src/constraints/`),
- batched plans and grouped filter matchers (`FilterPlan`, `PropertyPlan`,
  `LayerPlan`, `FilterBatch`, `src/style/batch/matcher/`), and
- source-level optimization (`style::optimize`) and `Archive` round-tripping.

Existing tests (`tests/randomized_equivalence.rs`, `tests/optimizer_properties.rs`,
`tests/pruning_safety.rs`) cover fixed templates and `global-state` overrides,
but do not formally verify bytecode structural invariants or exhaustively explore
float boundary conditions and arbitrary operator combinations.

## Primitive type predicates

The [compiler checks](../../src/compiler/checks.rs) compare `in` on
`typeof(get("x"))` for all 16 subsets of the four primitive type names.
They also check `==` and `!=` in both operand orders. Each expression runs
against object and dictionary inputs, including missing and null values.
The checks call the IR and bytecode programs directly so a fallback to the
tree evaluator cannot conceal a disagreement. Non-primitive names still
require the tree because arrays and objects share one VM tag.

Run `cargo test --locked --lib -- primitive_type_tests typeof_in_rejects`.

## State-dependent numeric paint

`tests/state_equivalence.rs` generates nested numeric expressions for line-offset.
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

## Proposed scope

- ~~**Bytecode structural verifier**~~ (done in PR #39, `src/compiler/bytecode/verify.rs`):
  Checks jump targets (`Pc`), DAG termination, frame/temp/range/lookup bounds,
  cached field metadata, and ordered match labels in debug builds, tests, and
  `Archive::restore()`.
- **Single-threshold SMT model** (implemented in `scripts/numeric-cuts.smt2`):
  Z3 checks the binary64 comparison cuts for range masks and pruning.
  CI rejects counterexamples, timeouts and unknown results. This verifies
  a model of the rules. Rust implementation coverage comes from
  `tests/boundary_soundness.rs`. Full program verification remains open.
- **Bounded model checking / SMT verification (`Kani` or Z3)**: Formally verify
  the implementation of float boundary handling in `Ranges::build` (`next_up`/`next_down` interval
  cuts, `NaN`, `-0.0`), `compare`/`same`, and zoom-interval pruning rules
  (`constraints`) against the tree evaluator's semantics. Lattice axioms and
  exhaustive/proptest soundness over the representative IEEE 754 + property value
  domain for `FilterConstraints` are now covered in `src/constraints/mod.rs` and
  `tests/constraints_soundness.rs`; Kani / full-program SMT proofs remain open.
- **Mixed-output differential tests** (implemented in `tests/filtered_rows.rs`):
  Cover filtered color and layout rows, dictionary reuse, string split/join,
  optimizer rewrites and archive restoration. See [development](../development.md#checking-evaluation-invariants).
- **Grammar-based differential fuzzing** (partially addressed).
  [Typed mutations](../measurements/fuzz-seeds.md#typed-mutations) generate and
  edit expressions in the tree vs. VM, filter batch, filter and property plan,
  and style optimizer checks. [Generated style revisions](../measurements/fuzz-seeds.md#generated-style-revisions)
  cover line layers and references, ordered `LayerPlan` results and archive
  round-trips against a model. Extending this check to other layer types and
  grouped matchers remains open.
- **Automated Style Spec JS differential testing** (partially addressed).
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
  converted expression does. Whether to match V8's `tan` and testing full
  styles remain open.

## Checks before adoption

- Bytecode verification runs in linear time with zero impact on steady-state
  evaluation throughput and catches synthetic malformed bytecode in unit tests.
- Bounded verification proofs run deterministically in CI (or a scheduled
  workflow if proof runtime exceeds PR budget) with reproducible toolchain pins.
- Differential fuzzing reports zero discrepancies across all execution paths on
  the style corpus plus generated inputs.
