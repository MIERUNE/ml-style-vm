---
type: Measurement
title: Interpolated colors in typed paint columns
status: draft
---

# Interpolated colors in typed paint columns

How much time does a prepared `PaintScan` spend writing a continuous color ramp and constant opacity for 100,000 features? Unlike a discrete [palette edit](paint-recolor.md), each numeric input can produce a different color. The consumer needs all four premultiplied channels at f64 precision.

A scan with one unshared color interpolation, literal color stops and only literal companions can sample the existing `ColorRamp` directly. Each sample checks the previous interval before searching for another one. A property read on a batch starting with dictionary tags keeps the existing dictionary cache. The first row only selects a strategy, so a batch may mix object and dictionary inputs. Computed inputs, assertions with fallback expressions and additional dynamic properties keep the general evaluator.

## Workload

The [driver](interpolate-paint.rs) times only writing two preallocated columns at zoom 12. It excludes feature construction, compilation, preparing the scan, transferring results and drawing a frame. After timing, it checks every color component bit for bit against scalar property evaluation and verifies every opacity. All inputs are in ascending order except the repeating dictionary case. These results do not predict interval reuse for randomly ordered values.

The two-stop cases interpolate linearly from 0 to 100,000. The five-stop case adds stops at 20,000, 50,000 and 80,000. The dictionary uses eight values across one shared tag table. The computed control uses `["+", 1, ["id"]]`.

## Results

These are milliseconds of CPU time on the calling thread, measured with `CLOCK_THREAD_CPUTIME_ID` on native and `process.threadCpuUsage()` on Node. The machine was under heavy load and elapsed times were noisy. CPU time excludes scheduling delays but can still vary with system load. Compare the paired changes within each target. No browser, GPU or end-to-end speedup was measured.

| Input | Native 0.2.3 | Native candidate | Paired change | Wasm SIMD 0.2.3 | Wasm SIMD candidate | Paired change |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Feature ID | 3.319 | 1.111 | −66.3% | 7.037 | 2.355 | −66.7% |
| Object property | 3.445 | 1.717 | −50.5% | 6.723 | 2.847 | −56.2% |
| Repeating dictionary | 1.659 | 1.478 | −10.7% | 2.556 | 2.439 | −9.5% |
| Feature ID, five stops | 4.106 | 1.144 | −72.5% | 8.123 | 2.334 | −71.8% |
| Computed input | 3.600 | 3.350 | −6.8% | 7.191 | 6.946 | −4.4% |

The dictionary and computed cases on Wasm did not clear the reporting thresholds. All other changes did. An earlier version used a peekable iterator throughout the general loop and cloned the literal opacity per row. Those two Wasm controls regressed by 15.8% and 13.7%. Reading the first row once and borrowing literal values in the general loop removed the observed penalty. The controls still use ordinary expression evaluation.

A second run with the executable arguments reversed gave the same three clear improvements on Wasm. The median times for ID, object property and five-stop interpolation were 6.966, 6.664 and 7.849 ms on 0.2.3 and 2.374, 2.760 and 2.368 ms on the candidate. Neither Wasm control cleared the thresholds in that run either. The native results again met both thresholds for all five cases.

All column checks passed. Both Wasm modules reached 350 linear memory pages. The standalone Wasm module changed from 1,214,554 to 1,212,687 bytes before compression and from 440,228 to 440,624 bytes with `gzip -n -4` (+396 bytes). As a separate size control, the existing `styles` module went from 580,619 to 576,108 compressed bytes. It does not exercise this column write, so its variation is not evidence of a saving. To repeat that control, run the following command in each checkout.

```sh
node --input-type=module -e "import {build,wasmSizes} from './scripts/bench.ts'; console.log(wasmSizes(build(process.cwd(),'+simd128',false,['styles'])[0]))"
```

## Reproduction

Run from the candidate checkout on arm64 macOS with Rust 1.100.1, the `wasm32-unknown-unknown` target and Node 26.13.0. Use the same [runner](interpolate-paint.mjs) and driver for both builds. This standalone package uses release LTO and default VM features. The recorded runs resolved `serde_json` 1.0.157 and `indexmap` 2.15.0.

```sh
mkdir -p target
work=$(mktemp -d "$PWD/target/paint.XXXXXXXX")
mkdir "$work/baseline" "$work/probe"
git archive v0.2.3 -- Cargo.toml Cargo.lock src reference cli examples benches tests/support | tar -x -C "$work/baseline"
for vm in "$work/baseline" "$PWD"; do
    cat > "$work/probe/Cargo.toml" <<EOF
[workspace]
[package]
name = "interpolate"
version = "0.1.0"
edition = "2024"
[dependencies]
ml-style-vm = { path = "$vm" }
serde_json = "1"
[target.'cfg(not(target_arch = "wasm32"))'.dependencies]
libc = "0.2"
[[bin]]
name = "interpolate"
path = "$PWD/docs/measurements/interpolate-paint.rs"
[profile.release]
lto = true
EOF
    cargo build --release --manifest-path "$work/probe/Cargo.toml" --target-dir "$work/build"
    RUSTFLAGS='-C target-feature=+simd128' cargo build --locked --release --manifest-path "$work/probe/Cargo.toml" --target-dir "$work/build" --target wasm32-unknown-unknown
    name=before
    if [ "$vm" = "$PWD" ]; then name=after; fi
    cp "$work/build/release/interpolate" "$work/$name"
    cp "$work/build/wasm32-unknown-unknown/release/interpolate.wasm" "$work/$name.wasm"
done
node docs/measurements/interpolate-paint.mjs "$work/before" "$work/after"
```

Each process or fresh Wasm instance discards two writes and reports the median of nine timed writes per case. After one warm-up pair, the runner alternates revision order across 20 pairs and reports the median time for each revision and the median paired percentage change. It applies the [benchmark thresholds](../benchmarks.md) separately to the five cases on each target.

## Separate check of native numeric curves

The repository's `evaluate` benchmark uses scalar numeric expressions for `feature_curve` and `curve`. The former computes an input from `rank` and the latter interpolates zoom-dependent expressions. Neither writes paint columns. In a separate release comparison of v0.2.2 and v0.2.3 on the same machine, `object/feature_curve/eval` went from 38.15 to 43.50 ns and `object/curve/eval` went from 59.03 to 65.23 ns. Median paired increases were 17.2% and 8.7% over 20 pairs. The set of affected cases varied with the build profile and other machine activity. The cause remains open. This optimization does not address either numeric expression.

To repeat that comparison, use two clean release checkouts and the runner below from the candidate repository. Set `BEFORE` and `AFTER` to the absolute paths of the two checkouts. Repeat with `CARGO_PROFILE_RELEASE_LTO=false` to check sensitivity to the release profile.

```sh
node --input-type=module <<'JS'
import {execFileSync} from 'node:child_process';
import {build, measurePairs, parse, timingTable} from './scripts/bench.ts';
const run = root => {
    const [path] = build(root, 'default', false, ['evaluate']);
    return () => ({times: parse(execFileSync(path, ['--bench'], {encoding: 'utf8'})), pages: 0});
};
const {results} = measurePairs('native', run(process.env.BEFORE), run(process.env.AFTER));
console.log(timingTable(results, '0.2.2', '0.2.3', 'evaluate').lines.join('\n'));
JS
```
