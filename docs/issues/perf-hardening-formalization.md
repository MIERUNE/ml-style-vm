# Performance, hardening, formalization, and infrastructure proposals (`ml-style-vm`)

Status — proposed roadmap (audited against `origin/main` `7c62c6a`; originally drafted at `f2bb844`).
Complements [intl.md](intl.md), [geojson-geometry.md](geojson-geometry.md), [archive-and-dos-hardening.md](archive-and-dos-hardening.md), and [formal-vm-equivalence.md](formal-vm-equivalence.md).

---

## 1. Performance

### 1.1 Compact bytecode representation (`Insn` constant pool) & fused leaf mask instructions — implemented on `perf/vm-compact-fused-dispatch`
- **Location**: `src/compiler/bytecode.rs`, `src/compiler/bytecode/verify.rs`, `src/expr/mod.rs`.
- **Change**:
  - Moved immediate `f64` literals, `InSet` `u64` bitmasks, and fused `u32` filter masks into deduplicated `TapeData` side tables (`consts`, `sets`, `masks`, indexed by `u16`, preserving `to_bits()` identity), and packed `(slot, CmpOp)` / `(even_index / 2, tag)` into a single `u8`. Enforced `assert!(core::mem::size_of::<Insn>() == 8)` at compile time.
  - Added fused 8-byte leaf mask instructions (`TestAccept`, `NumberAccept`, `NumCmpAccept`, `EqualAccept`, `InSetAccept`) emitted via recursive `Emitter::mask_cond` unwrapping `all`'s trailing `If(leaf, 1.0, 0.0)`, with `#[cfg_attr(target_arch = "wasm32", inline(never))]` on `Emitter::{intern_const, intern_set, intern_mask, emit}`.
  - Outlined `Expr::try_each_child` via `&mut dyn FnMut(&Expr) -> Option<()>` (`try_each_child_dyn`, using plain `for` loops) and `Group::compile` via `&dyn Fn(usize) -> bool` to eliminate monomorphization bloat in Wasm.
- **Measurement vs `origin/main` `926698d` (2026-12-22, macOS arm64, Rust 1.100.1, Node v26.13.0 `--no-liftoff --no-wasm-lazy-compilation`, 20 pairs, 0 A/A warnings)**:
  - `native` `names/filter/*`: **−28.3% to −36.9% faster** (`return`: `59.42 → 37.59 µs`, `warm`: `57.23 → 37.33 µs`, `switch`: `70.27 → 46.14 µs`, `cold`: `80.74 → 56.07 µs`, `p ≤ 0.0085`)
  - Wasm `-simd128` `names/filter/*`: **−11.3% to −17.5% faster** (`warm`: `62.27 → 51.23 µs`, `p = 0.00088`)
  - Wasm `+simd128` `names/filter/*`: **−8.6% to −23.2% median** across all 7 phases (`warm`: 15/20 wins, `back`: 17/20 wins)
  - Final `tiles.wasm` sizes (`ML_STYLE_BENCH_SAMPLE=1`, `gzip -n -4`) after Wasm codegen trimming:
    - `-simd128`: raw `1,671,219 → 1,649,771 B` (**−21,448 B / −1.28%**), gzip `588,987 → 585,961 B` (**−3,026 B / −0.51%**)
    - `+simd128`: raw `1,657,975 → 1,634,683 B` (**−23,292 B / −1.40%**), gzip `583,957 → 581,518 B` (**−2,439 B / −0.42%**)

### 1.2 Expand VM coverage guided by real-style fallback telemetry

The [fallback census](../measurements/vm-fallback-census.md) led to fixes
for migrated filters and multi-arm matches. Label optimizations landed in
PRs #66 and #80. Measure how often remaining interpreted sites run on actual
features before extending VM support for dynamic colors or raising the
[256-node limit](../../src/compiler/lower.rs) or
[16-slot input limit](../../src/compiler/input.rs). See the
[diagnostics proposals](vm-perf-and-tooling.md) for the distinction between
static plans and runtime fallbacks.

### 1.3 Multi-attribute decision-tree / DAG dispatch for large `FilterPlan` groups — depth-2 prototype on `perf/vm-compact-fused-dispatch`
- **Location**: `src/compiler/fused/plan.rs`.
- **Change**: Factored `dispatch_subset` out of `dispatch` and added an optional second dispatch level `Group::sub: Option<Box<(String, HashMap<EqualityKey, Group>)>>` for top-level groups with `indices.len() >= 16` when a second key (`sub_key != key`) saves at least 2 predicates (using `vec![false; filters.len()]` to avoid `BTreeSet<usize>` monomorphization). Covered by `tests/matcher.rs::depth_two_dispatch_matches_scalar_evaluation`.
- **Next step**: Benchmark on real OpenMapTiles tiles (`transportation`, `poi`) and trim gzip Wasm delta.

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

### 2.3 Stack-safe JSON ingestion entry point — implemented
- **Location**: `src/compile.rs`, `src/filter.rs`, `src/style/mod.rs`, `tests/limits.rs`.
- **Change**: Added `Style::parse_str`, `Style::parse_lenient_str`, `Style::parse_lenient_with_editor_str`, `compile_expression_str`, `compile_property_expression_str`, `compile_filter_str`, and `compile_filter_expression_str`. Each runs an iterative O(1)-stack JSON nesting pre-scan enforcing `MAX_JSON_TEXT_DEPTH = 127` (matching `serde_json`'s default recursion bound and respecting UTF-8 string escapes) before calling `serde_json::from_str`, preventing deserialization and `Drop` stack overflows on untrusted JSON text (tested on a 256 KiB stack with 100,000-level adversarial inputs).

### 2.4 Optional hash-DoS-resistant map seeding
- **Location**: `src/hash.rs:13`, `docs/usage.md:676`.
- **Observation**: `foldhash::fast::FixedState` is deterministic but vulnerable to crafted hash collisions in untrusted style/feature keys.
- **Idea**: Add an opt-in Cargo feature (e.g. `random-hash-seed` on `std`) for untrusted multi-tenant deployments while keeping `FixedState` as the reproducible `no_std` default.

### 2.5 Panic-freedom audit on untrusted inputs
- **Location**: `src/geometry/`, `src/color/`, `src/intl/`, `src/archive/`, `src/compiler/`.
- **Idea**: Audit indexing/slicing and `unwrap()` calls in runtime evaluation and decoding paths; apply `#![deny(clippy::indexing_slicing)]` selectively to parser/decoder/geometry modules and keep panic-freedom verified under fuzzing.

---

## 3. Formalization and mechanical verification

### 3.1 Formal soundness verification of `FilterConstraints` (Abstract Interpretation) — exhaustive & property-based suite implemented
- **Location**: `src/constraints/mod.rs` (`tests`), `src/constraints/property.rs`, `tests/constraints_soundness.rs`.
- **Change**:
  - Added unit-level abstract-domain lattice axiom tests (`zooms_meet_and_join_are_sound_including_widening`, `bounds_meet_join_and_narrow_are_sound`, `filter_constraints_meet_and_join_preserve_all_matching_states`) verifying meet, join, `narrow`, and `MAX_RANGES` / `MAX_VALUES` widening soundness over the full representative domain (`Missing`, `Null`, `Bool`, `NaN`, `-0.0`, `+0.0`, subnormals, `next_up`/`next_down`, `±f64::MAX`, `±Inf`, strings, arrays, objects).
  - Added exhaustive and property-based soundness tests (`tests/constraints_soundness.rs`) verifying $\forall z \in \text{domain}, p.\; \mathrm{eval}(e, z, p) = \mathrm{true} \implies \mathrm{constraints}(e).\mathrm{may\_match}(z, p)$ (plus `zoom_ranges`, `property_allows`, `property_values`, `property_number_range`, structural invariants, `MAX_VISITS` DAG budget exhaustion, widening limits, and `Style::filtered_property_keys` preservation) across modern expressions, legacy filters (`$id`, `$type`, `filter-in-large`), `global-state`, `case`, `match`, `step`, `let`/`var`, and single-/multi-argument assertions.
  - Remaining optional extension: Kani bounded model checking harnesses if a Kani CI job is added later.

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
