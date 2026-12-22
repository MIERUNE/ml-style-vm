# Shared comparison tags, literal pools and dictionary lookups

The comparison uses `fc0a758` and the VM refactoring on the same base.
Measurements ran on macOS arm64 with Rust 1.100.1 and Node 26.13.0 on
2026-12-23. These are VM workloads. No renderer is involved.

## Evaluation

An initial implementation passed a closure to a second function for each
dictionary lookup and used a checked tuple in the interpreter. A separate
same-thread comparison on the earlier base (`491fe30`) showed slower
`shared/road_width` and `shared/in_zoom_24` evaluations in two runs.
The final version expands a single lookup closure inside the string arm of
`encode`. The interpreter reads a tag directly and the verifier checks that
the tag round-trips. The base also changed, so the numbers below compare
only the final sources with their own base.

Each cell gives the median paired change in evaluation time over 60 pairs,
then the result with library loading and case order reversed. Positive
values mean more time. Reversing the order helps expose sensitivity to
code layout and machine load.

| Case | Native | Wasm `-simd128` | Wasm `+simd128` |
| --- | ---: | ---: | ---: |
| `object/reuse` | -0.10% / +3.90% | -0.92% / +10.61% | -1.87% / +1.61% |
| `object/global_eq` | -0.64% / +3.29% | -2.27% / +0.24% | +4.32% / -2.22% |
| `tags/global_filter` | +4.12% / +4.08% | +1.71% / +1.55% | -0.61% / +0.11% |
| `shared/road_width` | -4.30% / -4.00% | +0.61% / -0.64% | -1.06% / -0.56% |
| `dictionary/match_24` | +0.30% / +2.56% | +0.50% / +1.29% | +4.93% / +7.97% |
| `shared/in_zoom_24` | -3.10% / -4.48% | +6.60% / +10.15% | -14.94% / +4.62% |

The largest repeatable increase in the scalar Wasm probe was
`shared/in_zoom_24`. The SIMD probe for that case changed direction with
load order. Native `tags/global_filter` and SIMD `dictionary/match_24`
also ran slower in both orders. These are exploratory measurements of
individual expressions on a busy host. They warrant a check on an
independent machine before accepting the change.

## Tile replay

The `tiles` benchmark reported 26 timings for each of native, scalar Wasm
and SIMD Wasm. None of the 78 comparisons met both reporting thresholds
in 20 alternating pairs. A second series using the updated executable on
both sides also flagged no changes. Each target was assessed separately
with the repository's 5% median paired change and Holm-adjusted two-sided
sign test at p ≤ 0.05. This cannot rule out smaller changes.

## Executable sizes

Sizes in bytes include the benchmark harness. The native `tiles` executable
changed from 2,098,848 to 2,098,832 bytes and `evaluate` from 1,495,216
to 1,495,136. Wasm compression uses `gzip -n -4`.

| Target | Suite | Raw before | Raw after | gzip before | gzip after | gzip change |
| --- | --- | ---: | ---: | ---: | ---: | ---: |
| `-simd128` | tiles | 1,646,876 | 1,655,004 | 589,467 | 591,021 | +1,554 |
| `-simd128` | evaluate | 1,088,702 | 1,092,649 | 404,130 | 404,558 | +428 |
| `-simd128` | styles | 1,729,471 | 1,735,196 | 612,924 | 611,852 | -1,072 |
| `+simd128` | tiles | 1,640,809 | 1,640,884 | 586,587 | 587,595 | +1,008 |
| `+simd128` | evaluate | 1,083,022 | 1,084,134 | 402,066 | 403,513 | +1,447 |
| `+simd128` | styles | 1,715,993 | 1,719,449 | 610,026 | 609,640 | -386 |

## Reproduction

Use separate worktrees and target directories. With the base in `../base`,
run the standard suites from the updated checkout using Node 26 with the
`wasm32-unknown-unknown` Rust target installed.

```sh
node scripts/bench.ts ../base
node --no-liftoff --no-wasm-lazy-compilation scripts/bench-tiles.ts ../base ../tile-comparison.json
```

For the tile comparison above, build `tiles` with the
[benchmark helpers](../../scripts/bench.ts) and run `measurePairs` and
`timingTable` separately for each target. Repeat with the head on both sides.
Use `wasmSizes` on the release artifacts for the size table.

The focused CPU check is separate from the standard wall clock report.
To repeat it, take the six cases above from
[`benches/evaluate.rs`](../../benches/evaluate.rs) and keep the compiled
expressions and feature arrays alive for the run.

1. Build each revision as a separate release library with LTO. Load both
   native libraries in one process. For Wasm, instantiate both modules
   in one Node process with `--no-liftoff --no-wasm-lazy-compilation`.
2. Time the existing evaluation loop for `k = 0..65536` with
   `context(data, k)` and `black_box`. Read `CLOCK_THREAD_CPUTIME_ID` on
   macOS and the sum of user and system time from Node's
   `process.threadCpuUsage()` in the Wasm clock import. Keep the calls
   across the language boundary outside the inner loop.
3. Warm up each side four times per case. Alternate which side runs first
   for 60 pairs, interleaving 60 controls that use the updated library on
   both sides. Report the median of `100 × (after / before − 1)`. Repeat
   with both load order and case order reversed.
