---
type: Measurement
title: String specialization after dispatch
status: stable
---

# String specialization after dispatch

On 2026-12-23 we compared `0f1f175` with a [trial patch](trial.patch) on the same 12 public Tokyo and Berlin z14 tiles as the [dictionary experiment](../filter-dictionary.md). Americana's first bind took about 17% less time on Wasm and 16% less on native. Repeated scans showed little change. Treat this as a candidate for reducing plan construction cost. The experiment did not measure rendering.

## Trial

For each uniquely dispatched group, pass the known string equalities from one or both dispatch levels into fused lowering. Replace matching property reads through `Lowering::read` with the string tag and literal ID. Existing simplification can then fold comparisons and branches before emission, and batch boundaries can change. Legacy equality also uses this path. Common batches, individual fallback programs and direct reads outside this path keep their original behavior.

The trial excludes non-string keys. In particular, equality can group missing and null values or signed zeros without proving an exact input value. The trial uses no tile dictionary. Its savings cannot be added to the earlier dictionary estimates without measuring their overlap.

## First scan counters

Each tile starts in a fresh native process to avoid sharing style caches across tiles. Counters cover the first evaluation per source layer. Both builds returned the same ordered feature indices as repeated scans and scalar evaluation, with zero VM bails. All instruction savings came from transportation.

| Style and subset | Candidates in both | Successful batches, base → trial | VM instructions, base → trial | Change |
|---|---:|---:|---:|---:|
| Americana | 188,325 | 16,587 → 16,421 | 202,506 → 195,299 | −3.56% |
| Americana transportation | 174,562 | 11,491 → 11,325 | 177,100 → 169,893 | −4.07% |
| Liberty | 9,353 | 1,000 → 1,000 | 9,620 → 9,468 | −1.58% |
| Liberty transportation | 6,425 | 411 → 411 | 5,746 → 5,594 | −2.65% |

## Timings

The [probe](probe.rs) selects visible OpenMapTiles layers at zoom 14. Bind measures the first scan worker creation and drop per fresh Matcher across source layers, excluding Matcher construction and evaluation. Traversal uses separate persistent Matchers and includes worker creation, evaluate_many and result disposal across all 12 decoded tiles. Style parsing, tile decoding and correctness checks run outside timing. Profiling is disabled for timings.

| Engine | Style | Bind µs, base → trial | Paired change | Traversal µs, base → trial | Paired change |
|---|---|---:|---:|---:|---:|
| Wasm SIMD | Americana | 1,378 → 1,143 | −17.16% | 2,087 → 2,058 | −1.12% |
| Native | Americana | 916 → 773 | −16.20% | 2,058 → 2,050 | −0.55% |
| Wasm SIMD | Liberty | 91.1 → 89.4 | −1.04% | 898 → 906 | +1.11% |
| Native | Liberty | 62.7 → 60.2 | −2.67% | 699 → 687 | −0.91% |

Each process discards 8 rounds and takes the median of 33. Times are medians across six processes per build. Percentages are medians of six paired changes with alternating build order. Americana bind improved in all six pairs on both engines. Traversal changes crossed zero in every row. In a previous run the paired Americana traversal changes were +0.12% on Wasm and +0.02% on native.

The separate SIMD `styles` benchmark for wasm32-unknown-unknown went from 1,772,646 to 1,771,650 bytes raw and 631,426 to 630,399 bytes with gzip level 4. This measures one benchmark artifact. Application size depends on linked code.

## Reproduction

Use macOS arm64, Rust 1.100.1 with wasm32-wasip1 and wasm32-unknown-unknown, cached Cargo dependencies, Node 26.13 and Python 3. Place americana.json and liberty.json matching [the snapshot hashes](../../../benches/styles.sha256) under DATA/styles and the decoded planet response bodies described in [the dictionary measurement](../filter-dictionary.md) under DATA/cache. The [script](run.sh) exports two temporary trees from Git and prints their location. The [WASI runner](runner.mjs) uses eager compilation with Liftoff disabled. The [report](report.py) prints counters, sizes and individual paired changes.

```sh
bash docs/measurements/filter-specialization/run.sh "$DATA"
```

In the temporary trial tree the following suites passed 400 tests.

```sh
cargo +1.100 test --locked --offline --features archive,internal-verify-vm,internal-filter-profile \
  --lib --test matcher --test filter_many --test filter_plan --test filter_results \
  --test archive --test tile_replay --test randomized_equivalence
```
