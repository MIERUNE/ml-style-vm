---
type: Measurement
title: "Seven-attribute line paint cache, 2026-12-22"
status: stable
---

# Seven-attribute line paint cache, 2026-12-22

Some Americana line layers read seven attributes across opacity, width
and color. With a six-slot key, repeating the same combination still
evaluated the whole row. One more slot raised the line paint hit rate
from 40.7% to 85.0% and roughly halved the CPU time for this stage.
The effect over 21 complete frames was too small to separate reliably
from run-to-run variation.

The [change](seven.patch) applies to eligible property scans. A key is
local to a scan and a tag dictionary. Each missing attribute maps to
zero and each present attribute to its value index plus one. Eight-key
plans still skip the cache. The limit stays at 64 rows, with probing
disabled after 16 cached rows without a hit. The raw key grows from 24
to 28 bytes for all cached rows, before alignment. Newly eligible scans
can also retain values. Retained heap was not measured.

## Renderer replay

The [probe](probe.rs) captures the renderer's line paint selections,
feature order, zooms, scan boundaries and tile changes on the
[Americana path](../../../measurements/vm-profile/README.md). Both builds produced identical
bytes on each engine for 21 RGBA frames and 16,913 line paint rows.
Each row contains five numbers and four premultiplied color channels.

The [driver](compare.py) alternates which build runs first, discards six
warmup pairs and keeps 30 [pairs](timing.csv). Each paint sample averages
eight passes over the captured inputs. A frames sample covers the full
path once, including view changes, resource requests, resource delivery
and rendering. Both exclude renderer construction and file reads.
Times are independent medians in milliseconds of thread CPU time.
Change and the middle 50% summarize the paired ratios.

| Engine | Work | Six | Seven | Change | Middle 50% | Faster pairs |
| --- | --- | ---: | ---: | ---: | ---: | ---: |
| Native | Line paint | 2.4235 | 1.1548 | −52.57% | −53.38% to −51.88% | 30/30 |
| Native | 21 frames | 89.8155 | 88.4966 | −1.19% | −2.67% to +0.33% | 19/30 |
| Wasm +SIMD | Line paint | 3.2416 | 1.5767 | −51.33% | −53.02% to −49.80% | 30/30 |
| Wasm +SIMD | 21 frames | 101.7765 | 99.1445 | −1.76% | −3.29% to +1.07% | 21/30 |

Separate native trace builds counted these operations with zero VM
bailouts. The isolated replay runs after capture, so the two workloads
are separate observations. Instruction counts refer to VM bytecode.

| Work | Slots | Requests | Hits | VM calls | Instructions |
| --- | ---: | ---: | ---: | ---: | ---: |
| Line paint | 6 | 16,913 | 6,876 | 28,418 | 377,996 |
| Line paint | 7 | 16,913 | 14,376 | 5,918 | 81,860 |
| 21 frames | 6 | 18,120 | 6,876 | 40,134 | 559,423 |
| 21 frames | 7 | 18,120 | 14,376 | 17,634 | 263,287 |

## Controls and Wasm size

The [control driver](controls.mjs) sums the four paint phases in the
two-key Wasm tiles benchmark. For repeating roads, median paired time
changed by −9.93% with [SIMD](controls-simd.csv) and −11.68% with
[scalar Wasm](controls-scalar.csv). Unique names showed no clear change
(−1.22% and +0.20%). These controls exercise the wider key on plans that
already qualified. Code layout can also affect the timings.

Timings and controls use VM `12b332c`. We repeated the size check on
`f2565a3` after the script support change landed. Each row compares the
same base with and without the extra slot. Sizes are gzip bytes at level 4.

| SIMD | Benchmark | Six on 12b332c | Seven | Six on f2565a3 | Seven | Delta on f2565a3 |
| --- | --- | ---: | ---: | ---: | ---: | ---: |
| Off | tiles | 588,991 | 589,120 | 590,119 | 590,228 | +109 |
| Off | styles | 614,297 | 614,310 | 614,506 | 614,545 | +39 |
| On | tiles | 583,983 | 584,132 | 587,777 | 587,877 | +100 |
| On | styles | 609,238 | 609,311 | 610,776 | 610,883 | +107 |

## Reproduction

The run used macOS arm64, Rust 1.100.1 and Node 26.13.0. Native uses
`CLOCK_THREAD_CPUTIME_ID` and Node uses `process.threadCpuUsage()`.
From the VM repository root, set `RENDERER` to the absolute path of a
local ml2drender checkout containing `c7a397f` and `ASSETS` to the directory
with the [cached Americana assets](../../../measurements/cold-bind/assets.sha256). Install
the `wasm32-unknown-unknown` target and cache Cargo dependencies.
The [script](run.sh) checks asset hashes, extracts the pinned revisions to
a fresh directory, patches the host and builds both variants. It prints
the directory containing the timing CSV, binaries and trace logs.

```sh
probe="$PWD/docs/render/integration/line-paint-cache"
bash "$probe/run.sh" "$RENDERER" "$ASSETS"
```

### Wasm size and controls

These checks use synthetic inputs and need no renderer or cached tiles.
Start from the VM repository root. The first run uses `12b332c`. To
repeat the second size comparison, change `revision` to `f2565a3` and
run the block again in a fresh temporary directory.

```sh
set -eu
revision=12b332c
work=$(mktemp -d)
for variant in six seven; do
    git archive --prefix="$variant/" "$revision" | tar -xf - -C "$work"
done
git -C "$work/seven" apply "$PWD/docs/render/integration/line-paint-cache/seven.patch"

CARGO_NET_OFFLINE=true node --input-type=module - "$work/six" "$work/seven" <<'JS'
import {execFileSync} from 'node:child_process';
import {build, wasmSizes} from './scripts/bench.ts';
for (const mode of ['-simd128', '+simd128']) {
    const tiles = process.argv.slice(2).map(dir => {
        const [tile, style] = build(dir, mode, false, ['tiles', 'styles']);
        console.log(dir, mode, {tiles: wasmSizes(tile), styles: wasmSizes(style)});
        return tile;
    });
    execFileSync(process.execPath, ['--no-liftoff', '--no-wasm-lazy-compilation',
        'docs/render/integration/line-paint-cache/controls.mjs', ...tiles], {stdio: 'inherit'});
}
JS
```

The [benchmark helpers](../../../../scripts/bench.ts) read Cargo's executable
paths and report raw and `gzip -n -4` sizes in bytes. For each SIMD mode the
[control](controls.mjs) receives the six-slot and seven-slot tile binaries
in that order.
