# Renderer cooperation findings and extended roadmap (`ml-style-vm`)

Status — proposed (updated against `origin/main` `7c62c6a`; originally drafted from `MIERUNE/ml2drender` PRs #107–#117).
Complements [perf-hardening-formalization.md](perf-hardening-formalization.md), [vm-perf-and-tooling.md](vm-perf-and-tooling.md), and [formal-vm-equivalence.md](formal-vm-equivalence.md).

## Renderer API priorities

The [GL JS call-site audit](gl-js-api.md) complements the ml2drender findings.
Both integrations can use the same evaluation plans while keeping bucket
construction, vertex packing and drawing in the renderer.

| Priority | Experiment | What to verify |
|---|---|---|
| P0 | Write numeric and color outputs directly into caller-owned columns (SoA). | Compare the existing Value path, conversion to typed columns and direct VM writes. Measure allocation and copy costs. |
| P1 | Evaluate composite paint at z and z + 1 in one pass. | Preserve both endpoint values and use the same tile zoom for filtering. |
| P2 | Batch feature-state updates for changed IDs and keys. | Compare against full evaluation and verify that unaffected ranges stay unchanged. |

P1 sizing (2026-12-20, [composite-endpoints.md](../measurements/composite-endpoints.md)):
the z+1 composite paint pass is 28–31% of native property time on Americana
(about 80–105 µs per tile) and zero on the Liberty subset. A one-pass API can
only remove shared per-feature overhead, estimated at about a third of that.
Fold P1 into the P0 column design rather than adding a separate API.

The [P0/P1 prototype](../measurements/composite-endpoints.md#direct-vm-output)
writes caller-owned f32 or f64 columns and skips `Value` construction for
unshared VM numbers and colors that need no cache entry. Against packing
`PropertyScan` rows into f32 columns, paired composite paint on two Americana
tiles took 18.4–19.5% less time on native arm64 and 11.7–12.4% less with
Wasm SIMD and synchronous JS delivery. Every output bit matched. Renderers
that compute opacity or line geometry in f64 can preserve that precision
with borrowed bucket rows.

In a [21-frame Chicago line replay](../measurements/typed-paint-frames/README.md),
f64 columns preserved every paint value and pixel. Direct output reduced
median paired frame sequence time by 0.08–1.06% against streaming rows.
Against columns populated through `Value`, the change ranged from −0.16%
to +0.06%. Keep the prototype behind `internal-testing`. Measure a style
with several data-driven layers and account for copies and worker transfer
before exposing an API.

[Reusing a paint scan across buckets](../measurements/composite-endpoints.md#reusing-a-paint-scan-across-buckets)
reduced native composite paint time by 1.84–2.17% across the two Americana
tiles in either order. Allocation requests fell from 1,351 to 1,068–1,113.
The [worker vertex benchmark](../measurements/worker-vertices.md)
includes sorting, geometry, expansion to vertex ranges and JS delivery.
The [shared decoder](../measurements/worker-pipeline.md) passes packed
geometry offsets to GL JS and reuses scaled coordinates across families
within each tile. The [line and cache experiment](../measurements/worker-cache.md)
passes dictionaries for dynamic lines and clips and releases a cached
row after the final family that needs it.
The renderer still needs to measure the impact on a complete frame.

P2 update (2026-12-21, [state-update.md](../measurements/state-update.md)): literal
`feature-state` VM compilation (PR #57), per-layer `global-state` and `feature-state`
key extraction (PRs #71, #73), `PropertyPlan::dependencies()` (PR #76), and
`GlobalState::changed_keys()` / `LayerGlobalStateKeys::is_empty()` (PR #77) are
merged on `main` and adopted in `ml2drender`. A single hover update costs well
under 1 µs of evaluation, so a separate batched `feature-state` update API remains
deferred unless a workload justifies it.

The [line bucket fixture](../measurements/worker-tiles.md#sparse-feature-state-updates)
checks P2 correctness for sparse writes by ID and key against full VM
evaluation and GL JS. A renderer still needs to measure ID lookup, buffer
updates and transfer costs for its own workload.

### Benchmark contract

Give both engines the same MVT, style, zoom and state. Allow each to choose
its data representation, grouping and evaluation order. Require identical
ordered feature indices per layer and equivalent typed property columns,
including defaults and both composite endpoints. Specify numeric tolerances,
color encoding and precision before timing.

For JS integration, measure through delivery of JS-readable output, including
required decoding, transfers and conversions. Report evaluation on decoded
inputs separately. The [decoded tile prototype](../measurements/renderer.md)
checks selected values before packing. The [vertex benchmark](../measurements/worker-vertices.md)
compares the resulting line and fill buffers byte for byte.

---

## 1. Remaining insights from `ml2drender` integration

*(Resolved on `main`: `RootProperties::from_style` / `Environment` evaluation, `Layer::global_state_keys` / `feature_state_keys` / `GlobalState::changed_keys`, literal `feature-state` VM compilation, `Layer::property_plan`, `PropertyPlan::dependencies`, `FeatureParts` scans, `Value` typed accessors / `cache_eq` / `structural_eq`, `ClusterProperty`, `Style::parse_owned`, and `TileJson::sparse`/`attribution`. `TiledSource::volatile` remains deferred until a renderer requires local cache control.)*

### 1.1 Keep `is-supported-script` and dynamic `GlobalState` on the VM fast path
Dynamic `GlobalState` reads and single unconditional `is-supported-script`
predicates use context inputs in the VM. The predicate accepts literals,
properties, stringified scalar properties and global strings. It can also
select constant numeric or color results. The compiler keeps a program on
the tree if a host call could be skipped, repeated, or followed by a guard
or another operation that could restart evaluation. Each source occurrence
must see the host response in evaluation order.

With `internal-verify-vm`, scalar and paint verification replay the single
observed query when checking the tree. A missing, additional or different
query fails verification. Exercise callback counts, failed guards, skipped
branches, paint samples and archive round trips with
`cargo test --locked --features 'internal-testing internal-verify-vm archive' --lib supported_script`.
- **Remaining**: Folding runtime `GlobalState` overrides into zoom-specialized `PropertyPlan::scan` / `FilterPlan::scan` programs without invalidating the compiled `Layer`, or lazily invoking `supported_script` inside conditional branches if a workload warrants a dedicated opcode.

### 1.2 Zoom-interval specialization for `RootProperties` (`projection`, `sky`, `light`)
- **Context**: Per MapLibre Style Spec, `"projection": { "type": "globe" }` desugars to `["interpolate", ["linear"], ["zoom"], 11, "vertical-perspective", 12, "mercator"]`. Renderers need to know whether a given zoom lies in a constant Mercator regime (`z >= 12`), a constant vertical-perspective regime (`z <= 11`), or the transition band (`11 < z < 12`) to select fast paths and simplify bucket cache keys.
- **Proposal**: Reuse `compiler::zoom` interval analysis on `RootProperties` so hosts can query `projection_intervals(&global_state)` and statically detect pure-Mercator / pure-globe zoom ranges and transition boundaries.

---

## 2. Additional performance proposals

*(Complements `Insn` const pool, multi-key decision trees, continuous-zoom `FilterPlan`, and shared `TagTable` bindings in [perf-hardening-formalization.md §1](perf-hardening-formalization.md).)*

### 2.1 Columnar SWAR / SIMD batch evaluation over MVT tag dictionary IDs
- **Observation**: For MVT layers decoded with a `TagTable`, each feature's categorical property (`class`, `subclass`, `type`) is a small dictionary index (`u32` / `u16`). In `Matcher` / `FilterScan`, evaluating the same equality / `in`-set predicate feature-by-feature still pays per-feature branch and dispatch overhead.
- **Idea**: Provide an optional columnar batch entry point accepting `&[u32]` dictionary IDs (or transposed chunks of 8–16 features) and emitting a `u64` match bitmask via portable SWAR or `fearless_simd` / auto-vectorized comparisons. High-fanout styles (OpenMapTiles, Americana) can filter hundreds of features per tile in tight, branchless loops.

### 2.2 Fused premultiplied color output for paint scans
- **Observation**: Paint scans frequently evaluate pairs such as `(fill-color, fill-opacity)` or `(line-color, line-opacity)` and immediately premultiply into `[f32; 4]` / `[u8; 4]` in the renderer. Even after shrinking `Value` to 24 B (64-bit) / 16 B (`wasm32`) with direct color returns (PRs #64, #69; see [value-size.md](../measurements/value-size.md)), typed sinks could eliminate the remaining `Value` match/unpack step at the boundary.
- **Idea**: Offer a typed output sink (`PropertySink` / `eval_color_f32` / `eval_number_f64`) on `PropertyScan` so bytecode VM results write directly into compact caller-owned `[f32; 4]` or `f64` arrays without materializing `Value` enums on the boundary.

### 2.3 Reusable scratch arena for tree-evaluator fallback
- **Observation**: Expressions that still fall back to the tree evaluator (`format`, `concat`, dynamic arrays/objects, `let`-heavy `text-field`) allocate many short-lived `Value` / `String` / `Vec` temporaries per feature, amplifying `dlmalloc` overhead on `wasm32`.
- **Idea**: Thread a caller-reusable scratch buffer / bump arena through `EvalContext` (cleared between features or tiles) for transient intermediate strings and arrays during tree evaluation.

### 2.4 Incremental `GlobalState` partial re-specialization
- **Observation**: Interactive maps often toggle a single `global-state` key (e.g. `theme`, `highlightedId`, `showLabels`) while dozens of other state keys remain constant.
- **Idea**: Track which compiled plans depend on the modified key(s) (using §1.2 `StateKeySet`) and keep zoom-specialized plans intact for unaffected layers instead of triggering a full style-wide re-bind.

---

## 3. Additional hardening proposals

*(Complements archive verification, eval step budgets, stack-safe JSON parsing, and hash seeding in [perf-hardening-formalization.md §2](perf-hardening-formalization.md).)*

### 3.1 Cross-architecture floating-point determinism (`wasm32` vs `x86_64` vs `aarch64`)
- **Observation**: Transcendental functions (`f64::powf`, `ln`, `exp`, `sin`, `cos`, `atan2`, used in exponential `interpolate`, math operators, and color-space conversions) delegate to host `libm` on native targets and Rust's compiler-builtins / `libm` on `wasm32`. 1-ULP differences at exact stop boundaries or `round` ties can cause subtle cross-platform hash divergence.
- **Idea**: Evaluate an opt-in Cargo feature (e.g. `deterministic-math` backed by pure-Rust `libm`) for hosts requiring bit-identical evaluation across servers (`x86_64`/`aarch64`) and edge WASM runtimes, and document exact ULP tolerances where host `libm` is used.

### 3.2 `wasm32` low-stack resilience testing (~1 MiB call stack)
- **Observation**: Native Linux/macOS tests run with an 8 MiB stack, whereas `wasm32` engines (V8, Cloudflare Workers, Wasmtime) typically cap the linear/shadow call stack near ~1 MiB. Recursive expression compilation, evaluation, and `Drop` of deeply nested ASTs that pass native tests can still trap with `unreachable` / stack overflow on `wasm32`.
- **Idea**: Run worst-case depth tests (`MAX_JSON_DEPTH` nested `all`/`any`/`case`/`let`/`format` expressions and `Drop` paths) directly inside `wasm32-wasip1` (Wasmtime) or Node.js WASM in CI to verify headroom under real WASM stack limits.

### 3.3 Unicode & string boundary hardening (`slice`, `index-of`, `upcase`, `downcase`, `collator`)
- **Observation**: JavaScript style-spec string operators count UTF-16 code units, whereas Rust `&str` is UTF-8. Surrogate pairs (emoji, CJK Extension B+), combining marks, Turkish/Greek case folding (`İ`/`ı`, final sigma `ς`), and empty-needle edge cases are classic sources of panics or spec drift.
- **Idea**: Add dedicated property tests covering arbitrary UTF-8 strings containing astral planes, lone-boundary slices, combining sequences, and locale-sensitive case folding against `@maplibre/maplibre-gl-style-spec` to guarantee panic-freedom and UTF-16 index parity.

### 3.4 Defensive boundaries for `feature-state` and `global-state` overrides
- **Idea**: Define and test explicit contracts for non-finite numeric overrides (`NaN`, `±Inf`), deeply nested JSON values inside state maps, and excessively large state dictionaries passed through `GlobalState` / `Feature::state`, ensuring uniform JS-compatible coercion (`NaN` handling, no panics, bounded memory).

---

## 4. Additional formalization proposals

*(Complements `FilterConstraints` soundness, IR <-> Bytecode SMT validation, and stateful cache model tests in [perf-hardening-formalization.md §3](perf-hardening-formalization.md) and [formal-vm-equivalence.md](formal-vm-equivalence.md).)*

### 4.1 Formal non-interference theorem for `Dependencies` and `StateKeySet`
- **Goal**: Mechanically verify that static dependency analysis never under-reports an input dependency:
  $$\forall e, d.\; d \notin \mathrm{deps}(e) \implies \forall \sigma, v_1, v_2.\; \mathrm{eval}(e, \sigma[d \mapsto v_1]) = \mathrm{eval}(e, \sigma[d \mapsto v_2])$$
  and analogously for §1.2 `StateKeySet` (`k ∉ state_keys(e) ∧ ¬has_dynamic_key(e)` implies invariance under updates to `state[k]`).
- **Why it matters**: Renderers (`ml2drender`) rely directly on `Dependencies` to skip bucket rebuilding and layer re-evaluation across `bearing`, `zoom`, `global-state`, and `feature-state` changes. A single missing bit in `Dependencies` silently corrupts cached renders.
- **Approach**: Property-based non-interference fuzzing (generate arbitrary expressions, perturb every input *not* reported in `deps(e)` / `state_keys(e)`, assert bit-identical output) plus Kani proofs for core combinators (`let`/`var`, `coalesce`, `case`, `match`, `format`).

### 4.2 Formalization of `ProjectionDefinition` transition algebra and `GlobalState` override lattice
- **Targets**:
  - `ProjectionDefinition`: prove that constant projections (`mercator`, `vertical-perspective`) are identity elements under zoom specialization, and that `globe` transitions obey exact endpoint agreement (`t = 0` at `z <= 11`, `t = 1` at `z >= 12`, monotonicity on `[11, 12]`).
  - `GlobalState`: prove type preservation and default-fallback laws under `Style::parse_lenient` + `validate()` + partial overrides (overriding a subset of keys with valid values never introduces undeclared runtime type errors in previously validated expressions).

### 4.3 Totality and panic-freedom proof for `Value` coercions
- **Targets**: `to-number`, `to-string`, `to-color`, `to-boolean`, `typeof`, and `compare`/`==` ordering axioms.
- **Approach**: Verify via Kani / exhaustive boundary suites (`-0.0`, `+0.0`, `NaN`, `±Inf`, subnormals, `i64::MIN/MAX`, `u64::MAX`, whitespace/hex/CSS color edge strings) that coercions are total (never panic), deterministic, and satisfy spec equivalence (`-0.0 == +0.0`, strict weak ordering where required by `Ranges` / `InSet`).

### 4.4 `style::optimize` semantic & dependency monotonicity invariants
- **Goal**: Verify two formal laws for `style::optimize` / `optimize_with_options`:
  1. **Semantic preservation**: `eval(optimize(e), σ) == eval(e, σ)` for all valid environments `σ`.
  2. **Dependency monotonicity**: `deps(optimize(e)) ⊆ deps(e)` (optimization must never *introduce* new dynamic dependencies that break downstream caching).

---

## 5. Supporting infrastructure proposals

*(Complements live GL JS differential fuzzing, structure-aware fuzzing, fallback dashboard, and nightly Miri/mutants in [perf-hardening-formalization.md §4](perf-hardening-formalization.md).)*

### 5.1 Cross-architecture bit-exact oracle in CI (`x86_64` vs `aarch64` vs `wasm32-wasip1`)
- **Idea**: Build a deterministic corpus evaluator CLI that evaluates all real styles (`americana`, `liberty`, `bright`, `gsi`, `swisstopo`) plus generated boundary expressions across synthetic features and outputs a canonical BLAKE3/SHA-256 digest of all results. Run it on `x86_64`, `aarch64`, and `wasm32-wasip1` (via Wasmtime) in CI to catch architecture-specific float, pointer-width (`usize`), or endianness divergences immediately.

### 5.2 Automated `maplibre-style-spec` diff & gap report generator
- **Idea**: Add a script (`scripts/spec-diff.ts` or Rust subcommand) executed whenever `reference/v8.json` is bumped. It diffs the old and new `v8.json` and emits a structured Markdown checklist of:
  - newly added or modified expression operators and signatures,
  - new layout/paint/root properties and enum variants,
  - changed expression support (`property-function`, `data-driven`, `interpolated`) or defaults,
  cross-checked against `ml-style-vm`'s registries so no spec change slips through unnoticed.

### 5.3 Dependency & invalidation precision tracker across the style corpus
- **Idea**: Alongside the VM fallback dashboard ([perf-hardening-formalization.md §4.3](perf-hardening-formalization.md)), report per-style distributions of `Dependencies` flags and `StateKeySet` cardinalities (e.g. % of layers depending on `ZOOM`, `BEARING`, `FEATURE_STATE`, `GLOBAL_STATE`, `IS_SUPPORTED_SCRIPT`). This quantifies how much downstream renderers benefit from finer-grained dependency tracking and catches regressions that accidentally widen dependencies.

### 5.4 Automated WASM footprint, stack-usage, and allocation-count budget gate
- **Idea**: Add a CI check recording:
  - gzipped `wasm32-unknown-unknown` size breakdown by module (`twiggy top` / `wasm-tools`),
  - total allocation count and peak live bytes on representative tile evaluation batches (using a counting global allocator in a small test harness),
  - maximum observed WASM stack depth on worst-case expressions.
  Tracking these alongside wall-clock/instruction benchmarks prevents silent memory regressions for 128 MiB serverless environments.
