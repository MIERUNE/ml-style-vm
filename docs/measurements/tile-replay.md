---
type: Measurement
title: "Replaying tile scans"
status: stable
---

# Replaying tile scans

The Tile replay workflow compares a PR with its base. A weekly run and manual
dispatch compare with `7c11b71`, a fixed main revision with the matching scan
API. Both builds use the head workload and toolchain and their own lockfiles.
Each run saves the raw samples and counts for 90 days. Keep the baseline fixed
across small PRs. When the scan API changes, record the old and new results on
an overlapping revision before advancing the baseline.

## Local runs

Use Rust 1.100 with the wasm32-unknown-unknown target and Node 26. Run from
the revision under test. Set `BASE` to the absolute path of a second Git
checkout, or set `BASE="$PWD"` for a control run. The Node runner records
both commit IDs, so it needs Git checkouts for the paired timings.

```sh
cargo test --locked --features internal-filter-profile --test tile_replay
cargo bench --locked --bench tiles --features internal-filter-profile > counts.ndjson
node --no-liftoff --no-wasm-lazy-compilation scripts/bench-tiles.ts "$BASE" tiles.json
```

The fixture has 512 features, ten layers, and two paint outputs. Roads repeat
eight input tuples. The names workload gives each row a distinct string.
Dictionary B reverses the meaning of value indices. The scalar oracle checks
every ordered filter list, including invisible layers, and compares typed paint
values through A → A → B → A and a zoom round trip. It also varies the filter
zoom independently of the display zoom.

## Reading the results

- `counts.ndjson` is a separate native build, one replay per workload. The
  matcher counts plan construction, input and classified rows, grouped row
  hits, cross-scan hits and misses. `owned_features` counts `Feature::new`
  calls inside a phase. Fixtures are built before counting. Constraint analyses
  count expressions examined, so one new interval can trigger many analyses.
  Property binds and bytecode binds include the first dictionary. Property hits
  count whole rows. Per-expression memoization is separate.
- Each timed phase averages 64 independent workers. Plan creation starts from
  compiled layers. Scan creation prepares paint evaluation. Filter timings
  include visibility selection, binding and result disposal. Paint evaluates
  both outputs for all inputs. Each set of workers survives the cold, repeated,
  dictionary switch, return and zoom phases. Input generation and correctness
  checks are outside timing.
- Native, Wasm without SIMD and Wasm with SIMD each report 26 metrics. The
  runner alternates order for 20 pairs and repeats the comparison on one head
  binary as a noise control. The Node flags compile Wasm eagerly with the
  optimizing compiler so warmup of one side cannot give it a tiering advantage.
  Enabling those flags changes what is measured relative to browser startup.
- Compare only runs using the same workload hash, baseline, target and build
  settings. Check individual pairs and the A/A control before interpreting an
  apparent change. The existing 5% and Holm-adjusted sign test are informational
  here. Only correctness and explicit work invariants fail the replay. Existing
  auto-merge thresholds remain separate.

Before the switch to [borrowed inputs](#borrowed-matcher-inputs), the first
roads filter pass on macOS arm64 with Rust 1.100.1 built eight owned
features, with 504 local hits. The repeat built zero and served those eight
representatives from the cross-scan cache. Paint reused all 512 rows on the
repeat. The distinct input built 512 features on the first filter pass and
448 on the repeat. These observations describe this workload only.

## Borrowed matcher inputs

To check the current allocation limit, enable `internal-testing`. Without it
Cargo filters out the matcher test. The counting allocator also requires
`internal-verify-vm` to be off.

```sh
cargo test --locked -p ml-style-vm --features internal-testing --test allocations \
  matcher_fallback_borrows_input_rows -- --nocapture
```

The original comparison used `a37ccb9` and `6b474f7` on macOS arm64 with
Rust 1.100.1. The baseline commit is outside the history of `main`. To
recreate its library from the repository root, start with its parent
`798f224` and take `src/style` from the merge of PR #100.
Use the allocation test from `6b474f7` on both sides.

```sh
before=$(mktemp -d)
after=$(mktemp -d)
git archive 798f224 | tar -xf - -C "$before"
git archive 7f79e42 src/style | tar -xf - -C "$before"
git archive 6b474f7 tests/allocations.rs | tar -xf - -C "$before"
git archive 6b474f7 | tar -xf - -C "$after"
```

Run the next two commands separately in each directory (`"$before"` and
`"$after"`) with Cargo dependencies cached. On the baseline the test prints
the counts and then fails the new allocation limit as expected. Run the
benchmark on both sides even when that assertion fails.

```sh
cargo test --offline --locked --target-dir target -p ml-style-vm --test allocations \
  matcher_fallback_borrows_input_rows -- --nocapture
cargo bench --offline --locked --target-dir target -p ml-style-vm --bench tiles --features internal-filter-profile
```

The warmed matcher checks 10,000 tagged lines against one point filter
with a property test. Geometry prevents classification by a single tag.
No indices match. The allocator recorded 10,002 requests for 1,680,024
bytes on the baseline and one request for 24 bytes with borrowed inputs.
The remaining request holds the outer result list. Classification, cache
setup and returning nonempty lists can require more storage in other cases.

The 512-row replay counted conversions at each matcher call site on the
baseline and at the feature constructor after the change. Both versions
ran the same number of VM calls and instructions in each phase.

| Filter phase | Owned features before | Owned features after | VM calls | Instructions |
| --- | ---: | ---: | ---: | ---: |
| Roads, cold | 8 | 0 | 8 | 180 |
| Roads, warm | 0 | 0 | 0 | 0 |
| Names, cold | 512 | 0 | 512 | 12,526 |
| Names, warm | 448 | 0 | 416 | 10,192 |

These checks measure allocation requests and work counts. They do not
establish a change in elapsed time.

### Paired filter timings

The [PR 110 tile replay](https://github.com/MIERUNE/ml-style-vm/actions/runs/50917953298)
compared `5d51f7b` with `6b474f7`. To reproduce it, run the tile benchmark
command under [Local runs](#local-runs) from `6b474f7` with `BASE` pointing to
a checkout of `5d51f7b`. The `tile-replay` artifact contains the paired
samples and same-binary controls in `tiles.json`.

The names fixture has a distinct string on every row. Each range below
covers the median paired time changes for filter phases meeting both
thresholds (at least 5% and Holm-adjusted p ≤ 0.05 over 26 metrics per mode).

| Mode | Names filter phases meeting both thresholds | Reduction in time |
| --- | ---: | ---: |
| Native | 7 of 7 | 7.73%–11.03% |
| Wasm without SIMD | 4 of 7 | 5.37%–7.02% |
| Wasm with SIMD | 7 of 7 | 5.80%–8.99% |

No roads filter phase, slowdown or same-binary comparison met both thresholds.
These results apply to this replay on one CI runner.

The [separate expression benchmark](https://github.com/MIERUNE/ml-style-vm/actions/runs/50917953294)
on the same commits found slower eight-element numeric `in` and `index-of`
calls on native and slower `choice` evaluations on Wasm. Reproduce that
comparison with `node scripts/bench.ts "$BASE"` in the same checkouts.
Both comparisons predate the follow-up that checks for a scan input
before resolving its properties.

### Repeated inputs on Wasm with SIMD

At `4ab7a9e` the [expression benchmark](https://github.com/MIERUNE/ml-style-vm/actions/runs/50920952973)
reported no significant slowdowns. The [tile replay](https://github.com/MIERUNE/ml-style-vm/actions/runs/50920953921)
still showed 12.94%–28.43% slower roads filters with SIMD than `5d51f7b`.
Local arm64 runs showed a smaller filter difference and slower paint on
the same repeated inputs. The follow-up iterates over bound tags directly
and visits cached filter hits without computing empty value slices.

To reproduce the local comparison, run the Node command in [Local runs](#local-runs)
at `8ae8791` with `BASE` pointing to a checkout of `4ab7a9e`, then `5d51f7b`. Inspect
the `+simd128` lane. On macOS arm64 with Rust 1.100.1 and Node 26.13.0,
the four roads paint phases took 33.7%–37.6% less time than at `4ab7a9e`.
No same-binary comparison met both thresholds. Against `5d51f7b`, six
names filter phases improved by 5.0%–8.0% and no slowdown met both
thresholds. The local results do not predict other runners.

### Wasm benchmark sizes

Build in the [two allocation test directories](#borrowed-matcher-inputs)
with the same toolchain. For each benchmark, take
the `executable` path from its Cargo artifact record and measure that
file with `gzip -n -4 -c "$artifact" | wc -c`.

```sh
ML_STYLE_BENCH_SAMPLE=1 RUSTFLAGS="-C target-feature=-simd128" \
  cargo build --offline --locked --release --target wasm32-unknown-unknown \
  --bench styles --bench tiles --message-format=json
```

| Benchmark | Gzip bytes at `a37ccb9` | Gzip bytes after refactoring | Change |
| --- | ---: | ---: | ---: |
| `tiles` | 591,683 | 585,942 | −0.97% |
| `styles` | 607,262 | 609,299 | +0.34% |

The executables include the workload and benchmark harness. An application
linking a different set of library functions may see a different change.

## Compact bytecode and filter dispatch

The [PR #143](https://github.com/MIERUNE/ml-style-vm/pull/143) experiment
compared branch commit `dc92f10` with its base `926698d` on 2026-12-22.
It combined eight-byte instructions, fused filter tests, a
second level of filter dispatch and changes to code generation. The
timings cover the combined change. They do not isolate the cost of
dispatch on real tiles.

The run used macOS arm64, Rust 1.100.1 and Node 26.13.0. The runner
measured 20 pairs and reported no same-binary warnings.

The original `dc92f10` is outside the history of `main`. To measure the
merged change, run the [paired tile command](#local-runs) from `93979e8`
with `BASE` pointing to a checkout of its parent `54d12a0`. Keep both
Node flags for eager compilation. This comparison uses a later base.
The tables below report the original branch run.

| Target | Reduction in median time across `names/filter/*` phases | Selected results |
| --- | ---: | --- |
| Native | 28.3–36.9% | Return 59.42 → 37.59 µs, warm 57.23 → 37.33 µs, switch 70.27 → 46.14 µs, cold 80.74 → 56.07 µs (p ≤ 0.0085) |
| Wasm `-simd128` | 11.3–17.5% | Warm 62.27 → 51.23 µs (p = 0.00088) |
| Wasm `+simd128` | 8.6–23.2% | Across seven phases, warm won 15 of 20 pairs and back won 17 of 20 |

The runner builds `tiles.wasm` with `ML_STYLE_BENCH_SAMPLE=1` and measures
the raw file and its `gzip -n -4` output.

| Target | Raw bytes, base → branch | Gzip bytes, base → branch | Gzip change |
| --- | ---: | ---: | ---: |
| `-simd128` | 1,671,219 → 1,649,771 | 588,987 → 585,961 | −3,026 (−0.51%) |
| `+simd128` | 1,657,975 → 1,634,683 | 583,957 → 581,518 | −2,439 (−0.42%) |
