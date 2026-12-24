---
type: Measurement
title: "Wasm color interpolation"
status: stable
---

# Wasm color interpolation

On Wasm with `simd128`, HCL and OKLCH evaluate the sine and cosine of
one hue in separate f64 lanes. The shared reduction retains its low part
to protect nearly zero RGB channels. Cases close to a quadrant boundary,
small remainders, large angles and nonfinite inputs use scalar trigonometry.
The `sin` and `cos` expression operators keep their existing behavior.

Optimizing hue alone left little change in the end-to-end benchmark.
The sRGB transfer function still evaluated three powers per color. Its
nonlinear branch now evaluates red and green together when both magnitudes
are above the relevant cutoff (0.00304 for Lab and 0.0031308 for OKLCH)
and at most 2. The SIMD implementation specializes fdlibm's logarithm and
exponential to this range and exponent, preserving the high and low parts.
Blue and out-of-range pairs use the scalar code. Lab and OKLab share these
conversion paths.

## Accuracy

`node scripts/test-wasm.ts` builds the expression fixture runner both ways.
Each build passed 645 fixtures and five stack checks. All 131,104 interpolated
colors agreed component by component in sRGB and Display P3, including signed
zero. The [standalone check](wasm-color-kernels.rs) compares 2,165,058 angles
and tests 2,000,528 pairs of channels. It checks the sign, transfer cutoffs,
mantissa splits, exp2 rounding thresholds and fallback selection. Computed
results matched the scalar functions bit for bit, treating all NaNs as equal.

The [native GL JS differential](strict-corpus-oracle.md) checked 371,840
evaluations across 2,017 styles against Style Spec 27.6.0. Defaulted and raw
comparisons each had two entries within the existing ULP allowance and no
evaluation mismatches. The Wasm checks above exercise the SIMD code.

## Timing

Measured on macOS arm64 with Node 26.13.0 and Rust 1.100.1 against `e15bb1c`.
The merges through `6f67d48` left the library sources, benchmarks and
dependencies unchanged. Both builds used `+simd128`. Each sample covers
64 passes over 1,024 zoom positions in `benches/color.rs`. The table gives
median nanoseconds per color and the median of 100 paired before/after
ratios. Execution order alternated within each block of 20. A ratio above
one indicates a speedup.

| Space and operation | Before (ns) | After (ns) | Ratio | Faster pairs |
| --- | ---: | ---: | ---: | ---: |
| HCL evaluate | 150.28 | 132.48 | 1.134× | 92/100 |
| HCL batch | 112.17 | 85.26 | 1.316× | 96/100 |
| OKLCH evaluate | 147.68 | 133.74 | 1.101× | 92/100 |
| OKLCH batch | 113.04 | 88.41 | 1.277× | 96/100 |
| Lab evaluate | 126.30 | 110.14 | 1.145× | 94/100 |
| Lab batch | 91.10 | 67.88 | 1.345× | 99/100 |
| OKLab evaluate | 216.77 | 199.57 | 1.085× | 92/100 |
| OKLab batch | 172.91 | 154.13 | 1.124× | 93/100 |

An earlier revision shared a new scalar transfer helper with native builds.
The Linux comparison reported slower OKLCH and OKLab evaluation. The final
version keeps the existing scalar transfer calls and selects the paired
implementation only on Wasm SIMD. In a separate 20-pair native check on
the same Mac, OKLCH and OKLab evaluation and batch ratios were within 1%
of one. The Linux comparison runs separately in the PR workflow.

These numbers measure fixed-stop interpolation. The fraction of channel
pairs on the nonlinear branch depends on the colors in the style.

## Reproduction

Run `node scripts/test-wasm.ts` in the project root, followed by the kernel
checks and the before/after comparison.

```sh
rustc -O --edition 2024 --target wasm32-unknown-unknown -Ctarget-feature=+simd128 \
  --crate-type cdylib docs/measurements/wasm-color-kernels.rs -o target/color-kernels.wasm
node --input-type=module <<'JS'
import {readFileSync} from 'node:fs';
const {instance} = await WebAssembly.instantiate(readFileSync('target/color-kernels.wasm'));
console.log(instance.exports.check_hue(), instance.exports.check_gamma());
JS
```

```sh
git worktree add --detach ../vm-color-before e15bb1c
node --input-type=module <<'JS'
import {build, wasmRunner, measurePairs} from './scripts/bench.ts';
import {resolve} from 'node:path';
const mode = '+simd128';
const runners = ['../vm-color-before', '.'].map(dir =>
    wasmRunner(build(resolve(dir), mode, false, ['color'])[0]));
const all = {};
for (let i = 0; i < 5; i++) {
    const {results} = measurePairs(mode, ...runners);
    for (const [name, rows] of results) (all[name] ??= []).push(...rows);
}
const median = v => v.sort((a, b) => a - b).slice(49, 51).reduce((a, b) => a + b) / 2;
for (const [name, rows] of Object.entries(all)) {
    console.log(name, median(rows.map(x => x.base)), median(rows.map(x => x.head)),
        median(rows.map(x => x.base / x.head)), rows.filter(x => x.base > x.head).length);
}
JS
```
