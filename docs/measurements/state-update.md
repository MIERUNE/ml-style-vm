---
type: Measurement
title: "Feature-state paint evaluation cost, 2026-12-20"
status: stable
---

# Feature-state paint evaluation cost, 2026-12-20

The first table measures `de3cd8d`, before #57 added compilation of literal
`feature-state` reads. See the [prototype results](#cost-after-the-patch)
for the same workload with compilation enabled. For current integrations,
see [selecting updates by feature state key](../usage.md#select-updates-by-feature-state-key)
and the [state equivalence tests](../../tests/state_equivalence.rs).

The native run used macOS arm64, Rust 1.100 release, [decoded Americana snapshot tiles](https://github.com/MIERUNE/ml-style-vm/blob/833b0280710a728a5d7ed1e4e47be3052ca1dd3f/docs/render/integration/renderer.md#reproduction) and one synthetic overlay line layer with three paint properties.

| Variant | Paint expressions | Execution path |
|---|---|---|
| feature-state | `line-color`, `line-opacity`, `line-width` each branch on `["boolean", ["feature-state", "hover"], false]`; the off branch of `line-color` is a `match` on `class`; `line-width` is an exponential zoom curve with state-dependent stops | all three Interpreted |
| global-state | same expressions with `["global-state", "hover"]`, state `hover: false` | all three Compiled |
| none | only the off branches | `line-color` Compiled, `line-opacity` constant, `line-width` camera-only |

All three produce identical outputs for every feature when hover is off
(checked before timing). Times are ns per feature for one `PropertyScan`
evaluating the three properties, median of 36 rounds after 5 warmup rounds,
alternating variant order. Ratios are medians of per-round ratios.

| Tile, source layer | Features | fs hover on | fs hover off | global-state | none | fs off / none | Scan creation |
|---|---:|---:|---:|---:|---:|---:|---:|
| 14/14554/6452 `transportation`, run 1 | 410 | 174.2 | 244.2 | 19.7 | 29.2 | 8.30 | 162.4 ns |
| 14/14554/6452 `transportation`, run 2 | 410 | 175.3 | 242.4 | 19.5 | 28.7 | 8.38 | 160.6 ns |
| 14/14554/6452 `transportation`, run 3 | 410 | 190.8 | 270.9 | 21.3 | 31.9 | 8.50 | 181.0 ns |
| 14/8803/5377 `building` | 87 | 203.3 | 260.7 | 19.2 | 27.0 | 9.60 | 176.3 ns |

## Reading

- On `de3cd8d`, feature-state paint cost about 8–10× as much per feature
  as the "none" variant, about 80 ns per stateful property. Even the hover-on
  case, which skips the `match`, took about 6× as long as "none".
- A hover update touches one or a few features. At ~0.25 µs per feature and
  ~0.17 µs per scan, the evaluation cost of a single update is negligible.
  A batch update API would not change this.
- The cost that scales is initial population. GL JS and `ml2drender` evaluate
  state-dependent paint for **every** feature when a bucket is built, so an
  overlay layer on this revision paid the interpreter cost on each tile
  load and on bulk `setFeatureState` calls (for example, styling thousands
  of features from application data). Compiling `feature-state` reads
  reduced that cost.

## Reproduction

From the repository root, set `TILES` to the absolute path of the decoded
tiles. The benchmark driver and the state-key prototype were removed in
`60afd13`. Retrieve both from `b7b69e2` and use a disposable copy of the
baseline for both runs.

```sh
set -e
work=$(mktemp -d)
git archive de3cd8d | tar -xf - -C "$work"
git show b7b69e2:docs/measurements/state-update.rs > "$work/examples/p2state.rs"
git show b7b69e2:docs/measurements/state-keys.patch > "$work/state-keys.patch"
(
  cd "$work"
  export CARGO_TARGET_DIR="$work/target"
  cargo run --locked --release --example p2state -- "$TILES/14-14554-6452.mvt" transportation
  cargo run --locked --release --example p2state -- "$TILES/14-8803-5377.mvt" building
)
```

The example prints each property's `ExecutionPath` to stderr, asserts equal
outputs across variants, then prints the table row. Timing covers scan
evaluation only; MVT decoding and plan construction are outside.
Single machine, single process per row. See [Wasm timing](#wasm-timing) for Wasm.

## Compiling literal feature-state reads (prototype)

[feature-state-compile.patch](feature-state-compile.patch) (about 20 lines on
`de3cd8d`) adds `ContextInput::State { key }` next to `ContextInput::Global`.
`lower::get` maps `["feature-state", <literal string>]` to it, and
`fill_context` encodes `ctx.feature_state[key]` (or null) per evaluation.
Computed keys stay interpreted. A context input already disables
`supports_batch`, the single-property result cache and tile dictionary
binding, as for `["id"]`, so no cache can return a result for another
feature's state. `PropertyScan` memos and row reuse already exclude
`FEATURE_STATE` dependencies.

### Correctness checks

- Full test suite with `--features internal-verify-vm,internal-testing`
  passes. That feature compares every compiled result with the tree evaluator.
- [feature-state-diff.rs](feature-state-diff.rs) evaluates 14 expression
  shapes (assertions, coercions, equality with literals and properties,
  `match` on `to-string`, zoom curves, mixed state/property arithmetic,
  colors) over 13 state values (null, booleans, 0, −0, numbers, numeric and
  plain strings, array, object), absent keys and no state object, three
  features and three zooms: 14,112 evaluations, no mismatch. Before the patch
  all 14 shapes were interpreted; after it 12 compile (`coalesce` and
  `to-color` stay interpreted, as they do for properties).
- Sabotage check: making the state fill always return null makes the same
  run panic in `src/compiler/mod.rs`, so the comparison is live.

### Cost after the patch

Same benchmark and tiles as above, all three stateful properties now Compiled.

| Tile, source layer | fs hover on | fs hover off | global-state | none | Scan creation |
|---|---:|---:|---:|---:|---:|
| 14/14554/6452 `transportation`, run 1 | 118.0 | 121.0 | 19.2 | 27.9 | 109.9 ns |
| 14/14554/6452 `transportation`, run 2 | 113.8 | 118.6 | 18.2 | 26.7 | 103.8 ns |
| 14/14554/6452 `transportation`, run 3 | 113.9 | 118.0 | 18.4 | 26.9 | 103.1 ns |
| 14/8803/5377 `building` | 112.7 | 97.9 | 16.7 | 23.1 | 102.2 ns |

- Stateful paint drops from about 245 to 118 ns per feature (about 2.0×) on
  `transportation`, and from 261 to 98 ns (hover off) on `building`.
- It remains about 4.3× "none". The comparison is not like for like: in
  "none" and "global-state" the opacity and width are evaluated once per scan
  (camera memo) and the color hits the per-dictionary tag memo, while every
  stateful property must run per feature. See the
  [follow-up profile](#where-the-remaining-time-goes) for the cost of running
  those programs and looking up state.

Continue in the same shell after the [baseline run](#reproduction). The
original prototype included the state-key methods alongside the compile
patch. Only the compile patch went into #57.

```sh
probe="$PWD/docs/measurements"
cp "$probe/feature-state-diff.rs" "$work/examples/"
(
  cd "$work"
  export CARGO_TARGET_DIR="$work/target"
  git apply state-keys.patch "$probe/feature-state-compile.patch"
  cargo test --locked --release --features internal-verify-vm,internal-testing
  cargo run --locked --release --features internal-verify-vm --example feature-state-diff
  cargo run --locked --release --example p2state -- "$TILES/14-14554-6452.mvt" transportation
  cargo run --locked --release --example p2state -- "$TILES/14-8803-5377.mvt" building
)
```

### Archive and size

- The patch now also adds `compiled_feature_state_reads_survive_archive_restore`
  to `tests/archive.rs`: a restored document still reports `Compiled` and
  matches the original for empty, set and mistyped state.
  `cargo test --release --features archive,internal-verify-vm --test archive`
  passes (9 tests). `src/compiler/input.rs` is in the archive schema
  fingerprint, so the new `ContextInput::State` variant changes it.
  The [PR branch](#pr-branch-on-e81c855-ci-script) bumped `ARCHIVE_VERSION` accordingly.
- `styles.wasm` built with `buildBenchmark('styles', mode)`, Rust 1.100,
  `RUSTFLAGS=--remap-path-prefix=$PWD=/bench`, gzip level 4 via Node zlib
  (CI uses `gzip -n -4`; expect small differences):

  | Mode | Base raw | Prototype raw | Base gzip | Prototype gzip | Gzip delta |
  |---|---:|---:|---:|---:|---:|
  | +simd128 | 1,704,886 | 1,703,317 | 600,902 | 599,876 | −1,026 |
  | −simd128 | 1,724,229 | 1,722,627 | 605,905 | 604,909 | −996 |

  The prototype build includes the unused state-key methods.

### PR branch on `e81c855` (CI script)

#57 (`perf/compile-feature-state`, measured before rebasing onto #53) is the compile patch alone, plus
the archive test and `ARCHIVE_VERSION` 14 → 15. Run twice with the CI
comparison, `node scripts/bench.ts <base worktree>` from the head worktree
(20 pairs each):

| Release benchmark | Base gzip −4 | Head gzip −4 | Delta |
|---|---:|---:|---:|
| `styles.wasm` −simd128 | 607,666 | 603,187 | −4,479 |
| `styles.wasm` +simd128 | 602,455 | 597,772 | −4,683 |

Raw size drops by about 1,835 B. The decrease is incidental, not a saving
from the patch: [wasm-fn-sizes.mjs](wasm-fn-sizes.mjs) on the +simd128 build
shows LTO now inlining `LayerCompiler::compile` into `Style::parse_lenient`
(−13,555 / +11,629 B) and splitting `parse_css_color` out of `Color::parse`,
with the rest reshuffled drop glue. Expect it to move with unrelated changes.

Timing flags did not reproduce between the two runs. Run 1: no native
change; Wasm `object/reuse` +16% / +9% and `object/feature_curve` +11.5%.
Run 2: no Wasm change; native `shared/curve` +11.5%, `shared/step` −5.2%,
`object/road_width` −5.4%. None of these cases reads state, so treat them
as code layout noise. CI may still flag one of them.

### Wasm timing

The CI expression benchmark has no `feature-state` case, and adding one
would break the base/head case-count check. Instead,
[feature-state-wasm.rs](feature-state-wasm.rs) was appended, uncommitted,
to `benches/evaluate.rs` in both worktrees and built with
`CARGO_ENCODED_RUSTFLAGS=-Ctarget-feature=+simd128 cargo build --release --locked --bench evaluate --target wasm32-unknown-unknown`.
[feature-state-wasm.mjs](feature-state-wasm.mjs) runs `run_feature_state` in
Node 26, alternating base and head for 6 rounds, and reports the median.
Object-property features, 384 Ki calls per case, `EvalContext` built per
call:

| Case | Base ns | Head ns | Head / base |
|---|---:|---:|---:|
| width, hover false | 90.9 | 41.0 | 0.45 |
| width, hover true | 118.5 | 42.0 | 0.35 |
| width, empty state | 104.3 | 32.3 | 0.31 |
| color, mode "on" | 86.7 | 36.2 | 0.42 |
| color, no mode | 76.9 | 30.9 | 0.40 |
| opacity zoom curve, hover false | 99.1 | 64.1 | 0.65 |
| opacity zoom curve, hover true | 94.3 | 63.0 | 0.67 |
| opacity zoom curve, empty state | 108.2 | 55.4 | 0.51 |

Single expressions gain 1.5–3.2× in Wasm, in line with the native scan
result (about 2×). The zoom curve gains least because interpolation work
remains per call.

### Where the remaining time goes

macOS `sample` (5 s, 1 ms interval) of the hover-on loop on
`transportation` with the patch, release build with debug info.
Self time by top of stack, about 3,700 samples:

| Function | Samples | Share |
|---|---:|---:|
| `compiler::dispatch_with` (frame fill and bytecode, inlined) | 2,127 | 57% |
| `PropertyRows::row` | 360 | 10% |
| `Expression::with_default` + `PreparedExpression::evaluate_with_defaults` | 558 | 15% |
| `PropertyScan::evaluate_with_state` | 161 | 4% |
| `Object::get` + `memcmp` (state key lookup) | 282 | 8% |
| `Value` / `EvalContext` drop, clone | 90 | 2% |

Most time is the per-feature program itself. `line-width` is an exponential
zoom curve whose stops depend on state, so it runs per feature, while the
stateless baselines evaluate it once per scan. The state lookup (8%) hashes
the key string per program; three programs read the same key. Sharing one
lookup per feature across a plan's programs, or interning state keys, would
address at most that share. Not pursued.
