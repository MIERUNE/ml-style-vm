# Performance, hardening, formalization, and infrastructure proposals (`ml-style-vm`)

Status — proposed roadmap (audited against `origin/main` `7c62c6a`; originally drafted at `f2bb844`).
Complements [intl.md](intl.md), [geojson-geometry.md](geojson-geometry.md), [archive-and-dos-hardening.md](archive-and-dos-hardening.md), and [formal-vm-equivalence.md](formal-vm-equivalence.md).

---

## 1. Performance

### 1.1 Compact bytecode representation (`Insn` constant pool)
- **Location**: `src/compiler/bytecode.rs:14-43`.
- **Observation**: `Insn` embeds `f64` directly in variants (`Const`, `Truthy`, `SavedTest`, `ConstLeft`, `ConstRight`, `Test`, `NumberTest`, `Equal`), inflating every instruction to 24+ bytes even for 1–4 byte opcodes.
- **Idea**: Move immediate `f64` literals into a side table (`consts: Vec<f64>`) indexed by `u16` so `Insn` shrinks to 8 bytes (or a compact variable-width stream). Expected gains: better I-cache density on large fused filter batches, smaller `Archive` payloads, and smaller WASM footprint.

### 1.2 Expand VM coverage guided by real-style fallback telemetry

The [fallback census](../measurements/vm-fallback-census.md) led to fixes
for migrated filters and multi-arm matches. Label optimizations landed in
PRs #66 and #80. Measure how often remaining interpreted sites run on actual
features before extending VM support for dynamic colors or raising the
[256-node limit](../../src/compiler/lower.rs) or
[16-slot input limit](../../src/compiler/input.rs). See the
[diagnostics proposals](vm-perf-and-tooling.md) for the distinction between
static plans and runtime fallbacks.

### 1.3 Multi-attribute decision-tree / DAG dispatch for large `FilterPlan` groups
- **Location**: `src/compiler/fused/`, `src/style/batch/grouped.rs`.
- **Observation**: `FilterPlan` dispatches on a single property key when enough filters require distinct literal values of one property. Real OpenMapTiles styles frequently partition layers across 2–3 categorical keys (`class` × `subclass` × `geometry-type` / `brunnel`).
- **Idea**: Lower mutually exclusive multi-key filter groups into a shallow decision tree or bitset-intersection index so each feature performs at most one tag-table lookup per discriminating key.

### 1.4 Continuous-zoom `FilterPlan` without interval cache thrashing

Fused filters specialize direct zoom
steps and evaluate other zoom reads at runtime. Constraints and dispatch
cover the complete interval. The four-entry cache still bounds the number
of step intervals retained. [Scan creation measurements](../measurements/zoom-bind/README.md)
show the difference between grouping by source layer and mixing all filters.

### 1.5 Share `TagTable` key lookup across scans on the same tile

Implemented as optional `TagTable::with_key_index()` for wide dictionaries.
Property, filter and grouped scans can share dictionary positions while
preserving program-local slot assignments. Value encodings remain local.
[The 129-tile census](../measurements/zoom-bind/widths.csv) found 65 of
1,562 dictionaries in the indexed size range.

---

## 2. Hardening and untrusted-input safety

### 2.1 Untrusted archive verification and dedicated fuzzing

The [decoder](../../src/archive/codec.rs) checks counts against remaining
bytes and the 64 MiB allocation budget, and bounds the expansion of shared
values. PR #39 added bytecode verification during restoration. PR #40 fixed
restoration of three-argument `index-of` expressions. CI runs the
[archive fuzzer](../../fuzz/archive.rs) on raw and checksum-repaired inputs.
See [local replay](../development.md#seeds-and-targets) and the
[remaining resource and testing work](archive-and-dos-hardening.md).
Archives still require a trusted source.

### 2.2 Evaluation step budgets and spatial vertex caps
- **Location**: `src/expr/`, `src/geometry/`.
- **Observation**: Memory limits exist (`MAX_JSON_DEPTH`, `MAX_BUILT_STRING`, `MAX_SPLIT_PARTS`, `MAX_BOUND_BYTES`), but CPU time has no explicit bound for adversarial inputs (e.g. deeply nested `case`/`match`/`let`, huge `in` arrays, or multi-thousand-vertex GeoJSON polygons in `within`/`distance`).
- **Idea**: Add optional compile/eval budgets (max spatial polygon vertices, max `in` list size, or optional evaluation fuel) for multi-tenant server/worker hosts.

### 2.3 Stack-safe JSON ingestion entry point
- **Location**: `docs/usage.md:683`.
- **Observation**: Deeply nested `serde_json::Value` trees can overflow the stack during preprocessing or `Drop` before `compile_expression` checks `MAX_JSON_DEPTH`.
- **Idea**: Provide `Style::parse_str(&str)` / `compile_expression_str(&str, ...)` (or a depth-bounded deserializer wrapper) that enforces `MAX_JSON_DEPTH` while parsing JSON text so callers never materialize unbounded `serde_json::Value` trees.

### 2.4 Optional hash-DoS-resistant map seeding
- **Location**: `src/hash.rs:13`, `docs/usage.md:676`.
- **Observation**: `foldhash::fast::FixedState` is deterministic but vulnerable to crafted hash collisions in untrusted style/feature keys.
- **Idea**: Add an opt-in Cargo feature (e.g. `random-hash-seed` on `std`) for untrusted multi-tenant deployments while keeping `FixedState` as the reproducible `no_std` default.

### 2.5 Panic-freedom audit on untrusted inputs
- **Location**: `src/geometry/`, `src/color/`, `src/intl/`, `src/archive/`, `src/compiler/`.
- **Idea**: Audit indexing/slicing and `unwrap()` calls in runtime evaluation and decoding paths; apply `#![deny(clippy::indexing_slicing)]` selectively to parser/decoder/geometry modules and keep panic-freedom verified under fuzzing.

---

## 3. Formalization and mechanical verification

### 3.1 Formal soundness verification of `FilterConstraints` (Abstract Interpretation)
- **Location**: `src/constraints/`.
- **Goal**: Mechanically verify the core soundness theorem for every operator (`all`, `any`, `!`, `case`, `match`, numeric intervals, `has`, `in`, legacy filters):
  $$\forall z, p.\; \mathrm{eval}(e, z, p) = \mathrm{true} \implies \mathrm{constraints}(e).\mathrm{may\_match}(z, p) = \mathrm{true}$$
- **Approach**: Use Kani (bounded model checking for Rust) or exhaustive verification over a minimal representative value domain (`Missing`, `Null`, `Bool`, `NaN`, `-0.0`, `+0.0`, boundary floats, `±Inf`, strings) for each abstract transfer function and lattice join/meet operation (`next_up`/`next_down`, negation, widening).

### 3.2 Translation validation for IR (`Op`) <-> Bytecode VM (`Bytecode`)
- **Location**: `src/compiler/ir.rs`, `src/compiler/bytecode.rs`, `src/compiler/cse.rs`.
- **Observation**: Both IR and bytecode are small (~28 opcodes), loop-free DAGs over `(tag, f64)` slots — an ideal target for SMT-based translation validation.
- **Approach**: Build a test-only SMT exporter (Z3 bit-vector/IEEE-754 float theory or Kani harness) verifying that for generated IR DAGs, `eval_ir(frame) == eval_vm(frame)` bit-for-bit across all inputs (including `NaN`, `-0.0`, tag mismatches, and `Bail` fallbacks) and that CSE / `Ranges` / `InSet` lowering preserve exact semantics.

### 3.3 Stateful model-based testing for caches and incremental compilation
- **Location**: `src/style/incremental.rs`, `src/style/batch/`, `src/scan.rs`.
- [Generated style revisions](../measurements/fuzz-seeds.md#generated-style-revisions) check a retained `StyleCompiler` and `LayerPlan` scans through edits to line layers, changes to state and a return to the original document.
- **Idea**: Model `StyleCompiler`, `FilterPlan` (4-slot zoom cache), `PropertyPlan`, `LayerPlan`, and `ExpressionScan` as state machines driven by randomized operation sequences (edits, zoom sweeps, `GlobalState` overrides, `TagTable` rotations, `image_lookup` / `script_support` changes, archive round-trips) and assert bit-exact equivalence against a fresh non-caching reference evaluation after every step.

### 3.4 Schema-driven single source of truth for spec rules
- **Location**: `reference/v8.json`, `reference/compatibility.json`, `src/style/rules.json`.
- **Idea**: Extend code-generation checks to cross-verify operator signatures, allowed expression contexts (`layout`/`paint`/`filter`/`geojson`/`clusterProperties`), and legacy-function eligibility directly against `v8.json` + `compatibility.json` on every Style Spec refresh PR.

---

## 4. Supporting infrastructure

### 4.1 Live differential fuzzer against `@maplibre/maplibre-gl-style-spec`

Partially implemented. [Expression replay](../measurements/expression-replay/README.md)
uses one Node process per comparison and reduces failing requests. The
[upstream tests](../development.md#upstream-comparisons) also compare generated
filters and existing GL JS styles. Comparing generated styles with JS and
reducing document-level JS differences remain open. Track confirmed discrepancies in
[VM equivalence](formal-vm-equivalence.md). The first confirmed upstream bug
is the [property name and `match` label lookup](../compatibility.md#property-names-and-match-labels).

### 4.2 Structure-aware fuzzing

The two expression inputs now support type-directed mutation and generation
for numbers, booleans, strings and colors in `fuzz/typed.rs`. Both targets
also retain byte and unrestricted JSON edits. [Measurements](../measurements/fuzz-seeds.md#typed-mutations)
compare compiled results and coverage under a fixed CPU budget.
The [style harness comparison](../measurements/fuzz-seeds.md#style-harness-throughput)
also measures the effect of reusing identical evaluations on a fixed corpus.
The [document target](../measurements/fuzz-seeds.md#generated-style-revisions)
generates GeoJSON line styles with one to three parent layers and one to
three references. Other layer types, varying `TagTable` layouts in those
documents and structure-aware archive mutation remain open.

### 4.3 Real-style VM fallback & coverage dashboard

The [paths example](../benchmarks.md#inspect-a-styles-execution-paths)
already counts execution paths for a style. Tracking changes across PRs and
reporting the exact reason each expression missed compilation remain open.

### 4.4 Nightly Miri and mutation testing (`cargo-mutants`)
- **Idea**: Schedule nightly CI jobs running Miri on `no_std`/`std` unit tests (covering `unsafe`, `Arc`, `spin`, `archive`) and `cargo-mutants` scoped to high-risk modules (`src/constraints/`, `src/compiler/`, `src/filter.rs`, `src/archive/`) to expose subtle test gaps.
