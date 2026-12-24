---
type: Measurement
title: "Shared comparison tags, literal pools and dictionary lookups"
status: stable
---

# Shared comparison tags, literal pools and dictionary lookups

The baseline is `fc0a758`. Local measurements ran on macOS arm64 with
Rust 1.100.1 and Node 26.13.0 on 2026-12-23. These benchmarks measure
the VM in isolation.

## Direct numeric comparisons

The interpreter now uses the three-bit comparison tag to choose a numeric
operation directly. The parser, constant folder and verifier use the same
six operator definitions. The archive verifier still rejects reserved
tags 6 and 7. The earlier implementation decoded each tag into an enum
before matching the enum again.

Each cell shows the median change in thread CPU time relative to `fc0a758`,
first in the listed case order and then with case and library load order
reversed. Negative values mean less time. The largest absolute median
difference between repeated runs of the new code was 2.22%. The
`dictionary/match_24` results varied with load order on Wasm. The probe
measures the complete effect of the change, including code layout.

| Expression | Native | Wasm `-simd128` |
| --- | ---: | ---: |
| `object/road_width` | -13.12% / -13.67% | -4.81% / -6.80% |
| `tags/road_width` | -2.36% / -8.11% | -5.49% / -6.24% |
| `tags/global_filter` | -8.19% / -6.38% | -6.34% / -7.19% |
| `shared/step` | -30.04% / -30.39% | -32.98% / -33.41% |
| `shared/road_width` | -11.41% / -12.78% | -5.77% / -6.27% |
| `shared/curve` | -12.77% / -16.84% | -11.89% / -14.86% |
| `dictionary/match_24` | -0.21% / -0.02% | -1.66% / +4.33% |
| `shared/in_zoom_24` | -18.32% / -9.63% | -6.45% / -4.14% |

To reproduce this probe, use the [CPU procedure](#reproduction) below
with the eight expressions above. Load the base, `7c0e27e` and the direct
comparison build in one process. Use A for the base, B for `7c0e27e` and
C and D for two calls to the direct comparison build. Rotate through
ABDC, BCAD, CDBA, DACB for 60 rounds per expression. Compare C to A and
D to C within each round. On native, read the thread clock around the
library call for each group of 65,536 evaluations.

### CI results for the direct comparison

The [benchmark run](https://github.com/MIERUNE/ml-style-vm/actions/runs/51109159593)
compared `858c036` with `fc0a758` in 20 alternating pairs. The median
paired time fell by at least 5% with a Holm-adjusted two-sided sign test
at p ≤ 0.05 for 13 of 148 native and 30 of 152 Wasm metrics. No slower
timing met both criteria. The compressed `styles` benchmark changed by
−657 bytes without SIMD and +295 bytes with SIMD (`gzip -4`).

| Evaluation | Native | Wasm `-simd128` | Wasm `+simd128` |
| --- | ---: | ---: | ---: |
| `shared/curve` | −4.16% | −4.80% | −5.88% |
| `shared/road_width` | −5.83% | −5.39% | −5.29% |
| `shared/step` | −8.05% | −10.89% | −17.92% |
| `object/arithmetic` | −4.23% | +3.38% | +0.17% |

Native `shared/curve` and `shared/road_width` were faster in all 20 pairs.
Scalar Wasm `object/arithmetic` was slower in all 20, including medians of
+3.17% and +3.39% for the two run orders. Scalar Wasm `shared/road_width`
compilation had a larger median increase (+16.67%) but was slower in only
14 pairs. To reproduce the table, use the run's `evaluation-samples`
artifact. In `samples.json`, take the median of `100 × (head/base − 1)`
for each `nativeNs["default/evaluate/<case>/eval"]` and
`wasmNs["<mode>/<case>/eval"]`. Use the `/compile` suffix for compilation.

The [tile replay run](https://github.com/MIERUNE/ml-style-vm/actions/runs/51109159658)
used a [synthetic tile of 512 features](tile-replay.md#local-runs).
No change met both criteria across the 78 timings, and none of the
three same-build controls raised a warning. The replay measures VM
scans and does not establish a change in rendering time.

### Repeat on the same VM sources

The [second expression comparison](https://github.com/MIERUNE/ml-style-vm/actions/runs/51123677716)
used `0fc4a35` and `b802d56`. Only documentation had changed on either
side since the preceding comparison. No slower expression timing met
both criteria. Scalar Wasm `object/arithmetic` changed by −0.28% (8 of
20 pairs slower) and `shared/road_width` compilation by +1.61% (10 of 20).

The tile replay gave different results on two runners. For SIMD Wasm,
all seven roads filter phases took longer on the Intel runner (+13.84%
to +27.51%, slower in all 20 pairs for each phase). No phase crossed
both thresholds on the AMD runner.

| SIMD Wasm, warm roads filter | Base median | Head median | Median paired change |
| --- | ---: | ---: | ---: |
| [Xeon 6975P-C](https://github.com/MIERUNE/ml-style-vm/actions/runs/51123677248/attempts/1) | 24.16 µs | 30.73 µs | +27.27% |
| [EPYC 9V45](https://github.com/MIERUNE/ml-style-vm/actions/runs/51123677248/attempts/2) | 18.47 µs | 18.83 µs | +1.87% |

The 26 records in `counts.ndjson` matched exactly. The warm filter had
504 grouped hits, eight tile hits and zero VM calls. An [independent
comparison](https://github.com/MIERUNE/ml-style-vm/actions/runs/51121268926)
on a Xeon 6975P-C measured 30.79 µs for the same base, `0fc4a35`.
The cause of the Intel difference remains open.

To reproduce the table, select `+simd128/roads/filter/warm` in the
SIMD lane's `pairedNs` in each `tile-replay` artifact's `tiles.json`.
Take medians of each time divided by 1,000 and of the paired percentage
changes separately. The existing control compares the head with itself
in one Node process. A follow-up should also compare the base with
itself and reverse module load order across fresh processes on Intel.

## Earlier implementation at `7eeba6e`

An initial implementation passed a closure to a second function for each
dictionary lookup and used a checked tuple in the interpreter. A separate
same-thread comparison on the earlier base (`491fe30`) showed slower
`shared/road_width` and `shared/in_zoom_24` evaluations in two runs.
Revision `7eeba6e` expanded a single lookup closure inside the string arm of
`encode`. The interpreter converted tags to operators and the verifier
checked that the tags round-tripped. The table compares `7eeba6e` with
its own base, `fc0a758`.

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

### CI results before direct comparison

The [first CI run](https://github.com/MIERUNE/ml-style-vm/actions/runs/51095178086)
compared `fc0a758` with `7eeba6e` using Rust 1.100.1 and Node 26.13.1.
Two evaluation times increased in all 20 pairs. The table shows the median
paired change grouped by which binary ran first. Each order has ten pairs.

| Target | Case | Base first | Head first | All pairs | Adjusted p |
| --- | --- | ---: | ---: | ---: | ---: |
| Native | `shared/curve` | +5.69% | +5.89% | +5.69% | 0.00028 |
| Wasm `-simd128` | `shared/step` | +5.52% | +6.72% | +6.45% | 0.00029 |

A [second run](https://github.com/MIERUNE/ml-style-vm/actions/runs/51101573331)
used the same code at `7c0e27e`. Native `shared/curve` was slower in all
20 pairs again (+4.02%). Native `shared/road_width` increased by 4.88%
and 7.87% in the two runs. Neither change for `shared/road_width` met both
reporting thresholds. Scalar Wasm `shared/step` changed direction (−2.99%).

With object inputs on the first run, `curve` changed by −0.52% and
`step` by −0.06%.
With a separate dictionary per feature, they changed by +2.28% and −0.37%.
The different outcomes by input type do not identify the cause. In the
shared-input benchmark, `step` reads only the numeric `rank` field, so
it never calls the string lookup closure.

To check the order split, download the first run's `evaluation-samples` artifact.
In `samples.json` use `nativeNs["default/evaluate/shared/curve/eval"]`
and `wasmNs["-simd128/shared/step/eval"]`. Compute `100 × (head/base − 1)`
per pair and take separate medians for even and odd zero-based indices.

On macOS, repeating the evaluation suite with the saved release binaries
gave +7.02% and −2.31%. Comparing the head binary with itself gave −1.81%
and +8.96% for the same cases. These wall-clock measurements were too
variable to resolve the changes observed on CI.

The focused thread CPU check did not reproduce either slowdown on macOS
arm64. Each column gives the median change for 60 pairs. The control used
the updated library on both sides.

| Target and case | First order | Reversed | Control | Control reversed |
| --- | ---: | ---: | ---: | ---: |
| Native `shared/curve` | −2.22% | −1.29% | −0.12% | −0.08% |
| Wasm `-simd128` `shared/step` | −2.07% | −2.01% | −0.06% | +0.35% |

To repeat this check, use the CPU procedure below with just `shared/step`
and `shared/curve`, in that order for the first series. On native, read
the thread clock in the driver around each call to the library that runs
65,536 evaluations. This build has a different harness and runs on a
different architecture from CI. It cannot establish whether the same
slowdowns will recur on the CI runner.

### Tile replay before direct comparison

The `tiles` benchmark reported 26 timings for each of native, scalar Wasm
and SIMD Wasm. None of the 78 comparisons met both reporting thresholds
in 20 alternating pairs. A second series using the updated executable on
both sides also flagged no changes. Each target was assessed separately
with the repository's 5% median paired change and Holm-adjusted two-sided
sign test at p ≤ 0.05. This cannot rule out smaller changes.

### Executable sizes before direct comparison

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
To repeat it, take the six cases at `7eeba6e` from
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
