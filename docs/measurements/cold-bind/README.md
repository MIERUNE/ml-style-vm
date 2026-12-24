---
type: Measurement
title: "Cold filter binding, 2026-12-22"
status: stable
---

# Cold filter binding, 2026-12-22

Americana's z14 transportation filters contain 205 occurrences of a
nine-item `in` list. Lowering each item to a type test and an equality
comparison builds substantial IR before shared predicates can be factored.
Using the existing string ID table from eight items reduced cold binding
time by about 29% on native and 35% on Wasm in this replay.

The [change](lookup.patch) affects string membership lists of 8–15 items.
`index-of` keeps its 16-item threshold. Both paths still require an
all-string list, at most 64 items and room in the 256-ID budget.
A table stores one result per ID through the highest ID it needs. Sparse
IDs can cost extra memory, up to 2 KiB of outputs per table. Retained
heap and whole-frame latency were not measured.

## Renderer replay

The [probe](probe.rs) records interval misses and matcher inputs on the
[21-view Americana path](../vm-profile/README.md). The first view at z14
compiled nine intervals for 304 filters. Entering z15 compiled two for
294 filters. Together these account for 598 of 604 constraint analyses.

Cold binding times `FilterPlan::scan` on fresh plans for the recorded
filter sets. Parsing, layer selection and plan construction and destruction
are outside the timer. Warm matching replays all 117 batches on the
previously bound matchers, including scan creation and result allocation
and release. Each [thread CPU sample](timing.csv) averages 12 passes.
The [driver](paired.py) alternates the first variant, discards six warmup
pairs and keeps 40. Times are independent medians in milliseconds. Change
and the middle 50% summarize the paired ratios.

| Engine | Work | Original | Lookup | Change | Middle 50% | Faster pairs |
| --- | --- | ---: | ---: | ---: | ---: | ---: |
| Native | Bind z14 | 1.1339 | 0.8075 | −28.71% | −30.12% to −26.75% | 40/40 |
| Native | Bind z15 | 1.1234 | 0.7945 | −29.10% | −30.73% to −28.01% | 40/40 |
| Native | Warm matching | 1.0338 | 0.9962 | −3.83% | −6.22% to −1.18% | 33/40 |
| Wasm +SIMD | Bind z14 | 1.9628 | 1.2813 | −34.66% | −35.58% to −32.96% | 40/40 |
| Wasm +SIMD | Bind z15 | 1.9513 | 1.2740 | −35.07% | −35.86% to −33.28% | 40/40 |
| Wasm +SIMD | Warm matching | 1.0962 | 1.0385 | −5.50% | −7.31% to −3.24% | 37/40 |

On each engine the builds produced byte-identical RGBA images for all
21 frames. The warm replay covered 26,028 input rows. The lengths and
ordered feature indices of all 7,878 result lists matched, with 8,594 hits.

Separate native trace builds counted work during the renderer path after
renderer construction. IR nodes count calls to `Arena::push`, including
discarded work. Both builds executed 56,805 fused filter evaluations.

| Counter | Original | Lookup |
| --- | ---: | ---: |
| IR nodes created | 136,374 | 71,906 |
| Filter batches executed | 5,603 | 5,150 |
| VM calls | 40,587 | 40,134 |
| Style VM instructions executed | 582,789 | 559,423 |
| VM guard exits | 0 | 0 |

## Single tile

The [stock filter benchmark](../../../benches/filters.rs) checked every
match on z14/8801/5374 against scalar evaluation, with 1,086 hits across
source layers. The transportation layer had 553 features and 311 style
layers. The table shows elapsed microseconds for transportation over
[ten alternating process pairs](tile.csv). Each process took the median
of 61 samples after 80 warmups. Change is the median of paired ratios.

| Engine | Work | Original | Lookup | Change |
| --- | --- | ---: | ---: | ---: |
| Native | Bind | 1,089.0 | 774.2 | −28.58% |
| Native | First match | 112.3 | 97.4 | −14.63% |
| Wasm +SIMD | Bind | 1,791.8 | 1,144.3 | −36.64% |
| Wasm +SIMD | First match | 150.6 | 120.5 | −18.39% |

## Wasm size

Release benchmark binaries without probes, in bytes after `gzip -n -4`.
The raw binaries grew by 20 bytes in each comparison.

| Benchmark | SIMD | Original | Lookup | Change |
| --- | --- | ---: | ---: | ---: |
| tiles | off | 588,981 | 588,991 | +10 |
| tiles | on | 583,978 | 583,983 | +5 |
| styles | off | 614,287 | 614,297 | +10 |
| styles | on | 609,235 | 609,238 | +3 |

## Reproduce

Recorded on macOS arm64 with Rust 1.100.1 and Node 26.13.0. The
[runner](run.sh) exports ml-style-vm `239a813` and ml2drender `c7a397f`
from local checkouts. It applies the [capture hooks](capture.patch)
and [host changes](host.patch) to both variants. It uses the Rust Wasm
target, cached Cargo dependencies and [local assets](assets.sha256).
Asset filenames omit query strings and fragments, with slashes encoded
as `%2F` and spaces as `%20`. The temporary directory contains the
timing CSV and both trace logs. From the VM repository root, set
`RENDERER` to the absolute path of the ml2drender checkout and `ASSETS`
to the absolute path of the cache directory.

```bash
bash docs/measurements/cold-bind/run.sh "$RENDERER" "$ASSETS"
```

### Prepare the two VM revisions

The tile and size checks run without ml2drender. From the VM repository
root, export the measured revision twice. Apply only the
[lookup patch](lookup.patch) to the second copy. Keep the same shell
open for the checks below.

```sh
set -eu
PROBE="$PWD/docs/measurements/cold-bind"
work=$(mktemp -d)
for variant in original lookup; do
    git archive --prefix="$variant/" 239a813 | tar -xf - -C "$work"
done
git -C "$work/lookup" apply "$PROBE/lookup.patch"
```

### Run the single-tile comparison

Use the `ASSETS` directory above and `jq` to read the Wasm executable
path from Cargo. The native and Wasm runs use the same zoom-14 tile.

```bash
TILE="$ASSETS/https:%2F%2Ftiles.openstreetmap.us%2Fvector%2Fopenmaptiles%2F14%2F8801%2F5374.mvt"
for variant in original lookup; do
    (
        cd "$work/$variant"
        export CARGO_TARGET_DIR="$PWD/target"
        cargo bench --offline --locked --features internal-testing --bench filters -- \
            --mvt 14 openmaptiles "$TILE" "$ASSETS/americana.json"
        RUSTFLAGS="-C target-feature=+simd128" cargo build --offline --locked --release \
            --features internal-testing --target wasm32-unknown-unknown --bench filters \
            --message-format=json > filters.jsonl
        wasm=$(jq -r 'select(.target.name == "filters" and .executable) | .executable' filters.jsonl)
        node --no-liftoff --no-wasm-lazy-compilation "$PROBE/filters.mjs" \
            "$wasm" "$ASSETS/americana.json" "$TILE"
    )
done
```

### Compare Wasm sizes

Use the [two exports](#prepare-the-two-vm-revisions) without any renderer
hooks. This check needs no style or tile files. The
[benchmark helpers](../../../scripts/bench.ts) enable `ML_STYLE_BENCH_SAMPLE=1`
and report raw and `gzip -n -4` sizes in bytes.

```sh
CARGO_NET_OFFLINE=true node --input-type=module - "$work/original" "$work/lookup" <<'JS'
import {build, wasmSizes} from './scripts/bench.ts';
for (const mode of ['-simd128', '+simd128']) {
    for (const dir of process.argv.slice(2)) {
        const [tiles, styles] = build(dir, mode, false, ['tiles', 'styles']);
        console.log(dir, mode, {tiles: wasmSizes(tiles), styles: wasmSizes(styles)});
    }
}
JS
```
