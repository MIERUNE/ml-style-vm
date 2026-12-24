---
type: Measurement
title: "`FilterBatch::build` pre-factor `MAX_OPS` budget and binary-split thrashing, 2026-12-20"
status: stable
---

# `FilterBatch::build` pre-factor `MAX_OPS` budget and binary-split thrashing, 2026-12-20

macOS arm64, Rust 1.100 (`bench` release profile), based on `c16d560`. Measured
in an isolated copy (`/private/tmp/mlvm-batch-exp`) without modifying tracked
crate sources.

## Root cause

In `src/compiler/fused.rs:235-257`, `FilterBatch::build` enforces
`let mut budget = super::MAX_OPS` (`1024`) via `arena.budget(test, &mut budget)?`
**before** `factor(&arena, terms)` deduplicates shared outer conditions, even
though `Function::build` (`src/compiler/function.rs:25-26`) already enforces
`MAX_OPS = 1024` on the **post-factor** IR.

On Americana `transportation` (310 visible layers at z14, 281 unique residual
filters, 0 zoom-dependent, all 281 supported by `FilterBatch`):

- Each filter has a median of 57 JSON AST nodes (p90 = 71, max = 87) and lowers
  to ~145–170 unfactored IR nodes because road layers repeat identical outer
  guards (e.g. 9-class `in`, `brunnel`, `class`, `ramp`).
- `arena.budget(test, &mut 1024)` fails at filter index `i = 5..6`
  (`arena_nodes ≈ 950–1019`) before `factor()` runs.
- `FilterBatch::compile_batches` (`split()`) starts every chunk at
  `MAX_FILTERS = 31`, fails at `i = 6`, discards the arena, retries `15 + 16`
  (both fail at `i = 5..6`), retries `7 + 8 + 8 + 8` (fail at `i = 5..6`), and
  finally succeeds at `3..4`, fragmenting 281 filters into **58 batches**
  (`sizes = [15, 4, 4, 4, 4, 3, 4, 4, 4, 8, ...]`) whose field counts are only
  4–7 (well below `CAP = 16`).

### `Bind` phase breakdown on Americana `transportation` (baseline `c16d560`)

Measured with a standalone release probe (60 timed iterations after 20 warmups):

| Phase | Median (µs) | Share |
|---|---:|---:|
| `Matcher::scan` (`Bind` total) | 1,347.3 | 100% |
| `FilterPlan::scan` (`Bind` total) | 1,338.4 | 99% |
| `filter_constraints` (281 filters) | 283.0 | 21% |
| `FilterBatch::compile` (all 281 filters) | 1,032.5 | 77% |

## Prototype comparison

Variant **D** changes two lines in `FilterBatch::build`:

1. Reset `inputs.nodes = 0` before each predicate (keeping the 256 AST node cap
   per filter, with an explicit `inputs.order_strings.len() <= 256` guard so the
   `i16` string-ordering rank invariant in `src/compiler/input.rs:139` holds).
2. Raise the **pre-factor** `arena.budget` cap from `MAX_OPS` (`1024`) to
   `MAX_OPS * 8` (`8192`), leaving `Function::build`'s **post-factor**
   `MAX_OPS = 1024` check unchanged.

Measured with `benches/filters` (`--mvt 14 openmaptiles`, single process per
variant, 80 warmups, 61 timed rounds; exact scalar match verified on all layers).
All three styles matched 100% of scalar results (`2,456`, `2,772`, `4,269`).

### `transportation` timings (µs)

| Style | Metric | Baseline (`c16d560`) | Variant D | Change |
|---|---|---:|---:|---:|
| Americana (310 layers, 601 feat) | `bind` | 1,392.79 (ws: 1,197.08) | 1,121.21 | −19.5% (ws: −6.3%) |
| Americana | `cold` | 173.38 (ws: 126.12) | **70.17** | **−59.5% (ws: −44.4%)** |
| Americana | `repeat` | 22.42 (ws: 18.29) | **16.58** | **−26.1% (ws: −9.3%)** |
| Liberty (59 layers, 601 feat) | `bind` | 53.75 | 48.75 | −9.3% |
| Liberty | `cold` | 24.42 | 21.92 | −10.2% |
| Liberty | `repeat` | 19.21 | 17.38 | −9.5% |
| Bright (59 layers, 601 feat) | `bind` | 51.08 | 48.50 | −5.1% |
| Bright | `cold` | 27.58 | 25.21 | −8.6% |
| Bright | `repeat` | 21.13 | 19.33 | −8.5% |

*(Note: `ws:` denotes an earlier single-process baseline run in the main
workspace before copying to `/private/tmp/mlvm-batch-exp`; confirm with paired
alternating runs before adoption.)*

### Work counts (`--features internal-filter-profile`, Americana `transportation`)

| Counter | Baseline (`c16d560`) | Variant D | Change |
|---|---:|---:|---:|
| `fused` slots | 8,018 | 8,018 | 0% |
| `batches` / `vm_calls` | 1,398 | **594** | **−57.5%** |
| `instructions` | 22,083 | **11,277** | **−48.9%** |
| `branches` | 19,340 | **10,054** | **−48.0%** |
| `input_tags` | 5,085 | **2,157** | **−57.6%** |
| `string_ids` | 356 | **179** | **−49.7%** |
| `bail` | 0 | 0 | 0 |

## Remaining `Bind` bottlenecks and checks before adoption

- **Why `Bind` remained ~1.1 ms** (verified in source):
  1. `Interval::compile` (`src/compiler/fused/plan.rs:308-320`) invokes
     `f.filter_constraints(domain.clone())` on every filter for every zoom
     interval, even when `!f.dependencies().contains(Dependencies::ZOOM)`
     (281/281 Americana `transportation` filters). Inside `analyze()`
     (`src/constraints/mod.rs:56-62,270-303`), every recursive AST node
     constructs `FilterConstraints::unrestricted(domain)` (heap-allocating a
     1-element `Vec<Range<f64>>`), plus `BTreeMap<String, Vec<Value>>` (72 B
     `Value`s) and `String` clones per leaf comparison (~283 µs total).
  2. `FilterBatch::compile_batches` (`src/compiler/fused.rs:186-207`) uses
     binary-split retry (`split()`): whenever a 31-filter chunk fails
     `build()` (e.g., field-count `CAP = 16` or post-factor `MAX_OPS`), all
     lowered IR is discarded and filters are re-lowered at sizes 15/16, 7/8,
     etc. Greedy packing or pre-checking field-count caps avoids repeated
     full-chunk re-lowering.
  3. `factor()` (`src/compiler/fused.rs:98-154`) scans remaining `terms`
     quadratically with `terms.retain(...)` calling recursive `arena.same`
     (`src/compiler/ir.rs:195-216`). Negligible at batch size 3–4, but worth
     indexing by `(op_tag, first_slot)` once larger batches (16–31) are packed.
  4. Note on `Op::budget()` (`src/compiler/ir.rs:322-338`, called in
     `Function::build` at `src/compiler/function.rs:26`): walking the IR as a
     tree without DAG memoization is intentional because `Bytecode::build`
     emits code by tree traversal (`Op::Bind`/`Op::Local` is how CSE shares
     values), so `Op::budget()` accurately bounds emitted bytecode size.
- **Checks before opening a PR**:
  1. Run paired alternating multi-process benchmarks on native and Wasm SIMD
     using the reference corpus (`benches/styles.sha256`, including Americana
     `00d3c2602...` with `poi`) and `benches/filters --pair`.
  2. Verify `styles.wasm` gzip size impact (`-simd128` and `+simd128`).
  3. Guard `InputLayout::order_threshold` directly (returning `Option<NodeId>`
     when `order_strings.len() == 256`) so debug builds cannot hit the
     `debug_assert!` on synthetic multi-filter string-ordering stress tests.
  4. Test adversarial styles (e.g. 31 large filters with no shared prefix) to
     confirm compile-time stays bounded under `MAX_OPS * 8`.

## Fixtures used

```text
5d465d340be4eee1da1e8fb56c66255e2565ef85b03138bf03ec912f18d480c3  americana.json
7ddf69873a14804885b2081286473efce906d90d6c768272ba5ac379c2204853  liberty.json
c7b0380fdd0abd9ca2691a516dccf844d12ad7b97ac749674a07b340dfdb9546  bright.json
0e497e1b176102f09c3ee507b7b30576cedf85a15be9ba94976f3d98ab7f1791  1-8800-5370.pbf
```

For the [current harness](filter-profile.md#reproduction), run timings and counters separately.

```sh
cargo bench --locked --bench filters --features internal-testing -- --mvt 14 openmaptiles "$TILE" "$STYLE"
cargo bench --locked --bench filters --features internal-filter-profile -- --mvt 14 openmaptiles "$TILE" "$STYLE"
```

## Filter packing and Wasm size, 2026-12-22

After merging `51da3e4` into #87, the initial packing and constraint changes
in `e4a9ce1` exceeded the automatic merge threshold. The table shows bytes
for the release `styles` benchmark on macOS arm64, Rust 1.100.1, Apple gzip
475 at level 4. Compare builds within the same environment.

| Revision | `-simd128` | `+simd128` |
|---|---:|---:|
| Base `51da3e4` | 610,932 | 607,052 |
| Initial #87 `e4a9ce1` | 618,004 | 613,526 |
| Partition up to the last candidate `97c8224` | 608,918 | 604,385 |
| Stable partition with `Vec::retain` | 606,000 | 601,363 |
| Final change from base | −4,932 | −5,689 |

Applying one part of the initial diff at a time to the base gave −4 B for
`src/constraints/`, +5,569 B for `src/compiler/fused/plan.rs` and +4,020 B
for `src/compiler/{fused,ir}.rs` together without SIMD. Link-time
optimization changes inlining and code sharing across the binary, so the
deltas do not add up.

`Group::compile` only needs a stable partition by batch eligibility.
The old boolean-key sort was already present on the base. Replacing it
removes specialized sorting routines, including an 8,310-byte quicksort
body before compression. The temporary vector allocates on the first
ineligible filter and holds just those indices until the append.
Callbacks stay in order and large candidate groups still sort by input keys.

The first partition implementation stopped at the last eligible index to
avoid allocating scratch space for an already ordered tail. On `97c8224`,
CI measured slower `within` calls for points (+17.7%) and lines (+15.2%).
The same cases on arm64 took +18.5% and +18.2%. Both benchmarks time
`Expression::try_evaluate` directly. They never construct filter groups.
The arm64 binary also changed the generated code for `Within::contains`
and its polygon loop. The exact cause of the timing change is uncertain.

With the simpler `retain` partition, the same local comparison gave −1.0%
and +1.0%. None of the 33 local metrics cleared both timing thresholds.
To repeat this check, use the [paired PR procedure](../benchmarks.md#pull-request-comparisons)
with just `spatial` and `feature_ops`. Build each with
`ML_STYLE_BENCH_SAMPLE=1 cargo +1.100 build --release --locked --bench spatial --bench feature_ops`
and alternate the two revisions over 20 fresh process pairs per suite,
passing `--bench` to each executable. Apply `timingTable` from
`scripts/bench.ts` to the combined pairs.

Run the following in separate worktrees for each revision and mode. For
each isolated build apply only the corresponding paths from
`git diff 51da3e4 e4a9ce1 -- <paths>` to a fresh base worktree.

```sh
for mode in -simd128 +simd128; do
  ML_STYLE_BENCH_SAMPLE=1 RUSTFLAGS="-C target-feature=$mode" \
    cargo +1.100 build --release --locked --target wasm32-unknown-unknown \
      --target-dir "target/$mode" --bench styles --message-format=json |
    jq -r 'select(.target.name == "styles" and .executable) | .executable' |
    while read -r artifact; do gzip -n -4 -c "$artifact" | wc -c; done
done
node docs/measurements/wasm-fn-sizes.mjs "$INITIAL_WASM" "$FINAL_WASM"
```
