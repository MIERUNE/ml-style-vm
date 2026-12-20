# VM performance diagnostics, dictionary pre-evaluation, and deterministic bench infra

Status — open.

Optimization work in `ml-style-vm` benefits from better visibility into why
real-world expressions miss the fast paths, higher-leverage batching over MVT
dictionaries, and lower-noise CI performance measurement.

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
  per call with nothing to group. See `docs/render/infrastructure-and-extra-perf.md`
  section 3-5.
- **Remaining per-feature `Feature` construction in `Matcher::evaluate_many`**:
  #13 groups repeated tag values first, but the paths that cannot group still
  collect a `Vec<Feature>` for the whole slice.

## Local prototypes to recover (2026-12-19, re-checked 2026-12-20)

The working tree on `perf/matcher-tag-dispatch` starts at `a8d4472`. Re-checked
against `origin/main` (`2eeec0f`). Earlier matcher work landed in
[#13](https://github.com/MIERUNE/ml-style-vm/pull/13) and
[#23](https://github.com/MIERUNE/ml-style-vm/pull/23), and the filter oracle and
fuzz seeds landed in [#41](https://github.com/MIERUNE/ml-style-vm/pull/41).

- [ ] **Dispatch equality filters in one tag scan.** Recover
  `Matcher::dispatch_tags` in `src/style/batch/matcher.rs` and its tests
  (still not on `origin/main` `2eeec0f`).
  It maps dictionary keys to consumers and returns the length of the
  processed prefix. Check the handoff to ordinary lookups when dictionaries
  change mid-slice or an object follows tagged features. Compare per-layer
  feature indices and order with scalar filters. Remeasure sparse and dense
  tiles on native and Wasm before retaining the 32-feature cutoff and
  native two-key exception.
- [x] **Replay the JavaScript filter oracle.** Merged in PR #41 (`1ebb549`,
  `test/maplibre-corpus`), landing `scripts/filter-results.ts`,
  `tests/compatibility/filter-results.json` and `tests/filter_results.rs` on
  `origin/main`.
- [x] **Recover the integration-style fuzz seeds.** Merged in PR #41 (`1ebb549`,
  `test/maplibre-corpus`), landing `scripts/collect-fuzz-seeds.ts`,
  `fuzz/style-seeds.json` and seed loading in `scripts/fuzz.ts` on
  `origin/main` (see [local replay](../measurements/fuzz-seeds.md)).
