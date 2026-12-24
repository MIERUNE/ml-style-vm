---
type: Measurement
title: Shared predicate bitmaps for transportation filters
status: stable
---

# Shared predicate bitmaps for transportation filters

On 2026-12-23 we compared a [probe](probe.rs) with the warm Matcher on revision `0f1f175`. The inputs are the public Americana and Liberty snapshots and [12 Tokyo and Berlin tiles](../filter-dictionary.md). The probe includes every visible OpenMapTiles transportation layer at zoom 14, covering 6,965 features. It follows the [single-key column experiment](../filter-columns/README.md) and uses 64-bit word operations.

## Workload

| Style | Layers | Leaf occurrences | Unique predicates | Boolean operations per 64 features, separate → shared | Layer-feature matches |
|---|---:|---:|---:|---:|---:|
| Americana | 311 | 1,638 | 51 | 1,414 → 417 | 9,210 |
| Liberty | 59 | 139 | 20 | 80 → 45 | 11,944 |

Split all, any and negation into AND, OR and NOT. Intern identical JSON leaves, then optionally intern identical ordered Boolean operations. Each leaf in these snapshots depends on one attribute or geometry type. Store one bit per predicate in a word. For each encountered key and value ID, memoize which bits change from the missing-property result. Transpose those changes into one bitmap per predicate and restore the missing defaults. Evaluate the Boolean operations on 64 features at once, clear padding and optionally enumerate set bits in feature order.

The expression path evaluates grouped leaves on a representative feature for each encountered key and value ID. The direct path precomputes string-to-bit mappings for equality, membership and Boolean match, plus numeric tests and presence bits. Both evaluate geometry predicates once per encountered geometry type. The probe checks equal leaf masks across both paths and compares ordered feature lists against Matcher and per-feature filter evaluation on every tile.

## Timings

Times in µs for 12 tiles. The first table includes fresh per-tile scratch storage and ordered result lists in every column. Separate and shared refer to the Boolean operations. Both reuse the same leaf predicates. Change compares the direct path with Matcher using the ratio of medians.

| Engine | Style | Matcher (0) | Expression, separate (1) | Expression, shared (2) | Direct, shared (6) | Change |
|---|---|---:|---:|---:|---:|---:|
| Wasm | Americana | 360.30 | 549.39 | 395.17 | 259.42 | −28.0% |
| Wasm | Liberty | 216.99 | 199.08 | 193.26 | 132.79 | −38.8% |
| Native | Americana | 259.97 | 436.65 | 304.72 | 171.65 | −34.0% |
| Native | Liberty | 205.14 | 158.72 | 152.90 | 92.63 | −54.8% |

The second table separates output and preparation costs. Mask columns include building the leaf masks and combining them. Cached lists reuse prepared leaf masks and include combination and enumeration. Each mode was timed independently.

| Engine | Style | Expression masks (3) | Expression preparation only (4) | Cached lists (5) | Direct masks (7) |
|---|---|---:|---:|---:|---:|
| Wasm | Americana | 333.08 | 267.35 | 119.47 | 191.19 |
| Wasm | Liberty | 147.65 | 137.74 | 53.18 | 86.92 |
| Native | Americana | 261.74 | 200.37 | 99.47 | 126.60 |
| Native | Liberty | 112.93 | 103.65 | 45.99 | 52.73 |

Sharing Boolean operations helped Americana more than Liberty. On Americana the expression path still lost to Matcher. Replacing grouped expression evaluation with direct classification saved another 136 µs on Wasm and 133 µs on native. The direct path finished ahead of Matcher in all three processes for each style and engine. These results measure the combined strategy. They do not isolate bitmap execution from a row-based engine with identical direct classification.

## Limits

The probe assumes the pinned expression shapes, fewer than 64 unique leaves, one validated TagTable per layer and no duplicate property names within a feature. It checks that last condition during setup. The missing-value transformation relies on the particular coalesce defaults, comparisons and match outputs in these styles. It is unsafe to generalize the rewrite to expressions that can fail or depend on other fields without proving equivalence. Production use would require eligibility checks, bounded memory and a fallback. The memo table uses eight bytes per referenced dictionary key and value ID pair. The probe also allocates 64 leaf masks and one result mask per layer.

Timings exclude style and tile parsing, plan construction, eligibility checks, rendering and transfer. No explicit SIMD intrinsics were added. Application Wasm size, peak allocation and the 129-tile corpus remain unmeasured. A useful control would use the same direct dictionary classification with per-feature dispatch.

## Reproduction

Use macOS arm64 with Rust 1.100.1, cached Cargo dependencies, wasm32-wasip1, Node 26.13 and Python 3. Use the DATA layout from [string specialization](../filter-specialization/README.md) with [pinned styles](../../../benches/styles.sha256). The [script](run.sh) builds release probes in a temporary snapshot. The [WASI runner](../filter-specialization/runner.mjs) uses eager compilation with Liftoff disabled and the build enables simd128. Each process rotates eight modes, discards eight warmup rounds and measures 40 rounds of five traversals. The [report](report.py) takes the median across rounds and then across three processes.

```sh
bash docs/measurements/filter-bitmap/run.sh "$DATA"
```

## Delivering the same ordered slices as FilterGroup

The [delivery experiment](delivery.rs) compares the public FilterGroup on all compiled layers with three experimental implementations of row selection. Each variant retrieves an ordered slice for every visible layer. The probe checks those slices against Matches::features_for, including duplicate and empty results. In the trial the slices come from private vectors. No public API changes are required to represent the output.

| Engine | Style | FilterGroup | Whole tile bitmaps | 64 features at a time | 64 at a time, shared result lists |
|---|---|---:|---:|---:|---:|
| Wasm | Americana | 320.81 | 250.07 | 210.78 | 203.13 |
| Wasm | Liberty | 201.32 | 135.64 | 124.56 | 112.85 |
| Native | Americana | 223.70 | 177.39 | 146.96 | 142.48 |
| Native | Liberty | 174.23 | 90.42 | 81.62 | 72.80 |

Times are µs for 12 tiles, with the same sampling method as above and four rotating modes. Processing 64 features at once lets the executor append directly to the ordered lists and reuse the same scratch words for the following block. For the largest tile, the calculated leaf, operation and output bitmap payloads together fell from 51,848 to 3,848 bytes on Americana and 16,616 to 872 bytes on Liberty. This excludes dictionary memoization, result vectors and allocator overhead. The streaming path also simplifies the key lookup table. Sharing identical root expressions reduced the number of lists from 311 to 282 and 59 to 38 respectively.

Americana selected 4,673 distinct features. Of 3,732 visible layer and tile pairs, 3,342 were empty. Liberty selected 6,947 distinct features and 282 of 708 pairs were empty. These counts precede layout grouping and bucket caching. They suggest checking for already known empty results before preparing a line bucket on a cache miss. The existing renderer can already skip cached empty line buckets.

Run the [delivery script](delivery.sh) with the same inputs.

```sh
bash docs/measurements/filter-bitmap/delivery.sh "$DATA"
```

## Rendering transportation lines

The [renderer experiment](render.rs) uses an isolated export of ml2drender `cdb97b0` and its pinned ml-style-vm `9736dc9`. This is a different baseline from the selection-only probes above. Use the [script](render.sh) with the same DATA directory and a local ml2drender clone containing the revision and cached dependencies.

```sh
bash docs/measurements/filter-bitmap/render.sh "$DATA" "$ML2DRENDER"
```

The [instrumentation](renderer.py) injects a fixture-specific executor into the exported renderer. It derives the classifier and streaming loop from the probe files. All variants run in the same binary. Each style is restricted to visible transportation lines at z14, with 309 layers for Americana and 58 for Liberty. Each 510 × 510 viewport is centered on a 512-pixel tile to avoid adjacent tile requests. The host supplies one local MVT per view. Only Renderer::render is timed, including RGBA production. Each view is drawn twice. Every image is compared byte for byte with the corresponding baseline image on that engine.

- Mode 0 uses the existing FilterGroup and line bucket cache.
- Mode 1 computes ordered lists in blocks of 64 and shares identical roots. A test-only thread-local plan is built once per style outside timing. The baseline may build its visible matcher lazily on the first tile.
- Mode 2 checks a previously computed group result when a line bucket is absent. If the result is empty, the renderer stores an empty bucket before translation, paint and dash setup. It never starts a filter scan to do this check.
- Mode 3 combines modes 1 and 2.

A fresh renderer visits the 12 tiles per mode and round. Order rotates across four modes. Each of three processes discards four rounds and measures eight. The [report](render_report.py) takes the median of the process medians. Percent changes use paired ratios within each round. The first tile is excluded from the primary comparison to reduce the planning asymmetry. These are road-line rendering times, excluding resource preparation, style setup, other source layers and symbols. The harness assumes one style and fixed visibility per run and does not implement production invalidation or query handling.

First draw of tiles 2–12, with baseline in milliseconds and paired changes relative to baseline. The last column reports the change for drawing those same views a second time with mode 3.

| Engine | Style | Baseline ms | Bitmap | Skip known empty | Both | Both, repeat |
|---|---|---:|---:|---:|---:|---:|
| Wasm | Americana | 25.940 | −1.65% | −3.99% | −5.72% | −0.78% |
| Wasm | Liberty | 33.424 | −0.60% | −0.60% | −0.49% | −0.22% |
| Native | Americana | 23.957 | −2.02% | −3.29% | −4.77% | +0.54% |
| Native | Liberty | 30.450 | −0.42% | −0.70% | −0.72% | +0.18% |

For Americana the combined first-draw changes in the three Wasm processes were −5.72%, −5.37% and −6.19%. The corresponding native changes were −5.69%, −4.77% and −4.62%. The Liberty changes were small and the combined Wasm changes ranged from −1.94% to +1.47%. Repeat draws showed no consistent advantage across processes. Including tile 1 made the combined Americana change −10.51% on Wasm and −8.84% on native, which includes the asymmetric plan setup. All images matched. This supports testing the early empty check independently before adding a general bitmap planner. Full styles, production Wasm size and renderer cache invalidation still need validation.
