---
type: Measurement
title: "Value layout and baseline renderer heap"
status: stable
---

# Value layout and baseline renderer heap

## Layout

Rust 1.100, bytes per inline slot. These layouts can change with the compiler.

| Type | aarch64-apple-darwin | wasm32-unknown-unknown |
| --- | ---: | ---: |
| Color | 72 | 72 |
| Value | 72 | 72 |
| Option<Value> | 72 | 72 |
| Feature | 136 | 120 |
| TagValue | 24 | 16 |
| (Arc<str>, Value) | 88 | 80 |
| Model with only Arc<Color> | 40 | 40 |
| Model with both Color and Padding behind Arc or Box | 24 | 16 |

Use a scratch crate with a path dependency on the working tree. Return
`size_of::<T>()` from one exported function per type. Load the native
cdylib and instantiate the wasm32 cdylib with Node. For the models, copy
the Value enum, preserve the thin and fat pointer types, change the
indicated payloads and redirect recursive references to the model.
The models exclude allocation headers, reference counts and heap payloads.

## Native baseline

Renderer 00ea36b, pinned VM b8ac6409, macOS arm64, release build.
The table reports live bytes requested through the Rust global allocator
in MiB. The final sample includes the renderer and returned RGBA image.

| Input | Peak | After first render |
| --- | ---: | ---: |
| 10,000 GeoJSON points, no attributes | 15.58 | 5.58 |
| Same points, eight numeric attributes | 42.56 | 16.18 |
| Bright vector tile, fill and line workload | 3.61 | 3.10 |

Wrap System in a counting GlobalAlloc. Track successful allocations,
deallocations and the net change on successful reallocation. Start a fresh
process per case. Subtract live bytes just before loading the style and
record the high-water mark through the first render. Include input buffers
during loading. Use View::tile(14, 8802, 5374, 512), retain buckets, provide
one local resource and drop its input bytes before rendering.

- GeoJSON uses a single default circle layer and a URL-backed FeatureCollection.
  For grid indices 0 through 99 on each axis, inverse-project tile fractions
  0.1 + 0.008 times the index. Assign p0 through p7 the row-major point
  index plus the attribute index. Serialize with Python json.dump defaults.
- For Bright v9 retain the 47 layers with explicit background, fill or line
  type, omit sprite and glyph URLs and use the Berlin fixture
  14-8802-5374.mvt at maxzoom 14. Sum feature vector lengths and capacities
  on FillBucket and LineBucket construction and subtract on drop.

The eight attributes add 10.60 MiB of retained heap including keys, maps
and other storage. At 48 bytes per occupied slot, 80,000 numeric values
would save 3.66 MiB in that component alone. Bright retained 1,915 bucket
features in 3,028 slots. If Option<Value> also shrinks to 24 bytes,
the ID fields could save 142 KiB across that capacity. Neither estimate
measures a peak reduction. Style compilation, transient values, unused
map capacity and the cost of indirect colors remain unaccounted for.

The available Americana and Liberty styles target a different source-layer
schema and matched few features on this tile. Repeat with matching tiles
and symbols enabled before using those styles to decide on a representation.

## Prototype comparison (`Value::Color(Arc<Color>)` + `Value::Padding(Arc<[f64; 4]>)`)

Measured 2026-12-19 on macOS arm64 against `origin/main` (`9b2b75e`) using an
isolated prototype that wraps `Value::Color(Arc<Color>)` and
`Value::Padding(Arc<[f64; 4]>)` and shares `Arc<Color>` inside
`Palette::Prepared` and `ScanColors` (Rust 1.100 for `wasm32-unknown-unknown`,
Node.js for WASM execution, release profile).

### Layout (native `aarch64-apple-darwin`)

| Type | Base (`9b2b75e`) | Prototype | Change |
| --- | ---: | ---: | ---: |
| `Color` | 72 B | 72 B | 0 B |
| `Value` | 72 B | 24 B | -48 B (-66.7%) |
| `Option<Value>` | 72 B | 24 B | -48 B (-66.7%) |
| `Feature` | 136 B | 88 B | -48 B (-35.3%) |
| `(Arc<str>, Value)` | 88 B | 40 B | -48 B (-54.5%) |

### Heap and allocation counts (counting `GlobalAlloc`, native arm64)

| Workload | Base peak / retained | Prototype peak / retained | Change |
| --- | ---: | ---: | ---: |
| 10,000 GeoJSON `Object` features (8 numeric attrs) | 12.66 / 12.66 MiB | 8.54 / 8.54 MiB | -4.12 MiB (-32.5%) |
| 10,000 GeoJSON `Object` features (8 string attrs) | 14.65 / 14.65 MiB | 10.53 / 10.53 MiB | -4.12 MiB (-28.1%) |
| `Value::Array` of 65,536 strings | 4.50 / 4.50 MiB | 1.50 / 1.50 MiB | -3.00 MiB (-66.7%) |

Color scan allocation counts over 10,000 MVT `TagTable` features (after 1 warm-up feature):

| Workload | Base allocs (ns/feat) | Prototype allocs (ns/feat) |
| --- | ---: | ---: |
| `PropertyPlan`: constant `fill-color` | 0 (17.4 ns) | 0 (15.4 ns) |
| `PropertyPlan`: zoom-interpolated `match` `line-color` | 1 (22.1 ns) | 1 (22.7 ns) |
| `ExpressionScan`: zoom-interpolated `match` color (`Palette::Prepared`) | 0 (31.9 ns) | 0 (24.6 ns) |
| `PropertyPlan`: continuous feature `interpolate` color | 5 (80.9 ns) | 9,428 (100.5 ns) |

### Paired native benchmarks (`ML_STYLE_BENCH_SAMPLE=1`, 20 alternating pairs)

Across 118 metrics (`compile`, `evaluate`, `color`, `spatial`), **38 metrics
were ≥5% faster** (Holm-adjusted two-sided sign test `p ≤ 0.05`) and **3 were
≥5% slower**:

- Representative speedups:
  - `evaluate/tags/global_scale/eval`: 27.9 → 21.2 ns (-23.9%, 20/20)
  - `evaluate/dictionary/match_24/eval`: 20.5 → 15.8 ns (-23.4%, 20/20)
  - `evaluate/object/choice/eval`: 30.9 → 24.5 ns (-21.0%, 20/20)
  - `color/interpolate-hcl/evaluate`: 72.0 → 64.6 ns (-10.3%, 20/20)
  - `color/interpolate-lab/evaluate`: 60.0 → 54.7 ns (-7.9%, 20/20)
  - `compile/distinct filters/1024/parse`: 965.8 → 927.2 µs (-3.9%, 20/20)
- Regressions (`≥5%`, Holm `p ≤ 0.05`):
  - `color/interpolate-oklch/evaluate`: 61.9 → 66.9 ns (+8.2%, 0/20)
  - `color/interpolate-oklab/evaluate`: 81.1 → 85.6 ns (+5.9%, 2/20)
  - `color/interpolate-oklch/compile`: 1178.7 → 1242.2 ns (+5.8%, 2/20)
  - (`color/interpolate/evaluate`: 24.6 → 26.5 ns, +7.1%, 3/20, did not clear Holm `p ≤ 0.05`)

### Paired WASM benchmarks and binary sizes (`wasm32-unknown-unknown`, 20 alternating pairs)

| Benchmark (`mode`) | Base raw / gzip -4 | Prototype raw / gzip -4 | Delta raw / gzip -4 |
| --- | ---: | ---: | ---: |
| `styles.wasm` (`-simd128`) | 1,734,438 / 606,269 B | 1,706,529 / 599,780 B | -27,909 / -6,489 B |
| `styles.wasm` (`+simd128`) | 1,714,073 / 600,463 B | 1,687,317 / 593,763 B | -26,756 / -6,700 B |
| `evaluate.wasm` (`+simd128`) | 1,071,783 / 392,478 B | 1,053,548 / 389,607 B | -18,235 / -2,871 B |
| `color.wasm` (`+simd128`) | 1,020,567 / 376,052 B | 1,003,103 / 373,307 B | -17,464 / -2,745 B |

- **Peak WASM linear memory (`evaluate.wasm`)**: **97 pages (6.06 MiB) → 60 pages (3.75 MiB)** (**-38.1%**, both `-simd128` and `+simd128`).
- **`color.wasm` timing**: **zero regressions** across all 15 metrics; `interpolate/evaluate` was **-19.9%** (`-simd128`, 20/20) / **-11.8%** (`+simd128`, 20/20) faster, and `interpolate-oklch/evaluate` was **-6.5%** (`-simd128`, 19/20) / **-4.1%** (`+simd128`, 16/20) faster.
- **`evaluate.wasm` timing**: median across all 38 eval metrics was **-8.1%** (`-simd128`: 26 ≥5% faster, 1 slower) and **-6.5%** (`+simd128`: 20 ≥5% faster, 7 slower, up to **-28.3%** on `dictionary/match_96/eval`). In `+simd128`, `tags/*` paths (`tags/feature_curve`, `tags/arithmetic`, `tags/reuse`, `tags/predicate`, `tags/step`) regressed `+6.5%..+14.3%` despite being `-10%..-24%` faster natively—worth inspecting WASM `+simd128` codegen before merging.
- **Test impact**: All unit, integration, archive, and doctests passed except two `tests/limits.rs` cases (`bound_values_held_at_once_are_limited`, `the_binding_limit_names_the_shadowing_variable_and_its_path`), whose `MAX_BOUND_BYTES` (16 MiB) threshold shifted from 3 to 7 `split` arrays because `estimated_bytes` scales with `size_of::<Value>()`.

## Arc prototype

2026-12-19, macOS arm64, Rust 1.100.1, Node 26.13.0. Both variants used
ml-style-vm c583673 and ml2drender 27a7fbb with a local VM path dependency.
The prototype kept Color Copy and changed the two Value payloads to Arc<Color>
and Arc<[f64; 4]>. The actual Value size went from 72 to 24 bytes on arm64
and 72 to 16 bytes on wasm32. Construction and destructuring change for callers.

### Renderer heap and redraws

Use the inputs and allocator above. The table shows peak and live heap in
MiB including the first returned image. Live bytes measure outstanding Rust
allocation requests. They exclude allocator overhead, JS memory and unused
WASM pages. Each WASM case used a new instance with fixtures embedded in the
module and copied into owned buffers for loading. Build the renderer in
release mode with simd128 on wasm32. Treat each platform as its own comparison.

| Platform and input | Peak baseline | Peak Arc | Live baseline | Live Arc | Redraw time change |
| --- | ---: | ---: | ---: | ---: | ---: |
| arm64 points | 15.58 | 14.83 | 5.58 | 4.83 | −0.4% |
| arm64 points, 8 attributes | 42.56 | 38.15 | 16.18 | 11.77 | +0.2% |
| arm64 Bright | 3.61 | 3.44 | 3.10 | 2.93 | −0.6% |
| wasm32 points | 11.14 | 10.26 | 4.64 | 3.77 | −1.7% |
| wasm32 points, 8 attributes | 30.03 | 24.88 | 13.11 | 7.96 | −1.9% |
| wasm32 Bright | 3.09 | 2.89 | 2.59 | 2.38 | +1.8% |

For redraws, disable allocation counting, warm up with one render and time
16 more on native or 12 on WASM. Alternate pair order. Report the median
paired change after discarding two of 16 native pairs and three of 14 WASM
pairs. Positive means slower. A fourth case used the 8-attribute grid and
circle-color interpolated linearly from red at p0 = −1 to blue at 10000.
Its paired changes were −1.1% and −2.0% respectively, with 10,000 additional
native allocation calls per redraw. All four native RGBA outputs matched
byte for byte. The small timing differences do not establish general speedups.

### Expression scans

Compile a color or number expression and warm one scan over 64 object
features. Cycle class through a, b and c and set x to (index + 1) / 65.
Use zoom 4.25. Rotate the three builds through each position. Time 200,000
evaluations per sample including setup, discard warmup rounds and report
the median of 15 samples in ns per evaluation. Use a separate native build
with a counting allocator for 10,000 warmed evaluations. The shared variant
stores Arc handles in the prepared zoom palette and clones the selected
handle. Only the first two variants were compared in the renderer.

| Expression | Native baseline / Arc / shared | Node WASM baseline / Arc / shared | Native allocations per 10k |
| --- | --- | --- | --- |
| Linear red to blue by x | 48.01 / 53.36 / 54.96 | 71.52 / 75.83 / 73.30 | 0 / 10000 / 10000 |
| Zoom interpolation of class matches at 0 and 10 | 37.24 / 44.93 / 30.11 | 49.48 / 53.19 / 43.08 | 0 / 10000 / 0 |
| Class match with literal colors | 36.75 / 30.50 / 30.68 | 52.58 / 45.01 / 43.67 | 0 / 0 / 0 |
| Numeric x + 1 | 32.22 / 29.02 / 29.08 | 44.65 / 39.37 / 38.09 | 0 / 0 / 0 |

The prototype is a measurement build. Archive compatibility, the full
public API migration and symbol-heavy real-world styles remain untested.
For local reproduction, unpack the separate value-size-probe.tar.gz into
an empty directory on macOS, run `bash setup.sh "$VM_REPO" "$RENDER_REPO"`
with absolute Git checkout paths containing the revisions above, then
`bash run.sh` with the wasm32-unknown-unknown target installed.

## Final implementation vs `6ce6b8f`

Measured 2026-12-20 on macOS arm64 via `node scripts/bench.ts /tmp/mlvm-work`
(20 alternating pairs, release profile with LTO, comparing `6ce6b8f` against
the adopted `Value::Color(Arc<Color>)` + `Value::Padding(Arc<[f64; 4]>)`
implementation with `PropertyRows` exclusive `Arc<Color>` slot reuse):

- **Layout**: `size_of::<Value>() == size_of::<Option<Value>>() == 24 B` (64-bit) / `16 B` (`wasm32`, verified by compile-time `const` assertion).
- **Native benchmarks (118 metrics)**: 0 metrics met ≥5% and Holm `p ≤ 0.05` (no regressions on `color/interpolate-oklch` / `oklab`).
- **WASM expression benchmarks (152 metrics)**: 42 metrics 5.6%–32.6% faster (including `+simd128/dictionary/match_96/eval` `-32.6%`, `+simd128/dictionary/match_24/eval` `-31.9%`, `+simd128/object/reuse/eval` `-28.0%`, `+simd128/tags/equality/eval` `-13.3%`, `+simd128/tags/global_eq/eval` `-12.3%`, `+simd128/tags/global_filter/eval` `-11.5%`, `+simd128/tags/global_scale/eval` `-11.1%`, `+simd128/tags/step/eval` `-5.8%`); 0 regressions in `+simd128`, 1 informational outlier in `-simd128` (`-simd128/tags/feature_curve/eval` `+13.7%`, `p = 0.047`).
- **Peak WASM linear memory (`evaluate.wasm`)**: `97 → 60` pages (**-38.1%**) on both `-simd128` and `+simd128`.
- **WASM binary size (`styles.wasm`)**:
  - `-simd128`: `612,620 → 610,777 B` gzip-4 (**-1,843 B / -0.30%**), `1,746,617 → 1,740,898 B` raw (**-5,719 B**).
  - `+simd128`: `606,443 → 604,504 B` gzip-4 (**-1,939 B / -0.32%**), `1,725,798 → 1,720,584 B` raw (**-5,214 B**).
