---
type: Measurement
title: SIMD comparisons over MVT class IDs
status: stable
---

# SIMD comparisons over MVT class IDs

On 2026-12-23 we tested the [column experiment](https://github.com/MIERUNE/ml-style-vm/blob/833b0280710a728a5d7ed1e4e47be3052ca1dd3f/docs/render/integration/renderer-cooperation-and-roadmap.md#other-performance-experiments) on revision `0f1f175`. The workload covers 6,965 transportation features on the [12 Tokyo and Berlin tiles](../filter-dictionary.md). The 129-tile renderer snapshots were unavailable locally. This isolates equality on one attribute and does not measure full styles or rendering.

## Method

The [probe](probe.rs) creates one synthetic line layer per string equality on class. The first 1, 4 and 8 constants in CLASSES match 1,386, 3,636 and 4,358 features respectively. Each tile has a single validated TagTable. The probe requires one dictionary ID at most per target name and string and fewer than 65,534 dictionary entries. Missing properties and padding map to zero, existing IDs to their one-based index. Production code would need a fallback for unsupported inputs.

Direct builds a dictionary-to-predicate map and sets bits while scanning tags backwards per feature. Column paths collect eight u16 IDs per block, then compare with ordinary Rust or explicit SIMD (Wasm i16x8 comparison and bitmask, ARM NEON comparison and weighted reduction). The compiler may optimize ordinary Rust. Both skip absent constants. Full mask timings include dictionary setup and temporary allocation, with reusable output storage. Cached timings reuse prepared IDs and columns. Every mask was checked against Properties::get and every ordered index list against Matcher.

The index comparison includes expanding bits into fresh per-layer vectors. Matcher uses a warm plan and returns its own index lists directly. Matcher supports more input cases. The probe excludes parsing, decoding, style compilation and host transfer.

## Results

Microseconds per 12 tiles. Columns correspond to probe modes 0 through 7.

| Engine | Predicates | Direct mask | Rust mask | SIMD mask | Cached Rust | Cached SIMD | Matcher lists | Direct lists | SIMD lists |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| Wasm | 1 | 16.96 | 15.78 | 14.48 | 1.69 | 0.41 | 23.17 | 21.84 | 19.16 |
| Wasm | 4 | 17.21 | 21.08 | 16.36 | 6.00 | 1.38 | 28.06 | 30.41 | 29.04 |
| Wasm | 8 | 19.38 | 26.18 | 18.72 | 9.63 | 2.27 | 32.14 | 39.91 | 39.21 |
| Native | 1 | 12.76 | 12.99 | 12.63 | 0.68 | 0.33 | 21.73 | 15.79 | 15.94 |
| Native | 4 | 14.06 | 14.66 | 13.49 | 2.53 | 1.12 | 28.72 | 24.66 | 24.02 |
| Native | 8 | 14.68 | 16.67 | 14.50 | 4.06 | 1.80 | 32.00 | 28.63 | 28.20 |

On Wasm with eight predicates SIMD was 4.24 times as fast as ordinary Rust on prepared columns. Including preparation saved just 0.66 µs over direct mask generation. Expanding the masks into lists made the SIMD path 22% slower than Matcher. The next useful experiment is consuming masks directly or combining them before enumerating features. A general replacement for Matcher would need evidence from full styles and a code size measurement.

## Reproduction

Use Rust 1.100.1 on macOS arm64 with wasm32-wasip1, cached Cargo dependencies, Node 26.13 and Python 3. Set CACHE to the directory used in the [dictionary experiment](../filter-dictionary.md). The [script](run.sh) creates a temporary snapshot, builds both release probes and uses the [WASI runner](runner.mjs) with eager compilation and Liftoff disabled. Each round rotates mode order and averages 50 traversals per mode. The [report](report.py) takes the median of 32 rounds after eight warmups, then the median of three independent processes.

```sh
bash docs/measurements/filter-columns/run.sh "$CACHE"
```
