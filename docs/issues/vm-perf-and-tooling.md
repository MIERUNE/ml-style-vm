# VM performance diagnostics, dictionary pre-evaluation, and deterministic bench infra

Status — open (updated 2026-12-22 against `origin/main` `6fb1de1`; PR #87 landed greedy `FilterBatch` packing, inline `Zooms`, and cached static `FilterConstraints`).

Optimization work in `ml-style-vm` benefits from better visibility into why
real-world expressions miss the fast paths, higher-leverage batching over MVT
dictionaries, and lower-noise CI performance measurement.

The [real-tile filter profile](../measurements/filter-profile.md) separates
initial plan binding from repeated scans and records actual dispatch and VM
counts. Persistent groups shift the Americana hotspot to poi. The
[POI experiment](../measurements/poi.md) isolates attribute grouping and
interpreted evaluation. A single scan with dictionary equality checks
cleared both targets on two tiles. The [129-tile trial](../measurements/poi-traversal.md)
found smaller gains on native, a Wasm improvement and regressions on
one-key groups. With stable slots and visibility included, the
[two-key prototype](../measurements/poi-traversal.md#integrated-results)
reduced total filter time by 9.2% native and 17.8% Wasm. Check actual
renderer cache misses and temporary memory before changing dispatch.
Liberty still favors investigation of transportation.

## Proposed scope

- **VM fallback and compilation telemetry**: Provide an inspection/diagnostic
  report (behind a CLI tool or feature flag) that summarizes, for any style
  document, which filters and paint/layout expressions compiled to bytecode vs.
  fell back to the tree evaluator—and the exact reason (unsupported operator,
  `TEMPS` limit, `Ranges` > 64 cuts, dynamic lookup, etc.). This directs VM
  coverage work toward the highest-impact real-world patterns.
- **Tile-dictionary pre-evaluation over `TagTable`**: In MVT tiles, thousands of
  features often reference a small dictionary of distinct property values. For
  pure single-key predicates or `match` maps over a `TagTable`, evaluate each
  distinct dictionary entry once per tile into a compact bitset or lookup table
  instead of re-evaluating per feature.
- **Deterministic instruction-count benchmarking in CI**: Wall-clock benchmarks
  on shared CI runners are noisy. Add an instruction-count / cache-simulated
  benchmark lane (e.g., `gungraun` / `iai-callgrind` on Linux) alongside
  `benches/wasm.ts` so small wins and regressions (1–3%) are reliably detected
  per PR.
- **Cross-repo `ml2drender` integration benchmark script**: Provide a
  reproducible script that patches `ml-style-vm` into a local `ml2drender`
  checkout and runs paired WASM benchmarks, closing the feedback loop between
  evaluator changes and end-to-end rendering latency.

## Checks before adoption

- Telemetry adds zero runtime cost when disabled and accurately classifies 100%
  of expressions across the style corpus.
- Dictionary pre-evaluation matches existing `FilterPlan` / `PropertyPlan`
  outputs bit-for-bit across `TagTable` and `Object` inputs, and shows measurable
  gains on dense tiles without regressing sparse or low-cardinality tiles.
- CI benchmark runs are reproducible across repeated invocations with narrow
  variance.

## Leftover measurements and thresholds (added 2026-12-19)

Items raised while profiling `ml2drender` on 2026-12-18 and not followed up.
Constants were noted at `a8d4472` and remain unchanged on `origin/main` (`2eeec0f`).

- **Key limits differ between the memo paths**: `MAX_KEYS` is 16 in
  `style/batch/matcher.rs`, 15 in `style/batch/grouped.rs` and 12 in
  `compiler/fused/plan/many.rs`. Raising the fused plan from 12 to 16 measured
  -3% to -5% on a heavy 197-layer production style whose `transportation`
  source layer reads 13 keys (it gets no memo group at 12). `ml2drender` #49
  carried that change before the move to `Matcher` and was closed; whether the
  12-key path is still reached from `ml2drender` has not been checked.
- **`layers < 8` disables the grouped prefix** (`style/batch/grouped.rs`): filter-only
  plans with 2 to 7 layers skip the same-attribute cache although MVT tags
  repeat heavily. Earlier trials showed memoization losing on small groups, so
  the threshold needs a measurement on both dense tiles and small batches
  before it moves.
- **Small-batch fixed cost on inputs without a `TagTable`**: after `ml2drender`
  delegated visible filter groups to `Matcher` (#56), its "GeoJSON lines,
  neighboring data tiles" cases were reported 5% to 7% slower (0.1 to 0.2 ms).
  Not reproduced yet; the case is noisy. If it holds, grouping setup is paid
  per call with nothing to group.
- **Remaining allocations in `MatcherScan::evaluate_many`**. After #48,
  `grouped_inputs` and `visit_tag_prefix` can process borrowed inputs.
  The fallback collects a `Vec<Feature>` for the unprocessed suffix, which
  can still be the full slice when neither path consumes a prefix.
- **~~`FilterBatch::build` enforces `MAX_OPS` before `factor()` deduplicates
  shared outer tests~~ (implemented)**: Updated `src/compiler/fused.rs` to use
  `MAX_OPS * 8` pre-factor with per-filter `inputs.nodes = 0` (leaving
  `Function::build`'s tight `MAX_OPS = 1024` check intact post-factor) and
  guarded `InputLayout::order_threshold` at `order_strings.len() < 256`
  (`src/compiler/input.rs`). Verified in-tree on Americana `transportation`
  (`batches`/`vm_calls` `1,398 → 594`, `instructions` `22,083 → 11,277`,
  `matches = 2,456`, `bail = 0`); see
  [filter-batch-factor-budget.md](../measurements/filter-batch-factor-budget.md)
  for remaining `Bind` costs (`filter_constraints`, `split`, `factor`) and
  CI corpus checks.
- **Fallback census findings (`ml-style explain`, 2026-12-20)**: Running
  `ml-style explain` across five real styles
  ([vm-fallback-census.md](../measurements/vm-fallback-census.md)) surfaced two
  concrete compiler wins and one diagnostics gap:
  1. **~~`Node::In` on `typeof(get)` (`ml-style migrate` regression)~~ (implemented)**:
     Added `Lowering::typeof_in` (`src/compiler/lower/comparison.rs`,
     `src/compiler/lower.rs`), restoring OSM Bright migrated filters from
     `52 / 92` to **`92 / 92` (100% `Compiled`, `0 Interpreted`)**.
  2. **~~Multi-arm `select_match` duplication~~ (implemented)**:
     Generalized `select_match` (`src/compiler/lower/selection.rs`) to group
     labels per arm whenever any non-constant arm has multiple labels or the
     fallback is non-constant, emitting each arm and fallback once. On
     Americana, all 64 composite `line-width` expressions now compile
     statically (`paint` compiled `651 → 715`, `0` feature-dependent
     non-legacy interpreted expressions across all 343 layers).
  3. **Camera-only / zoom-specialized telemetry in `Expression::explain()`**:
     raw `Interpreted` counts include intentionally uncompiled camera-only
     expressions (`inputs.camera_only()`, `src/compiler/mod.rs:225`) as well as
     composite expressions that actually compile lazily via
     `ZoomPrograms::prepare`.

## Recovered local prototypes

Earlier matcher work landed in [#13](https://github.com/MIERUNE/ml-style-vm/pull/13)
and [#23](https://github.com/MIERUNE/ml-style-vm/pull/23).

- [x] **Dispatch equality filters in one tag scan.** [#48](https://github.com/MIERUNE/ml-style-vm/pull/48)
  (`5b34bf8`) added `Matcher::dispatch_tags` and `grouped_inputs`.
  Tests in `tests/matcher.rs` check scalar agreement when the dictionary
  changes or object properties follow tagged features.
- [ ] **Validate dispatch thresholds.** The [Wasm tile comparison](../measurements/renderer.md#matcher-dispatch-comparison-2026-12-20)
  found no consistent speedup across three workloads. Measure dispatch coverage
  on sparse and dense tiles on native and Wasm before revisiting the 32-feature
  cutoff and native two-key exception.
- [x] **Replay the JavaScript filter oracle.** Merged in PR #41 (`1ebb549`,
  `test/maplibre-corpus`), landing `scripts/filter-results.ts`,
  `tests/compatibility/filter-results.json` and `tests/filter_results.rs` on
  `origin/main`.
- [x] **Recover the integration-style fuzz seeds.** Merged in PR #41 (`1ebb549`,
  `test/maplibre-corpus`), landing `scripts/collect-fuzz-seeds.ts`,
  `fuzz/style-seeds.json` and seed loading in `scripts/fuzz.ts` on
  `origin/main` (see [local replay](../measurements/fuzz-seeds.md)).
