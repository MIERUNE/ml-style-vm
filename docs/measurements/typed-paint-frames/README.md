---
type: Measurement
title: Typed paint in rendered line frames
status: stable
---

# Typed paint in rendered line frames

On 2026-12-23, we compared three ways to deliver line paint to the ml2drender CPU renderer. Every paint value and final pixel matched within each engine and layout. Using direct columns saved at most 1.06% of the median paired time for this 21-frame path. Most of that small difference was also present when columns were filled through `Value`.

This single-layer study left the [paint column prototype](../composite-endpoints.md#direct-vm-output) behind `internal-testing`. See the [four-layer follow-up](#four-road-layers) for the opt-in API. The larger gains measured for packing two zoom endpoints on Americana do not predict the frame cost here. Chicago uses one zoom per draw, a single road layer and f64 arithmetic.

## Results

Times are medians in milliseconds for **all 21 frames** across 120 timed triplets. Each percentage is the median of the 120 within-triplet changes `100 × (candidate / reference − 1)`. Negative means faster. The final column isolates the effect of writing directly when both paths use columns.

| Engine and line geometry | Scan (ms) | Values (ms) | Direct (ms) | Values vs scan | Direct vs scan | Direct vs values |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Native, raw | 10.505 | 10.509 | 10.497 | −0.04% | −0.08% | +0.06% |
| Native, tessellated | 20.882 | 20.741 | 20.715 | −0.59% | −0.81% | −0.03% |
| Wasm SIMD, raw | 12.870 | 12.749 | 12.719 | −0.90% | −1.06% | −0.13% |
| Wasm SIMD, tessellated | 26.454 | 26.255 | 26.192 | −0.67% | −0.85% | −0.16% |

| Engine and line geometry | Direct vs scan, middle 50% | Direct faster than scan | Direct vs values, middle 50% |
| --- | ---: | ---: | ---: |
| Native, raw | −0.75% to +0.57% | 69/120 | −0.75% to +0.61% |
| Native, tessellated | −1.82% to +0.05% | 89/120 | −1.31% to +0.78% |
| Wasm SIMD, raw | −2.12% to +0.02% | 89/120 | −0.96% to +0.76% |
| Wasm SIMD, tessellated | −1.70% to −0.11% | 92/120 | −1.09% to +0.73% |

The middle 50% uses inclusive quartiles of paired changes. Rounds in the same process share runtime state. The direct vs values interval crosses zero in all four cases. The small differences give little reason to prefer a new public API for this workload.

## What runs

The [local renderer patch](renderer.patch) installs a [probe](paint_probe.rs) in both line loops. Each mode consumes the actual ordered geometry rows selected by the renderer after filtering. A new renderer starts each path. All three modes share one binary per target.

- **Scan** consumes each `PropertyScan` row immediately.
- **Values** uses `PaintScan<1>` in `PaintMode::Values` to convert evaluated values into caller-owned f64 columns before drawing.
- **Direct** uses the same columns with `PaintMode::Direct`, allowing the VM to bypass intermediate values when supported.

Each column path writes opacity, width, gap, offset, blur and four premultiplied RGBA channels. It then reads them to build line paint, multiplying color by opacity before conversion to f32. The vectors are resized per tile and reused within one layer draw. The 10,669 rows represent 768,168 bytes of logical column writes per path and the same amount of logical input to drawing. This count excludes initialization, allocation, cache traffic and internal copies.

The [driver](paint_frame.rs) draws a background and Chicago roads on 512 × 512 RGBA frames. Four properties vary by feature. Gap and offset take defaults. Miter limits of 2 and 5 exercise raw and tessellated lines respectively. Compare modes within a layout. The driver checks that only the intended geometry path ran. The view starts at the center of 13/2099/3044 with five stationary frames, then moves east by a quarter tile eight times and zooms from 13 to 15 in eight quarter steps. The source has a maximum zoom of 13. Three tile requests use local MVT data.

An untimed pass compares the feature indices in draw order, geometry path, all nine f64 bit patterns and all RGBA bytes against Scan within each engine and layout. Each mode must issue the same number of requests. The clock starts after file reads and renderer construction and covers view changes, tile requests and delivery, decoding, evaluation, geometry, drawing and the final RGBA output. Timed runs omit trace capture and pixel comparison. This is a single-threaded CPU replay with no network, worker transfer, GPU upload, feature state or transitions.

## Reproduction

The eight CSVs alongside this report contain 30 measured triplets per layout in each of four fresh processes per engine. Each process first checks correctness and warms up with six triplets per layout. All six orders of the three modes occur equally often. The first engine alternates between runs. To check the recorded data with Python 3.9+ from the VM repository root, run the following command.

```sh
python3 docs/measurements/typed-paint-frames/summarize.py
```

To rerun the benchmark, use a local ml2drender checkout containing `1387a0c` and a VM checkout containing `fc0a758`. The [runner](run.sh) extracts only the required files in a fresh temporary directory. It applies the patch there and prints the output directory. Use cached Cargo dependencies, Rust 1.100.1 with the `wasm32-wasip1` target and Node 26.13.0. The measured host ran macOS 26.3 on arm64. Both builds use the Cargo release profile. The [Node WASI runner](replay.mjs) uses SIMD128 with eager optimizing compilation. This test covers the Wasm CPU renderer outside the browser.

Use the Chicago directory from `@mapbox/mvt-fixtures` 4.0.0, containing `13-X-Y.mvt` for X from 2098 through 2102 and Y from 3042 through 3047. The renderer's `scripts/fetch-real-world.py` prepares this fixture in `fixtures/render/real-world/chicago`. With the checkout and fixture available, the replay runs offline.

```sh
renderer=/path/to/ml2drender
sh docs/measurements/typed-paint-frames/run.sh "$renderer" \
    "$renderer/fixtures/render/real-world/chicago"
```

## Four road layers

On 2026-12-23 we repeated the Chicago replay with VM `471d4ff` and the same renderer and toolchain. The [synthetic style](multilayer.rs) draws casing, surface and two filtered overlays. Each pass has data-driven width, blur, opacity and color. The benchmark adapter uses the same writer as the optional [paint column API](../../usage.md#write-typed-paint-columns).

Each 21-frame sequence produced 32,926 paint rows. The column paths wrote and read 2,370,672 bytes of logical payload each way (nine f64 components per row). This excludes allocator traffic and any intermediate copies. Feature order, paint bits and RGBA pixels agreed across all three paths within each engine and layout.

Times are medians in ms for the full sequence. Changes use the same 120 paired observations per row as above. Brackets show the middle 50%.

| Engine and geometry | Scan | Values | Direct | Direct vs scan | Direct faster than scan | Direct vs values |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Native, raw | 35.631 | 35.519 | 35.470 | −0.45% [−1.30%, +0.67%] | 72/120 | −0.01% |
| Native, tessellated | 76.203 | 76.309 | 75.962 | −0.37% [−2.13%, +0.82%] | 68/120 | +0.12% |
| Wasm SIMD, raw | 43.447 | 43.091 | 43.140 | −0.85% [−1.99%, +0.61%] | 80/120 | +0.19% |
| Wasm SIMD, tessellated | 90.315 | 89.796 | 89.841 | −0.53% [−1.55%, +0.28%] | 84/120 | +0.11% |

Every interval includes zero. These results give little reason to switch a streaming CPU renderer solely for frame time. Worker transfer and GPU upload remain unmeasured. Run with the same fixtures as above and the current VM checkout committed at HEAD.

```sh
sh docs/measurements/typed-paint-frames/run.sh "$renderer" \
    "$renderer/fixtures/render/real-world/chicago" multi
```

### Native packing cost

For callers that need f32 buffers, the [Americana comparison](../composite-endpoints.md#run-the-comparison) measures evaluation and packing in µs per tile. We took the median of five process medians with 101 paired rounds each. Packed converts regular scan rows, Typed goes through cached or temporary values and Direct uses the public writer's fast path. All output bits matched.

| Tile | Zoom endpoints | Packed | Typed | Direct | Direct vs packed | Direct vs typed |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| 14/8803/5377 | 1 | 9.12 | 7.75 | 7.21 | −20.7% | −7.0% |
| 14/8803/5377 | 2 | 75.38 | 60.38 | 57.50 | −23.8% | −4.6% |
| 14/14554/6452 | 1 | 9.12 | 7.46 | 7.00 | −23.1% | −6.2% |
| 14/14554/6452 | 2 | 102.33 | 81.92 | 78.00 | −23.9% | −5.0% |

### Wasm size

The styles benchmark does not call the writer. Its size measures the cost of enabling the feature in that build. A renderer linking the writer will have a different size. Each cell gives raw bytes / gzip level 4 bytes.

| Target feature | Base 92af9b2 | Default 471d4ff | With paint-columns |
| --- | ---: | ---: | ---: |
| +simd128 | 1,755,424 / 621,053 | 1,755,424 / 621,054 | 1,759,662 / 626,777 |
| -simd128 | 1,769,437 / 624,724 | 1,769,437 / 624,725 | 1,773,268 / 626,804 |

In each checkout, run for both signs of simd128. Repeat on the new revision with `--features paint-columns`. Measure the styles executable reported by Cargo with Python `len(data)` and `len(gzip.compress(data, 4))`.

```sh
ML_STYLE_BENCH_SAMPLE=1 RUSTFLAGS="-C target-feature=+simd128" \
    cargo +1.100 build --release --offline --locked --bench styles \
    --target wasm32-unknown-unknown --message-format=json
```
