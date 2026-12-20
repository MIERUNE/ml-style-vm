# Performance, hardening, formalization, and infrastructure proposals (`ml-style-vm`)

Status — proposed roadmap (audited against `origin/main` `2eeec0f`; originally drafted at `f2bb844`).
Complements [text-field-vm.md](text-field-vm.md), [conformance-and-soundness.md](conformance-and-soundness.md), [api-improvements.md](api-improvements.md), [intl.md](intl.md), and [geojson-geometry.md](geojson-geometry.md).

---

## 1. Performance

### 1.1 Compact bytecode representation (`Insn` constant pool)
- **Location**: `src/compiler/bytecode.rs:14-43`.
- **Observation**: `Insn` embeds `f64` directly in variants (`Const`, `Truthy`, `SavedTest`, `ConstLeft`, `ConstRight`, `Test`, `NumberTest`, `Equal`), inflating every instruction to 24+ bytes even for 1–4 byte opcodes.
- **Idea**: Move immediate `f64` literals into a side table (`consts: Vec<f64>`) indexed by `u16` so `Insn` shrinks to 8 bytes (or a compact variable-width stream). Expected gains: better I-cache density on large fused filter batches, smaller `Archive` payloads, and smaller WASM footprint.

### 1.2 Expand VM coverage guided by real-style fallback telemetry
- **Location**: `src/compiler/lower.rs:68-73`, `src/compiler/input.rs:8`.
- **Observation**: Expressions exceeding 256 IR nodes, `CAP = 16` input slots, or producing dynamic non-literal colors (`rgb`/`rgba`/dynamic color `interpolate`) fall back to the tree evaluator.
- **Idea**: Measure fallback rates on real styles (Americana, Liberty, Bright, GSI, swisstopo) first (see §4.3), then target the top real-world fallbacks — e.g. dynamic color interpolation in VM, higher/adaptive slot caps for large fused groups, and common `text-field` patterns ([text-field-vm.md](text-field-vm.md)).

### 1.3 Multi-attribute decision-tree / DAG dispatch for large `FilterPlan` groups
- **Location**: `src/compiler/fused/`, `src/style/batch/grouped.rs`.
- **Observation**: `FilterPlan` dispatches on a single property key when enough filters require distinct literal values of one property. Real OpenMapTiles styles frequently partition layers across 2–3 categorical keys (`class` × `subclass` × `geometry-type` / `brunnel`).
- **Idea**: Lower mutually exclusive multi-key filter groups into a shallow decision tree or bitset-intersection index so each feature performs at most one tag-table lookup per discriminating key.

### 1.4 Continuous-zoom `FilterPlan` without interval cache thrashing
- **Location**: `src/style/batch/`, `docs/usage.md:270`.
- **Observation**: `FilterPlan` caches up to 4 zoom intervals, and any continuous zoom read restricts an interval to a single zoom value, causing eviction and recompilation on every frame during continuous zooming.
- **Idea**: Separate continuous-zoom predicates from step-zoom predicates inside a plan, passing zoom as a runtime input slot for continuous predicates while keeping step-specialized intervals cached across frames.

### 1.5 Share `TagTable` key-to-slot bindings across scans on the same tile
- **Location**: `src/style/batch/`, `src/scan.rs`.
- **Observation**: Multiple `FilterScan` / `PropertyScan` instances running on the same MVT source layer rebuild their own key-to-slot mapping against the same `TagTable`.
- **Idea**: Offer an optional per-tile `TagBinding` handle or shared key-index table so filter scans and paint/layout scans on the same layer resolve MVT dictionary slots once per tile.

---

## 2. Hardening and untrusted-input safety

### 2.1 Untrusted archive verification and dedicated fuzzing
- **Location**: `src/archive/mod.rs`, `src/archive/codec.rs`.
- **Observation**: `archive` currently states *"Only load trusted archives"* and relies on CRC32 + a 64 MiB decoding budget. Sharing precompiled style archives across Workers KV / IndexedDB / CDNs increases exposure to malformed bytes.
- **Idea**:
  - ~~Verify structural invariants on `Archive::restore` before returning live objects~~ — Landed in PR #39 (`src/compiler/bytecode/verify.rs`), and the 3-arg `index-of` archive bug was fixed in PR #40 (`38462ac`).
  - Remaining: enforce explicit upper bounds on decoded table/vector counts and add a dedicated `fuzz/archive.rs` libFuzzer target feeding arbitrary (and checksum-repaired) bytes to `Archive::from_bytes` + `restore` + `evaluate`.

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
- **Idea**: Model `StyleCompiler`, `FilterPlan` (4-slot zoom cache), `PropertyPlan`, `LayerPlan`, and `ExpressionScan` as state machines driven by randomized operation sequences (edits, zoom sweeps, `GlobalState` overrides, `TagTable` rotations, `image_lookup` / `script_support` changes, archive round-trips) and assert bit-exact equivalence against a fresh non-caching reference evaluation after every step.

### 3.4 Schema-driven single source of truth for spec rules
- **Location**: `reference/v8.json`, `reference/compatibility.json`, `src/style/rules.json`.
- **Idea**: Extend code-generation checks to cross-verify operator signatures, allowed expression contexts (`layout`/`paint`/`filter`/`geojson`/`clusterProperties`), and legacy-function eligibility directly against `v8.json` + `compatibility.json` on every Style Spec refresh PR.

---

## 4. Supporting infrastructure

### 4.1 Live differential fuzzer against `@maplibre/maplibre-gl-style-spec`
- **Observation**: `fuzz/style.rs` currently compares `ml-style-vm`'s internal paths against its own tree evaluator, while upstream compatibility checks (`tests/compatibility/*.json`) are static snapshots.
- **Idea**: Build a persistent Node.js oracle running `@maplibre/maplibre-gl-style-spec` alongside `ml-style-vm` (native CLI or WASM), driven by a grammar-based generator covering expressions, filters, legacy functions, `validateStyleMin`, and `resolveTokens`. This directly catches spec edge cases (such as `["format", null]`, `vertical-align: ""`, `number-format` validation) automatically.

### 4.2 Structure-aware fuzzing (`arbitrary::Arbitrary`)
- **Location**: `fuzz/expression.rs`, `fuzz/style.rs`.
- **Observation**: Raw byte mutations discard most inputs at `serde_json::from_slice`, starving deep compiler paths (`ColorMatch`, `Ranges`, `InSet`, `CSE`, `prune_by_filter`, `archive`).
- **Idea**: Add structure-aware fuzz targets generating valid typed ASTs, style documents, `TagTable` layouts, and mutated `Archive` payloads via `arbitrary`.

### 4.3 Real-style VM fallback & coverage dashboard
- **Idea**: Add a `ml-style` / bench script mode that aggregates `Expression::explain()` across the real-style corpus (Americana, Liberty, Bright, GSI, swisstopo), reporting `% Constant / Compiled / Interpreted` per layer type and the exact rejection reason (node cap, slot cap, unsupported op), tracked across PRs to prioritize compiler work quantitatively.

### 4.4 Nightly Miri and mutation testing (`cargo-mutants`)
- **Idea**: Schedule nightly CI jobs running Miri on `no_std`/`std` unit tests (covering `unsafe`, `Arc`, `spin`, `archive`) and `cargo-mutants` scoped to high-risk modules (`src/constraints/`, `src/compiler/`, `src/filter.rs`, `src/archive/`) to expose subtle test gaps.

### 4.5 Commit and enforce `docs/issues/` & `docs/measurements/` workflow
- **Idea**: `docs/measurements/{css-names,fuzz-seeds,intl-collator,keyword-lookup,performance-guards,style-edge-cases}.md` are on `origin/main` (`2eeec0f`), while `AGENTS.md`, `docs/issues/`, and `docs/measurements/{let-split-text-field,value-size}.md` remain untracked in the local working tree. Land the remaining files on `main` so links are visible to all contributors, and keep PR checklists aligned with `AGENTS.md` (close resolved issues, record measurement reproduction steps).
