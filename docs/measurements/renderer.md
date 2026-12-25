---
type: Measurement
title: "Decoded tile evaluation"
status: stable
---

# Decoded tile evaluation

## OpenMapTiles traversal

On 2026-12-23 we compared ml-style-vm compiled to WebAssembly with SIMD
and the MapLibre GL JS style evaluator on the same
[129 OpenMapTiles tiles](poi-z14.sha256) at zoom 14. The set covers Tokyo (65 tiles) and
Berlin (64 tiles). We tested Liberty, Positron and Americana. This run
uses the full Liberty style file, including its symbol layers.
The [earlier single-tile comparison](#single-tile-measurements) used a Liberty subset.

### Results

Each time is the median in milliseconds for **all 129 tiles** in one Node.js
process. The columns for each engine give filtering, property evaluation
and their combined time. Each process ran five warmup pairs followed by
15 measured pairs, alternating engine order. Speedup is the median of
the paired GL JS / Wasm total time ratios.

| Style | Run | GL JS filter / property / total (ms) | Wasm SIMD filter / property / total (ms) | Speedup |
| --- | ---: | ---: | ---: | ---: |
| Americana | 1 | 1454.076 / 85.927 / 1540.971 | 15.099 / 36.356 / 51.507 | 29.947× |
| Americana | 2 | 1456.275 / 92.322 / 1550.333 | 15.188 / 36.478 / 51.675 | 29.657× |
| Americana | 3 | 1480.970 / 100.172 / 1581.097 | 15.311 / 36.723 / 52.046 | 30.282× |
| Liberty | 1 | 180.910 / 3.404 / 184.225 | 6.310 / 5.066 / 11.376 | 16.083× |
| Liberty | 2 | 177.982 / 3.289 / 181.558 | 6.236 / 5.050 / 11.256 | 16.254× |
| Liberty | 3 | 182.816 / 4.041 / 186.308 | 6.483 / 5.171 / 11.633 | 16.090× |
| Positron | 1 | 36.245 / 2.092 / 38.477 | 3.950 / 2.750 / 6.696 | 5.720× |
| Positron | 2 | 37.047 / 2.101 / 39.039 | 4.028 / 2.855 / 6.913 | 5.688× |
| Positron | 3 | 36.484 / 2.028 / 38.829 | 4.093 / 2.828 / 6.920 | 5.626× |

The [README](../../README.md#performance) reports the median of the three
process medians for each column. Independent medians need not add up or
divide to the reported ratio. Most of the difference came from filtering.
GL JS evaluated properties faster for Positron and Liberty in all three runs.

### What the traversal measures

The [Node driver](../../benches/renderer.ts) uses `featureFilter` and
`normalizePropertyExpression` from `@maplibre/maplibre-gl-style-spec` 27.6.0
with its own scheduling. The JS path evaluates each distinct filter once
per feature in its source layer. The [Wasm driver](../../benches/renderer.rs)
builds one matcher per source layer before each traversal. It can share
work across filters and reuse results across tiles within that traversal.
Both engines compile the style once, select visible `openmaptiles` layers
and visit the same decoded tiles in manifest order.

Before timing, the driver verified ordered feature indices per layer and
the selected numeric, color and formatted paint and layout values using
the [comparison rules below](#scope). Americana and Liberty triggered GL JS
fallback warnings for missing attributes. The returned values agreed.

| Style | Features in selected source layers | Layer matches | Property outputs |
| --- | ---: | ---: | ---: |
| Americana | 336,483 | 124,614 | 429,250 |
| Liberty | 336,364 | 152,625 | 61,196 |
| Positron | 120,187 | 97,852 | 22,956 |

Times sum the evaluation intervals for each tile. JS writes results to a
reusable array and checks them after each traversal. Wasm passes result
slices to `black_box`. The benchmark excludes style compilation, MVT
decoding, JS/Wasm data transfer, geometry, placement and drawing. For
other stages see [typed array delivery](boundary.md) and the
[worker vertex benchmark](https://github.com/MIERUNE/ml-style-vm/blob/833b0280710a728a5d7ed1e4e47be3052ca1dd3f/docs/render/integration/worker-vertices.md). These results describe
these three styles and this tileset sample.

### Reproduce the traversal

The [README comparison](../../README.md#performance) used macOS arm64,
Rust 1.100.1 with the `wasm32-unknown-unknown` target and Node 26.13.0.
The commands below combine the multi-tile driver in this checkout with
the library at `fc0a758` (same sources and lockfile as `fb120f8`).

Set three absolute paths before running the commands from the repository root.

- `SPEC` points to the installed `@maplibre/maplibre-gl-style-spec` 27.6.0
  package directory. The [installation commands](#reproduction) set this variable.
- `STYLES` contains `americana.json` and `liberty.json` from the
  [benchmark snapshots](../../benches/styles.sha256) and
  [`positron.json`](https://github.com/openmaptiles/positron-gl-style/blob/bed9a6349dfb431bd8a6646101d0977b59c591dd/style.json).
  Save the linked Positron file under that name. The script preserves its
  layers, supplies a local vector source and checks the resulting file.
- `TILES` contains the 129 uncompressed `z-x-y.mvt` files in the
  [manifest](poi-z14.sha256). These are cached snapshots of
  `tiles.openstreetmap.us/vector/openmaptiles/{z}/{x}/{y}.mvt`.
  The live tiles may have changed since the run.

```bash
(
  set -e
  prepare=(positron)
  runs=(positron positron positron)
  manifest="$PWD/docs/measurements/poi-z14.sha256"
  (cd "$TILES" && shasum -a 256 -c "$manifest")
  awk '$2 == "americana.json" || $2 == "liberty.json"' benches/styles.sha256 |
    (cd "$STYLES" && shasum -a 256 -c -)
  tiles=()
  while read -r hash tile; do tiles+=("$TILES/$tile"); done < "$manifest"
  test "${#tiles[@]}" -eq 129

  work=$(mktemp -d)
  git archive fc0a758 | tar -xf - -C "$work"
  cp benches/renderer.rs benches/renderer.ts "$work/benches/"
  cd "$work"
  export CARGO_TARGET_DIR="$work/target"
  for style in "${prepare[@]}"; do
    node -e '
      const {layers} = JSON.parse(require("node:fs").readFileSync(process.argv[1], "utf8"))
      const openmaptiles = {type: "vector", tiles: ["local://tiles/{z}/{x}/{y}"]}
      console.log(JSON.stringify({version: 8, sources: {openmaptiles}, layers}))
    ' "$STYLES/$style.json" > "$style.json"
  done
  echo 'a9e7290c0ec2653093513fec93e60ccebae40d1ea405cfdb2fefc9949ee70267  positron.json' | shasum -a 256 -c -

  for style in americana liberty liberty americana americana liberty; do
    echo "$style"
    node benches/renderer.ts "$SPEC" "$STYLES/$style.json" openmaptiles 14 "${tiles[@]}"
  done
  for style in "${runs[@]}"; do
    echo "$style"
    node benches/renderer.ts "$SPEC" "$style.json" openmaptiles 14 "${tiles[@]}"
  done
)
```

Check `features`, `matches` and `outputs` against the
[workload counts](#what-the-traversal-measures) before comparing times.
For each style, take the median of the three `Total` values for each engine
and the median of the three `Paired speedup` values.

To measure the working tree instead, run the Node command from the
repository root with the same inputs. Passing just one tile preserves
the single-tile warmup, sample count and ms/tile output.

### Reproduction check

We repeated the [three-style commands](#reproduce-the-traversal) on 2026-12-23.
All nine processes passed the ordered match and property checks and reproduced
the [workload counts](#what-the-traversal-measures). The table gives median
total times across the three processes and each process's paired speedup.

| Style | GL JS (ms) | Wasm SIMD (ms) | Paired speedups | Median speedup |
| --- | ---: | ---: | --- | ---: |
| Liberty | 711.892 | 43.529 | 14.978×, 13.972×, 17.437× | 14.978× |
| Positron | 187.023 | 15.699 | 5.728×, 11.700×, 6.248× | 6.248× |
| Americana | 6544.697 | 214.658 | 31.111×, 32.516×, 31.992× | 31.992× |

Both engines took longer in this repeat. Filtering still accounted for
most of the difference. For Positron, Wasm evaluated properties faster
in two of the three processes. The README reports the [original runs](#results)
separately from this check.

### How the style affects the result

We also ran MapTiler Basic and OSM Bright on the same 129 tiles with the
same driver and settings. All five styles passed the ordered match and
property checks. Times and speedups are medians of three process medians.

| Style | Layers at z14 | Distinct `transportation` filters | Per-feature property outputs | GL JS (ms) | Wasm SIMD (ms) | Speedup |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| [MapTiler Basic](https://github.com/openmaptiles/maptiler-basic-gl-style/blob/65b58c5d715b470f8f381a6c519a554653e89d98/style.json) | 43 | 15 | 0 | 45.546 | 10.983 | 4.151× |
| [Positron](https://github.com/openmaptiles/positron-gl-style/blob/bed9a6349dfb431bd8a6646101d0977b59c591dd/style.json) | 31 | 9 | 12,682 | 38.829 | 6.913 | 5.688× |
| [OSM Bright](https://github.com/openmaptiles/osm-bright-gl-style/blob/563b249f7ae71528b1f1e327cb9c019d0dda4c50/style.json) | 120 | 42 | 0 | 137.134 | 21.492 | 6.381× |
| Liberty | 96 | 38 | 33,130 | 184.225 | 11.376 | 16.090× |
| Americana | 367 | 282 | 348,200 | 1550.333 | 51.675 | 29.947× |

The layer count includes each visible `openmaptiles` layer once. The filter
count uses the driver's `JSON.stringify` keys for the `transportation`
source layer. Americana alone has 311 layers targeting that source layer.
Filter count alone does not predict speedup, as OSM Bright and Liberty show.

Per-feature outputs sum the driver's `dynamicOutputs` across the traversal.
Positron evaluates label expressions for each matching feature. OSM Bright
and MapTiler Basic use label templates such as `{name:latin}`. The driver
treats these as constants and leaves template expansion to the renderer.
Both styles still exercise filtering and fixed or zoom-dependent properties.

To include the two additional styles in the original run order, save the
linked MapTiler Basic and OSM Bright files as `basic.json` and `bright.json`
in `$STYLES`. Replace the two arrays at the start of the
[traversal commands](#reproduce-the-traversal) with the following.

```bash
prepare=(basic positron bright)
runs=(bright basic positron positron basic bright basic bright positron)
```

### Reusing property scans at one zoom

On 2026-12-25 we investigated the property timings above on `0e5e05a`, before the [multilingual label change](let-split-text-field.md#shared-splits-in-multilingual-labels). We used the same styles, tile coordinates and toolchain as the [OpenMapTiles traversal](#reproduce-the-traversal). Only five tile bodies still matched the original manifest. All comparisons below use the same refreshed inputs.

**Paired traversal.** The regular Wasm path constructs fixed and dynamic scans per tile and layer. The second path creates each scan on first use and retains it across tiles for one traversal. Both evaluate fixed outputs on each relevant tile. Both include setup and teardown, and the retained path passed the JS checks for ordered matches and property values.

| Style | GL JS (ms) | Wasm per tile (ms) | Wasm retained (ms) | Processes |
| --- | ---: | ---: | ---: | ---: |
| Liberty | 3.641 | 5.171 | 3.633 | 3 |
| Positron | 1.867 | 2.730 | 2.097 | 3 |
| Americana | 96.748 | 35.011 | 29.590 | 1 |

Each time covers the property phase across all 129 tiles. To repeat the local experiment, adapt [the traversal](../../benches/renderer.rs) to keep one optional pair of scans per layer outside the tile loop. Alternate the order of the two Wasm paths within the paired JS runs. Discard five warmups and take the median of 15 rounds, then the median across processes. The single Americana run is exploratory.

**Isolated Wasm passes.** Save the matched feature indices before timing. Rotate the following passes for six warmups and 15 measured rounds in each of three processes. Verify retained outputs against the per-tile path after JSON conversion. The last pass also stores fixed results once per layer, which requires stable environment inputs and callback results. These runs have no paired JS timing.

| Style | Fixed (ms) | Dynamic (ms) | Prepare and drop fixed / dynamic (ms) | Per tile (ms) | Retain both (ms) | Fixed once, retain dynamic (ms) |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Liberty | 1.525 | 3.625 | 0.569 / 0.075 | 5.169 | 3.647 | 3.238 |
| Positron | 0.494 | 1.973 | 0.175 / 0.020 | 2.517 | 1.968 | 1.828 |
| Americana | 5.033 | 30.829 | 1.882 / 0.794 | 36.065 | 30.669 | 28.979 |

Setup-only passes include iteration, scan construction and destruction. The first evaluation binds the dictionary separately. Reuse also affects cached values and output storage. Independent medians need not add up.

**Where to stop.** Retaining scans brought Liberty within 0.01 ms of JS. Positron still took 0.230 ms longer across 129 tiles in the paired comparison. Its 12,670 dynamic outputs were all labels, with 10,548 compiled evaluations and 2,122 cache hits. Neither Positron nor Liberty used the tree for dynamic outputs. These results support reusing existing scans when the environment permits it. We stopped short of adding a new VM cache or changing the published benchmark. A host that already retains scans may see little benefit.

Americana had 18,279 tree evaluations among 348,362 dynamic outputs. Of those tree evaluations, 17,162 came from `text-field`. This led to the [label experiment and frame check](let-split-text-field.md#shared-splits-in-multilingual-labels). Counts came from a separate instrumented build. For follow-up work, `internal-filter-profile` records nonempty scan construction, fixed scans, zoom preparation, tree calls, memoization modes and row-cache eligibility. Keep profiling disabled for timings.

We also compared `PaintMode::Values` and `PaintMode::Direct` for dynamic plans without `text-field` containing only numbers and colors. Write preallocated f64 columns at one zoom and compare each scalar and premultiplied channel bit for bit with `PropertyScan`. With retained scans the medians over three processes, eight warmups and 15 measured rounds went from 0.530 to 0.527 ms on Liberty (18,658 outputs) and 15.189 to 13.358 ms on Americana (272,644 outputs). The difference includes evaluation and output conversion together. A public typed output API still needs a host workload that demonstrates an end-to-end benefit.

## Single-tile measurements

The following runs took place on 2026-12-20.

The original tables below used the harness in `25a65d8`. See the
[revised measurements](#revised-output-consumption) for the later output checks.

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
SPEC="$deps/node_modules/@maplibre/maplibre-gl-style-spec"
```

For the single-tile runs, use the Liberty subset identified below.

```sh
export RUSTUP_TOOLCHAIN=1.100
for tile in 14-8803-5377 14-14554-6452; do
    node benches/renderer.ts "$SPEC" "$STYLES/americana.json" openmaptiles 14 "$TILES/$tile.mvt"
done
node benches/renderer.ts "$SPEC" "$STYLES/liberty.json" openmaptiles 14 "$TILES/14-8803-5377.mvt"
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
