# Decoded tile evaluation, 2026-12-20

The original tables below used the harness in `25a65d8`. See the
[revised measurements](#revised-output-consumption) for the current runner.

Prototype on 2eeec0f, macOS arm64, Rust 1.100, Node 26.13.0,
V8 14.6.202.34-node.40, MapLibre Style Spec 27.6.0. One process per row pair.
Times are medians in ms/tile. Speedup is the median of paired total ratios.
Independent medians need not add up or divide to the reported ratio.

| Style and tile | Engine | Filter | Property | Total | Speedup |
|---|---|---:|---:|---:|---:|
| Americana 14/8803/5377 | GL JS | 10.661 | 0.778 | 11.418 | |
| | Wasm SIMD | 2.153 | 0.336 | 2.504 | 4.560× |
| Americana 14/14554/6452 | GL JS | 15.582 | 1.077 | 17.183 | |
| | Wasm SIMD | 2.423 | 0.494 | 2.965 | 4.835× |
| Liberty subset 14/8803/5377 | GL JS | 0.870 | 0.015 | 0.884 | |
| | Wasm SIMD | 0.133 | 0.019 | 0.153 | 5.942× |

Filtering accounted for most of the difference. GL JS evaluated properties
faster on the Liberty subset, which has no symbol layers. Americana triggered
GL JS fallback warnings on missing attributes in filters and labels. The
returned values agreed, but the cost of those paths can affect the comparison.

## Scope

The harness uses the GL JS evaluator APIs, with its own scheduling. It measures
style evaluation only. Source, source-layer, integer zoom range and static
visibility select layers before timing. Rust decodes uncompressed MVT into
TagTable-backed features and supplies the same attributes, geometry type and
ID to JS as objects before measurement. Geometry commands, decoding, style
compilation, per-feature JS/Wasm calls, shaping, placement and drawing are
excluded. Geometry-dependent filters and global state are unsupported.

JS runs featureFilter once per distinct serialized filter per source-layer
and feature. Rust uses Matcher, rebuilt outside each timed pass to prevent
reuse of results from the previous pass on the identical tile. Both collect
ordered feature indices. Property timing includes output consumption and
match list cleanup on Wasm. Wasm property time also includes creating and
dropping PropertyScan instances, including zoom specialization, buffer allocation
and fresh row caches. Dynamic scans are created only for nonempty plans with
matches. Moving setup outside timing would require preparing unused dynamic
scans or assuming prior knowledge of matches. Compare typed output paths with
the same scan lifetime or report setup separately. Only explicit numeric, color and formatted paint/layout
properties are selected. Constant and camera expressions run once per layer
per tile. Source and composite expressions run on matches using
normalizePropertyExpression and PropertyPlan respectively.

Preflight compares every layer's ordered indices and each selected value,
including formatted sections and premultiplied RGBA. Numeric tolerance is
1e-8 times max(1, abs(a), abs(b)). The three workloads verified 808, 1,237
and 1,106 matches and 2,988, 3,782 and 324 outputs respectively.
Each process alternates order for 80 warmup pairs and 61 timed pairs.
A separate first-tile run with Node's `--trace-wasm-compilation-times`
logged 232 TurboFan compilations. Tier completion for every function was
not verified. See [remaining validation](../issues/renderer-benchmark.md).

## Reproduction

Use Node 26, the Rust wasm32-unknown-unknown target, and local files.
Set STYLES and TILES to directories containing the snapshots below.

```sh
deps=$(mktemp -d)
npm install --prefix "$deps" --ignore-scripts @maplibre/maplibre-gl-style-spec@27.6.0
spec="$deps/node_modules/@maplibre/maplibre-gl-style-spec"
export RUSTUP_TOOLCHAIN=1.100
for tile in 14-8803-5377 14-14554-6452; do
    node benches/renderer.ts "$spec" "$STYLES/americana.json" openmaptiles 14 "$TILES/$tile.mvt"
done
node benches/renderer.ts "$spec" "$STYLES/liberty.json" openmaptiles 14 "$TILES/14-8803-5377.mvt"
```

Americana matches benches/styles.sha256. The local Liberty subset differs.
Tile snapshots came from the local cache of tiles.openstreetmap.us/vector/openmaptiles/{z}/{x}/{y}.mvt.
Files are not bundled. SHA-256 digests follow.

```text
00d3c2602a5cd452838eb17bd0c562a46591798075bfa17ce12f921a6711180e  americana.json
7ddf69873a14804885b2081286473efce906d90d6c768272ba5ac379c2204853  liberty.json
e60d53e3f20db4bb2278230761b34bc30ea9a36814660d1f8d807210ee2df00f  14-8803-5377.mvt
7e15f100f89a595f47d0ec51e9ac585b3ec5f94c97152ddc7f1d8c216b9bc355  14-14554-6452.mvt
```

## Matcher dispatch comparison, 2026-12-20

Compared 0993c6e (A) with 5b34bf8 (B) using the same renderer harness and
inputs above. For reproduction, use the same benchmark files, Cargo bench
declaration and build helper on both revisions. Run the three commands above
in order in separate Node processes for each revision, in order AB, BA, AB.
Each process retains the 80 warmup and 61 measured pairs described above.
The inventory counter was added after this comparison and checked in separate runs.

Wasm filter medians in ms/tile for each process, in pair order:

| Workload | A | B | Median paired change |
|---|---|---|---:|
| Americana 14/8803/5377 | 1.990, 2.112, 2.045 | 2.077, 2.064, 2.051 | +0.3% |
| Americana 14/14554/6452 | 2.088, 2.052, 2.099 | 2.103, 2.070, 2.174 | +0.9% |
| Liberty subset 14/8803/5377 | 0.117, 0.118, 0.118 | 0.111, 0.115, 0.143 | −2.5% |

Positive means slower. Changes use the displayed millisecond precision.
Three process pairs show no consistent speedup across workloads. In particular
the last Liberty pair was 21% slower. These aggregate timings do not identify
which source layers used the new dictionary dispatch path.

On 5b34bf8, medians across three processes, with speedup aggregated from
each process's paired ratios:

| Workload | GL JS total ms/tile | Wasm total ms/tile | Speedup |
|---|---:|---:|---:|
| Americana 14/8803/5377 | 10.925 | 2.385 | 4.603× |
| Americana 14/14554/6452 | 11.617 | 2.535 | 4.688× |
| Liberty subset 14/8803/5377 | 0.877 | 0.131 | 6.677× |

### Typed output workload

The runner reports dynamicOutputs during result verification, counting actual
serialized output types after filtering, excluding fixed properties. These are
logical output counts. Memoization and fallback affect the number of VM calls.

| Workload | Number | Color | Formatted | String |
|---|---:|---:|---:|---:|
| Americana 14/8803/5377 | 1760 | 480 | 98 | 12 |
| Americana 14/14554/6452 | 2356 | 565 | 202 | 20 |
| Liberty subset 14/8803/5377 | 170 | 0 | 0 | 0 |

## Revised output consumption

With the same library sources as 5b34bf8, the updated runner skips empty fixed
plans. JS writes all property results into a reusable array during timing.
After each pass, including warmup, it checks the count and compares every
result with the Wasm preflight values. Rust consumes each result slice with
black_box. The JS comparator accepts matching NaNs and signed zeros and
restricts the tolerance test to finite numbers. The JSON transport maps
nonfinite Rust numbers to null, so fixtures requiring nonfinite numeric
outputs are outside the supported comparison.

Repeat the three reproduction commands above in order three times, using
a fresh Node process each time. Each engine cell lists median filter /
property / total ms per tile. Speedup uses paired total times within a process.

| Workload | Run | GL JS | Wasm SIMD | Speedup |
|---|---:|---:|---:|---:|
| Americana 14/8803/5377 | 1 | 11.625 / 0.840 / 13.027 | 2.281 / 0.368 / 2.650 | 4.779× |
| Americana 14/14554/6452 | 1 | 13.396 / 1.133 / 14.611 | 2.351 / 0.494 / 2.873 | 4.793× |
| Liberty subset 14/8803/5377 | 1 | 0.918 / 0.018 / 0.946 | 0.134 / 0.021 / 0.157 | 6.321× |
| Americana 14/8803/5377 | 2 | 10.879 / 0.788 / 11.697 | 2.232 / 0.347 / 2.588 | 4.566× |
| Americana 14/14554/6452 | 2 | 12.262 / 1.081 / 13.301 | 2.283 / 0.482 / 2.779 | 4.829× |
| Liberty subset 14/8803/5377 | 2 | 0.971 / 0.017 / 0.993 | 0.137 / 0.022 / 0.159 | 6.082× |
| Americana 14/8803/5377 | 3 | 17.192 / 0.935 / 19.121 | 3.048 / 0.402 / 3.838 | 4.954× |
| Americana 14/14554/6452 | 3 | 20.498 / 1.245 / 22.153 | 2.573 / 0.530 / 3.121 | 5.141× |
| Liberty subset 14/8803/5377 | 3 | 1.011 / 0.019 / 1.033 | 0.149 / 0.024 / 0.174 | 5.808× |

The third run took longer across all workloads. Absolute times vary even
with the same inputs. The earlier GL JS totals of 17.183 and 11.617 ms for
14/14554/6452 also came from different process samples. Avoid attributing
differences between those tables to a library change or to scan setup alone.
