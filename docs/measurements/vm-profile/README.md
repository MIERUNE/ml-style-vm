---
type: Measurement
title: "VM diagnostics and two filter experiments, 2026-12-22"
status: stable
---

# VM diagnostics and two filter experiments, 2026-12-22

Keep both optimizations experimental. A normalized cache saved many short VM
calls on real tiles. A shared two-key scan sped up filtering, with little
change in rendering time. The library keeps the diagnostics behind
`internal-filter-profile`. Neither patch is active in normal builds.

The counter, size and rendering checks use the diagnostics patch on
`926698d`, macOS arm64, Rust 1.100.1 and Node 26.13.0. The isolated
filter timings below are historical and labeled separately. All inputs
are public fixtures. The [Americana style](../../../benches/styles.sha256) has digest
`00d3c260…`. All 129 uncompressed z14 tiles matched the
[ordered manifest](../poi-z14.sha256).

## What the counters measure

`paths --zoom 14` counts expression sites. Inspection replays the compiler
with the current switches and a fresh zoom cache. It reports the first
recorded rejection, including compiler limits and the operator where
lowering stopped. An unsupported operator can have other supported forms.
The prepared backend describes an individual scan before runtime guards.
Layer visibility, fusion and memoization affect how often it actually runs.

| Americana, 384 layers | VM | Label | Tree | Of which camera only |
|---|---:|---:|---:|---:|
| Filter | 377 | 0 | 1 | 0 |
| Paint | 722 | 0 | 229 | 228 |
| Layout | 241 | 3 | 45 | 15 |

The backend totals at z14 were unchanged from initial compilation. The
remaining filter and one paint expression stopped at `match`. Of the 30
other layout sites, 28 were unsupported labels. A camera-only expression
can be evaluated once per layer, so these counts overstate per-feature work.

The dynamic counters cover actual bytecode calls, opcodes, guards, nonfinite
results, zoom-specialized scalar attempts and label calls, and cache probes and hits.
A guard may return early without a `Bail` instruction. Subtracting `Return`
and `ReturnMask` from calls counts these exits too. A string hit bypasses
the function body. A property tag hit skips property evaluation, which
could otherwise use another cache. Adding both hit counts would overstate
the number of VM calls saved. Use separate builds for timings.

## Normalized two-input cache

The [trial](normalized.patch) caches successful fused masks after the input
frame has been filled. It requires tagged properties, a worker-local binding,
two frame inputs and string literals. The 32 direct-mapped entries compare
both tags and both payload bit patterns. This distinguishes signed zeros
and shares the encoded ID for unlisted strings. A collision replaces an
entry only after successful evaluation. Each active table costs 768 bytes
plus an optional pointer in each dictionary binding.

The cold `filters` benchmark built a fresh matcher per source layer and
tile. All ordered result lists agreed with scalar evaluation. Across
336,483 matcher inputs there were 15,704 hits in 16,279 probes. Neither
build recorded guard failures or nonfinite VM results.

| Scope | Calls before | Calls after | Instructions before | Instructions after |
|---|---:|---:|---:|---:|
| All real tiles | 131,281 | 115,577 | 2,361,025 | 2,312,581 |
| POI subset | 15,212 | 282 | 45,709 | 919 |
| Synthetic names, cold | 512 | 17 | 12,526 | 402 |
| Synthetic names, warm | 416 | 8 | 10,192 | 196 |

POI accounted for 14,930 hits, saving three instructions per hit on average.
Overall the call count fell 12.0% and the instruction count fell 2.1%.
The existing low-cardinality roads cache already reduced the warm VM count
to zero. The synthetic names case has 512 labels but only eight ranks and
many labels map to the same unlisted ID.

The `Equal` opcode alone accounted for 1,480,735 of the 2,361,025
instructions in the control. The histogram measures frequency. It
cannot tell us how much time the comparisons take.

## Two-key scan and renderer

The [two-key patch](two-key.patch) adapts the [earlier trial](../poi-traversal.md)
to borrowed inputs and the current matcher. It requires two property keys,
two to four unique rules, at most four rows and a required string equality.
It still builds the regular matcher, holds extra expression references and
uses an 8 KiB temporary table per eligible scan. A mixed dictionary falls
back to the ordinary scan. The reported trial is the unsampled path.

The [earlier filter timings](timing.csv) came from a working tree at
`a37ccb9` with additional local compiler and batch changes. They are
exploratory. They do not measure the effect of adding diagnostics or
predict timing on the current revision. The two-key trial rotated the
control, raw and sampled modes, discarding 15 warmup passes and using
33 measured passes. The two-key trial below summarizes three processes.
POI had 216,176 features and 4,322 hits on 128 tiles. The normalized
cache used the unmodified traversal's `base` output from six alternating
process pairs. One native pair had a +60% outlier. Each cell shows the
median paired change in filter time.

| Experiment | Scope | Native | Wasm +SIMD |
|---|---|---:|---:|
| Two-key | POI | −30.1% | −29.1% |
| Two-key | All filters | −17.0% | −16.3% |
| Normalized | POI | +4.0% | −2.6% |
| Normalized | All filters | +3.4% | −2.5% |

The [renderer probe](frame.rs) used `ml2drender` at `c7a397f` with local
vector tiles, glyphs and sprites. It omits DEM layers. Each round used two
fresh renderers with alternating order per frame. The path starts with a
512×512 untiled view at 14/8801/5374, repeats it four times, pans east
eight times by 0.375 tiles, then zooms eight times by 0.25 to z16.
Preparation and rendering are timed. Construction, file I/O and pixel
comparison are excluded.

A separate instrumented round on each engine saw **12 successful scans
on six of 21 frames**, covering 17,770 of 26,028 matcher inputs. The
remaining frames never used the trial. In the final timing run all 420
RGBA pairs per engine matched byte for byte. Each change is the median
of 20 paired ratios of total time for a round. The individual time columns
are independent medians. See the [paired measurements](timing.csv).

| Engine | Baseline ms | Trial ms | Paired change | Faster rounds |
|---|---:|---:|---:|---:|
| Native | 90.77 | 91.10 | −0.40% | 14/20 |
| Wasm +SIMD | 97.85 | 98.01 | +0.26% | 8/20 |

The table includes all 21 views, measured after the test suite finished.
A preliminary pass during testing gave +1.71% on native and +0.97% on
Wasm. Results on this path do not establish a repeatable rendering benefit.

## Wasm size

Each cell is bytes after `gzip -n -4`. Each benchmark is a separate
binary. The baseline is `926698d`. The comparison adds the diagnostic
code with the feature disabled. Each uncompressed file grew by 10 bytes.

| Benchmark | SIMD | Before | After | Change |
|---|---|---:|---:|---:|
| tiles | off | 588,987 | 588,984 | −3 |
| tiles | on | 583,957 | 583,987 | +30 |
| styles | off | 614,291 | 614,292 | +1 |
| styles | on | 609,266 | 609,261 | −5 |

## Reproduce

Use independent disposable trees with the same lockfile. Set `STYLES`
and `TILES` as in the [traversal instructions](../poi-traversal.md#reproduction).
In Bash, from the evaluator root, run the following diagnostics.

```bash
manifest="$PWD/docs/measurements/poi-z14.sha256"
(cd "$TILES" && shasum -a 256 -c "$manifest") || exit 1
tiles=()
while read -r hash file; do tiles+=("$TILES/$file"); done < "$manifest"
style="$STYLES/americana.json"
cargo run --locked --offline --features internal-filter-profile --example paths -- --zoom 14 "$style"
cargo bench --locked --offline --features internal-filter-profile --bench tiles
for tile in "${tiles[@]}"; do
    cargo bench --locked --offline --features internal-filter-profile --bench filters -- \
        --mvt 14 openmaptiles "$tile" "$style"
done
```

In a fresh copy apply `git apply docs/measurements/vm-profile/normalized.patch`
and repeat the counts. For size use `ML_STYLE_BENCH_SAMPLE=1`,
`RUSTFLAGS="-C target-feature=-simd128"` and then
`RUSTFLAGS="-C target-feature=+simd128"` with the
`cargo build --offline --locked --release --target wasm32-unknown-unknown --bench tiles --bench styles --message-format=json`
command on both revisions. Compress each reported executable separately.

In another copy apply `git apply docs/measurements/vm-profile/two-key.patch`.
For each version, use the same tile array and style as above.

```bash
cargo bench --offline --locked --bench traversal -- "$style" "${tiles[@]}"
CARGO_NET_OFFLINE=true node --no-liftoff --no-wasm-lazy-compilation benches/traversal.ts "$style" "${tiles[@]}"
```

For rendering, place the two-key tree at `$WORK/vm` and an empty directory
at `$WORK/renderer`. Set `RENDERER` to a local ml2drender checkout. The
`ASSETS` directory contains `americana.json` and the local resources by URL
with query and fragment omitted, slashes replaced by `%2F` and spaces by
`%20`. The [host](frame.mjs) reads local files only.

```bash
d="$WORK/vm/docs/measurements/vm-profile"
git -C "$RENDERER" archive c7a397f Cargo.toml Cargo.lock crates/core/Cargo.toml crates/core/src \
    | tar -x -C "$WORK/renderer"
cd "$WORK/renderer"
git apply "$d/renderer.patch"
cp -n "$d/frame.rs" crates/core/src/probe.rs
cargo metadata --offline --format-version 1 > /dev/null
cargo build --offline --locked --release --bin frame
target/release/frame "$ASSETS" 20
RUSTFLAGS="-C target-feature=+simd128" cargo build --offline --locked --release \
    --lib --target wasm32-unknown-unknown
node --no-liftoff --no-wasm-lazy-compilation "$d/frame.mjs" \
    target/wasm32-unknown-unknown/release/ml2drender.wasm "$ASSETS" 20
```

For coverage add `--features trace` to both builds and run one round.
Output fields are round, frame, mode (0 baseline, 1 trial), preparation
ms, drawing ms, matcher inputs, successful trial scans and trial inputs.
