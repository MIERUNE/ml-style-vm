# Feature-state paint evaluation cost, 2026-12-20

Native arm64 (macOS), Rust 1.100 release, `origin/main` `de3cd8d`.
Workload: decoded Americana snapshot tiles from [renderer.md](renderer.md#reproduction),
one synthetic overlay line layer with three paint properties.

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

- Feature-state paint costs about 8–10× the equivalent compiled path per
  feature, about 80 ns per stateful property. The difference comes from the
  tree interpreter, not from passing a state object: the hover-on case, which
  skips the `match`, is still about 6× slower than "none".
- A hover update touches one or a few features. At ~0.25 µs per feature and
  ~0.17 µs per scan, the evaluation cost of a single update is negligible.
  A batch update API would not change this.
- The cost that scales is initial population. GL JS and `ml2drender` evaluate
  state-dependent paint for **every** feature when a bucket is built, so an
  overlay layer pays the interpreter on each tile load and on bulk
  `setFeatureState` calls (for example, styling thousands of features from
  application data). Compiling `feature-state` reads addresses that; a
  batch update API does not.

## Reproduction

```sh
git worktree add --detach /tmp/mlvm-state de3cd8d
cp docs/measurements/state-update.rs /tmp/mlvm-state/examples/p2state.rs
cd /tmp/mlvm-state
cargo run --release --example p2state -- "$TILES/14-14554-6452.mvt" transportation
cargo run --release --example p2state -- "$TILES/14-8803-5377.mvt" building
```

The example prints each property's `ExecutionPath` to stderr, asserts equal
outputs across variants, then prints the table row. Timing covers scan
evaluation only; MVT decoding and plan construction are outside.
Single machine, single process per row; not checked under Wasm.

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
  stateful property must run per feature. The remaining gap is mostly lost
  memoization, not interpretation. Not yet profiled.

Reproduce: apply both patches to a `de3cd8d` checkout, copy the two `.rs`
files into `examples/`, then

```sh
cargo test --release --features internal-verify-vm,internal-testing
cargo run --release --features internal-verify-vm --example feature-state-diff
cargo run --release --example p2state -- "$TILES/14-14554-6452.mvt" transportation
```

### Archive and size

- The patch now also adds `compiled_feature_state_reads_survive_archive_restore`
  to `tests/archive.rs`: a restored document still reports `Compiled` and
  matches the original for empty, set and mistyped state.
  `cargo test --release --features archive,internal-verify-vm --test archive`
  passes (9 tests). `src/compiler/input.rs` is in the archive schema
  fingerprint, so the new `ContextInput::State` variant changes it.
  Bump `ARCHIVE_VERSION` in the PR, as #51 did.
- `styles.wasm` built with `buildBenchmark('styles', mode)`, Rust 1.100,
  `RUSTFLAGS=--remap-path-prefix=$PWD=/bench`, gzip level 4 via Node zlib
  (CI uses `gzip -n -4`; expect small differences):

  | Mode | Base raw | Prototype raw | Base gzip | Prototype gzip | Gzip delta |
  |---|---:|---:|---:|---:|---:|
  | +simd128 | 1,704,886 | 1,703,317 | 600,902 | 599,876 | −1,026 |
  | −simd128 | 1,724,229 | 1,722,627 | 605,905 | 604,909 | −996 |

  The prototype build includes the unused state-key methods. The decrease
  is not explained; check it with the CI script before claiming it.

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
