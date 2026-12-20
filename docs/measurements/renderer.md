# Decoded tile evaluation, 2026-12-20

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
match list cleanup. Only explicit numeric, color and formatted paint/layout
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
