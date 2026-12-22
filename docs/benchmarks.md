# Benchmarks

Use the [built-in benchmarks](#run-locally) for a quick local check or
[choose a workload](#workloads) for a particular code path. For a pull request,
see [how CI compares revisions](#pull-request-comparisons) and
[what affects automatic merging](#automatic-merging).

The [measurement index](measurements/README.md) links to individual
experiments, including [tile replay](measurements/tile-replay.md) and
[renderer integration](measurements/README.md#tiles-and-renderer-integration).
The [filter zoom migration check](#filter-zoom-migration-check) records a
historical comparison on rendered tiles.

## Run locally

Run from the project root. The built-in cases use synthetic data and need no renderer, downloaded fixtures or network requests.

```sh
cargo bench
cargo bench --bench compile -- /absolute/path/to/style.json
cargo bench --bench spatial
cargo bench --bench feature_ops
cargo bench --bench zoom
cargo bench --bench global_state
cargo bench --bench line_paint
cargo bench --bench evaluate
cargo bench --bench evaluate --features internal-testing
```

The WebAssembly evaluation benchmark uses the same Rust cases and measurement loop. It requires Node.js with TypeScript support and the Rust `wasm32-unknown-unknown` target. The Node runner builds the benchmark and supplies the clock and output functions.

```sh
node benches/wasm.ts
node benches/wasm.ts --simd
node benches/wasm.ts --compare
```

The runner explicitly disables SIMD by default (`-simd128`). Put `--simd` first to enable it (`+simd128`), including before `--compare`, `--color`, or `--styles`. Each run prints the build mode and binary size. CI runs both evaluation modes on the PR head and records timings in the WASM job log. These flags apply only to benchmark builds.

## Pull request comparisons

GitHub Actions compares the PR's base and head commits on the same Linux runner. By default it builds the head's `compile`, `evaluate`, `feature_ops`, `color` and `spatial` suites against each revision with its own lockfile and default features. Both builds use the head's Rust toolchain and run without `internal-testing`. The `styles` suite requires external JSON files and runs locally. A build failure or missing measurement fails the job.

The Actions summary reports the uncompressed and gzip-compressed sizes of
the release `styles.wasm` benchmark with and without SIMD. Compression uses
`gzip -n -4` to exclude filenames and timestamps. The binary includes the
benchmark harness, so its size can differ from an application that links the crate.

When the base still uses `EvalCtx`, the workflow builds the base's own benchmarks against its old API. The native workloads match across the migration, with `parse_with_diagnostics` reported as `validated_parse`. The WASM size comparison includes changes to the harness because the new version uses scans in place of dedicated renderer APIs.

Each native suite runs in 20 pairs of fresh processes, alternating which revision runs first. To keep the run short, each process takes one timed round after warm-up for expressions and colors, three rounds for spatial expressions and eleven for style compilation. Times are per operation. The change is the median of the 20 paired percentage changes, so it can differ from the percentage change between the two displayed medians.

The report includes speedups and slowdowns with a median time change of at least 5% and an adjusted p-value of at most 0.05. It uses a two-sided exact sign test, excluding ties, with Holm correction across all native timing metrics. Native regressions prevent automatic merging but leave the results available for manual review.

The WASM comparison runs the same `evaluate` workload on both revisions.
Each SIMD configuration warms both modules once, then alternates execution
order over 20 pairs of fresh instances. Rust times expression compilation
and evaluation inside each instance. V8 module compilation and instance
creation are outside those timers. The same statistical thresholds apply,
with a separate Holm correction across both WASM modes. The memory row
shows the maximum linear memory size after a measured run in 64 KiB pages.
This includes reserved space. It does not measure live allocation size.
WASM timings and memory are informational. The existing native timing and
compressed size checks still determine performance eligibility for merging.
Comparisons against the legacy `EvalCtx` harness omit WASM timing.

CI retains the raw evaluation samples for 30 days.
To save raw measurements locally, set
`ML_STYLE_BENCH_RESULTS=target/benchmark-samples.json` when running the
comparison with an existing target directory. The JSON file contains
native and WASM sample pairs in nanoseconds, peak WASM pages and binary sizes.

The workflow opens a single PR comment if a timing passes both reporting
thresholds, linear memory changes, or either gzip size changes by at least
1 KiB. It updates that comment on later runs even if the differences fall
below the thresholds. Fork and Dependabot PRs get the Actions summary only.

To reproduce locally with Node.js 26, run these commands in the head checkout with a separate checkout of the base commit.

```sh
node --test scripts/bench.test.ts
node scripts/bench.ts ../ml-style-vm-base
```

## Automatic merging

After CI and Benchmarks both succeed on the same head and base, the default
branch workflow checks the PR again and merges only the tested head. Keep
a PR in draft or apply the `no-auto-merge` label to hold it. Update a branch
that has fallen behind main. Re-run CI or Benchmarks after clearing a hold.

Eligible PRs target main from this repository. Human authors need write,
maintain or admin access. Each commit must be verified by GitHub, with
a trusted author and committer (including GitHub web edits). Unsigned
commits remain eligible for manual review. Workflow, build script, automation,
fuzz and benchmark changes require manual review, including Dependabot updates
to Actions. Forks, unresolved change requests, failing or pending checks,
and blocked merges also require attention.

Both bot paths require a single commit on the tested base and a successful
`verify-bot` job. The job runs the base revision's verifier and reads candidate
files as Git blobs. It neither installs npm dependencies nor runs PR code.

- Dependabot may update existing crates.io packages on a Cargo branch.
  Only signed, stable patch and minor increases with unchanged dependency
  sources and graph qualify. Major upgrades, ambiguous lockfile identities,
  new packages and manifest changes beyond exact version values need review.
- The Style Spec bot may update only the generated file set on its release
  branch. The revision must advance on upstream main. The verifier compares
  the reference, expression fixtures and generated files byte for byte using
  upstream data and the base revision's generators. Changes to JS oracle
  expectations beyond the version field require review.

The [main ruleset](https://github.com/MIERUNE/ml-style-vm/rules/29929200)
requires PRs, resolved conversations and up-to-date GitHub Actions checks.
Keep its required check names in sync with changes to the CI matrix and
benchmark jobs. Performance regressions block automatic merging only.

The performance job must succeed. Any reported native slowdown or a gzip
increase of at least 1 KiB in either WASM mode holds the PR. A speedup cannot
cancel a regression elsewhere. WASM evaluation must run successfully in both
modes. The timing comparison is informational. Missing comparisons and legacy
harness runs do not qualify.

GitHub may require a maintainer to approve workflow runs on bot-created PRs.
The merge job uses the repository's built-in token, so a merge does not
trigger the usual push workflows. See [GitHub workflow triggers](https://docs.github.com/en/actions/how-tos/write-workflows/choose-when-workflows-run/trigger-a-workflow).

Run the policy and benchmark tests with
`node --test scripts/auto-merge.test.mjs scripts/bench.test.ts` and
`python3 scripts/verify-bot.test.py` (Python 3.11 or later).

## Workloads

### Style compilation

`compile` measures `Style::parse_lenient` and `CompiledLayers::compile` separately. It reports the median of 11 runs for 64, 256 and 1,024 layers with distinct filters or 16 shared filters. Optional JSON files run first. Pass absolute paths because Cargo starts the benchmark in the crate directory. The existing `cargo run --release --example compile -- style.json` also accepts paths relative to the calling directory.

Timing starts with parsed JSON and excludes file access, input preparation and destruction of the compiled output.

### Allocation regression checks

Run `cargo test --release --test allocations -- --nocapture` to count requests
to the system allocator on the test thread. After a warmup, each case
alternates two features for 10,000 rows. The direct filter, filter scan,
`FilterScan::evaluate_many` and paint scan must allocate zero times with
both object and MVT tag inputs.
Layer compilation and label concatenation have diagnostic counts only.
Reallocation counts as one request for the new size. The test runs on
native std builds without the reference evaluator (`internal-verify-vm`).
See [local measurements](measurements/performance-guards.md).

### Inspect a style's execution paths

```sh
cargo run --release --example paths --features internal-testing -- style.json
```

The example emits one JSON object per file. It counts filter and explicitly
declared expression sites in paint and layout, including repeat uses of
shared programs. Literal declarations, defaults and legacy functions are
excluded. Each group reports constants, VM programs and their total
instruction count, lowered IR, specialized labels and tree evaluation.
`tree_sites` identifies candidate layers and properties for investigation.
Check `diagnostics` before interpreting the counts. These are static plans
before zoom specialization. Runtime fallback and call frequency require
measurements on feature data.

### Real styles

Use local copies of [Americana](https://github.com/osm-americana/openstreetmap-americana), [GSI standard](https://github.com/gsi-cyberjapan/optimal_bvmap/blob/main/style/std.json), [swisstopo Light Base Map](https://www.swisstopo.admin.ch/en/web-maps-light-base-map) and [OpenFreeMap Liberty](https://openfreemap.org/). The optional checksum check identifies the reference snapshots. The benchmarks accept other style JSON files too. They never fetch tiles or other resources.

```sh
styles=/absolute/path/to/styles
(cd "$styles" && shasum -a 256 -c) < benches/styles.sha256
set -- "$styles/americana.json" "$styles/gsi-std.json" "$styles/swisstopo.json" "$styles/liberty.json"
cargo bench --bench styles -- "$@"
node benches/wasm.ts --styles "$@"
```

The suite reports the median of nine rounds. Style compilation starts with parsed JSON and excludes cloning, destruction and batch setup. Evaluation uses eight synthetic line features with object properties at zooms 6, 10, 14 and 16. It exercises filters and feature-dependent line paint independently across all zoom ranges, ignoring visibility and filter outcomes. These are evaluator microbenchmarks.

All paths must agree before timing. Each round rotates their order and covers at least 16,384 results per path. Times include fallback to individual evaluation. A result is one predicate for filters or one six-property tuple for line paint. The filter rows compare individual evaluation with `FilterPlan`. With an MVT, each `filter plan` row compares repeated `evaluate` calls with `evaluate_many` on the plan and on a reused scan for one source layer. Its count is the number of predicates copied from previously evaluated rows. Coverage counts decisions made without individual evaluation, including filters rejected by the plan. With the GSI standard style and no tile, additional rows exercise the active road and railway filters at zooms 12, 15 and 17 on 240 synthetic tagged features per group. Some features have a missing or incorrectly typed drawing order. Plan setup is timed separately in microseconds. Multiply the per-filter times in nanoseconds by the reported filter count for the cost per feature.

The six-property line benchmark compares individual evaluation with a property scan. The Node runner uses a fresh instance per style and reports the final size of linear memory in 64 KiB pages, including benchmark input and scratch storage.

The `line-width` benchmark compares individual evaluation with reused scans at zoom 15.5 for synthetic inputs or at the supplied tile zoom.

Run `cargo bench --bench zoom` or `node benches/wasm.ts --zoom` to measure the first scan and evaluation of a five-stop interpolation. It then compares ordinary evaluation, a reused scan and a fresh scan per feature at fixed, continuously increasing and pseudorandom zooms. Each workload checks results bit for bit before timing. Times are medians of nine rounds.

The same benchmark cycles through one, four and five filter zoom intervals
while the display zoom stays at 16. Each run checks 32 step filters against
individual evaluation before timing. It reports the cost of creating and
dropping a scan and the total cost including evaluation of 40 features.
Each round averages 400 scans. The four-interval case fits the current cache
after warm-up. The five-interval case measures repeated eviction and compilation.

#### Local vector tiles

Pass `--mvt ZOOM SOURCE TILE` before the style paths to replace the synthetic features with an uncompressed Mapbox Vector Tile. Use the source ID from the style and a tile with a matching schema. For example, for an OpenMapTiles tile at zoom 14 and styles that call the source `openmaptiles`, run

```sh
tile=/absolute/path/to/14-8800-5374.pbf
set -- --mvt 14 openmaptiles "$tile" "$styles/americana.json" "$styles/liberty.json"
cargo bench --bench styles -- "$@"
node benches/wasm.ts --styles "$@"
```

Decoding is outside the timed loops. The benchmark preserves feature IDs, geometry types and the layer's shared key and value dictionaries. It matches the source, source layer and zoom range. Filters run on all matching features. Line paint runs on line features independently of filter results and visibility. The decoder skips geometry commands, so expressions needing coordinates are excluded. Tile and style data stay local.

### Color interpolation

`cargo bench --bench color` (native) or `node benches/wasm.ts --color` (WebAssembly) measures five-stop ramps in RGB, Lab, HCL, OKLab and OKLCH. It reports median nanoseconds per compile (including drop), per expression evaluation and per direct sample over nine rounds after warm-up. Each evaluation round repeats 1,024 evenly spaced positions 64 times.

### Filters and labels

`cargo bench --bench feature_ops` measures `index-of`, expression and legacy `in` filters with 8, 128 and 1,024 candidates. Half of the feature values match. It also times multilingual labels, decimal and currency labels and comparisons with a collator. Each result is the median time per call over nine rounds after warm-up, excluding compilation.

Single-section text fields can read properties directly, select the first non-null property with `coalesce`, or concatenate properties and literal strings. A `case` with `has` tests can choose between those outputs. The evaluator compiles these patterns automatically. Other forms, including styled `format` sections, keep their usual evaluation path.

For literal arrays containing only strings or only numbers, `index-of` without a start offset builds a lookup table at 24 or more items. The `in` operator builds one at 65 or more items, keeping shorter lists eligible for bytecode. Each table uses extra memory proportional to the list length and preserves the first position of each value.

### Spatial expressions

`cargo bench --bench global_state` or `node benches/wasm.ts --global_state` times layer scans whose expressions read global state. Each row compares equivalent literal values with two ways of reading global state during evaluation. One uses declared defaults and the other supplies matching overrides. Rows differ in what reads the state: the filter, a color that depends on state alone, a number that also reads the feature, all three or none. The row without state reads is a control in which all columns should agree. The 4,096 synthetic features share one dictionary and take 30 attribute combinations in three orders: contiguous runs, a fixed shuffle and a cycle in which every combination appears before any repeats. The benchmark reports distinct combinations in the first 32 features. For batches of at least 512 features the scan checks 64 features. If some combinations repeat but fewer than a quarter of the rows are cache hits, it checks again at 128 features before deciding whether to keep sharing rows. Further rows use four line layers and ten fill layers, which take other paths through a scan. Before timing, every path must match individual evaluation. A separate scan uses changed overrides, and the original scans must still return their original results. Times are medians of nine rounds in nanoseconds per feature. Under WebAssembly each row first runs untimed for 200 ms, because an engine can still be optimizing a path when it first becomes hot.

`cargo bench --bench line_paint` or `node benches/wasm.ts --line_paint` evaluates six line paint properties for ten synthetic layers at zoom 14.5. It compares individual evaluation with property scans and with layer scans over individual features and whole batches. The first two rows start from the features each layer's filter accepted. Rows named `filters` also evaluate the filters, so the two groups are not comparable with each other. The width reads two attributes and the zoom. Preparation is timed separately in microseconds for all ten layers. The layer plan timing includes the first scan, which compiles the filters. Repeated builds can reuse programs cached on the expressions. A new scan is created once per layer and pass, or once per pass for a layer scan, and a reused scan is kept across passes. The cases use 16 and 4,096 features. The shuffled and cycled inputs repeat attribute combinations. The unique case gives every feature a distinct ramp value to measure the cost of probing a cache with no row hits. Before timing, every method and both kinds of scan must return the same bits for the five numbers and the same color as individual evaluation. Times are medians of nine rounds in nanoseconds per feature, after a 400 ms warm-up under WebAssembly.

`cargo bench --bench spatial` times `within` for a point and a line, and `distance` for a polygon. Each case uses a 256-edge polygon and reports the median of nine rounds of 10,000 evaluations after one warm-up. The expression and tile stay fixed. Each `within` expression caches one projected polygon set at the most recent canonical zoom. Bounds on groups of up to 16 consecutive edges let repeated point and line queries skip edges outside the test ray or segment.

### Expression evaluation

`evaluate` runs twelve expressions on plain objects and vector tile tags. The `road_width` case combines exponential zoom interpolation, a class check, repeated use of a computed feature value and width limits. Three cases combine feature inputs with bound global state for string equality, numeric scaling and a conditional filter. Each of the 8,192 features in the tags workload has its own dictionary. The `match_24` and `match_96` cases cycle through one feature per string label, first with plain objects and then with a shared tile dictionary. The 24-label zoom cases combine a varying zoom with `match`, `in` or `index-of` so a cached result for a single attribute cannot bypass the VM. The timed evaluation loop includes the first lookup, which can build a string index.

The `shared` workload models one MVT layer with 4,096 features sharing the same keys and values. Each feature has eight properties in varying order. It runs `step`, `curve` and `road_width` on this input. The `bound_step` case also scales the result with a bound global value.

The table reports medians over nine rounds after one warm-up. `compile_us` measures expression construction, including bytecode generation when supported, in microseconds. `eval_ms` covers 393,216 evaluations. `ns/call` gives the corresponding per-call cost. Both runners measure elapsed time.

Use the default build for performance measurements. The comparison runs (`internal-testing` or `--compare`) enable counters, rotate execution order and check results against the tree evaluator after warm-up. They compare the syntax tree (AST), intermediate representation (IR) and bytecode (VM). For the shared dictionary they compare the AST with progressively enabled VM optimizations for key lookup, string IDs and result reuse. Comparison runs fail if the compiled evaluator falls back to the AST on any timed call.

### Style edits and layer groups

```sh
cargo bench --bench plans -- "$style"
cargo bench --bench plans -- --mvt 14 openmaptiles "$tile" "$style"
node benches/wasm.ts --plans --mvt 14 openmaptiles "$tile" "$style"
```

The benchmark changes one line width per revision and compares validated
full compilation with incremental updates. It excludes JSON cloning and reports
the median of eleven revisions, plus the reuse count on the final edit.

With an uncompressed tile, it compares individual evaluation, single-feature
layer scans and bulk scans. It checks the feature index, layer index and JSON
values of each output row, then sums per-group median scan times over nine
rounds. It groups visible line, fill, circle and symbol layers by source-layer
and kind. It skips layers that need coordinates because the decoder reads only
tags, IDs and geometry types. Scans reuse prepared programs. The timings exclude
plan construction, tile decoding and drawing.

## Filter zoom migration check

The native release comparison used one renderer per run and 235 Tokyo tiles
at 512 × 512 pixels in zoom order from z6 through z16. The OpenFreeMap cache
lacked 20 resource requests in every run. Each cell is the median total time
in milliseconds spent in `render()` across three runs with rotating order.
The three columns use the same style compiler and compare the dedicated
renderer paths, general scans with a z0 plan, and general scans with interval
selection. The renderer revisions for the latter two are 4291666 and 869a5ba.

| Workload | Dedicated | Fixed z0 | Shared intervals |
| --- | ---: | ---: | ---: |
| Eight transportation filters with a z10 step | 381.16 | 373.50 | 386.43 |
| Bright with data-driven road width, opacity and color | 2043.13 | 1982.18 | 2024.78 |
| Bright | 2051.46 | 2035.11 | 2033.97 |

The running RGBA digest matched at every tile. In the first workload the z0
plan was out of range for 117,840 of 118,080 filter decisions. A separate
instrumented run checked that every scan covered the requested zoom after
the change. This fixes selection of the compiled program. The timings do
not establish a speedup. They exclude style loading and resource provision.

### WebAssembly rendering after removing the dedicated evaluators

The Node.js comparison used SIMD128 builds, the same 235 Tokyo views and
one warm-up followed by four measured runs per style in alternating order.
Each run had 22 missing resource requests. The digest of all RGBA frames
matched across builds and runs for each style. The table gives median total
time in milliseconds inside `renderer_render`.

| Style | Dedicated | General scans (ml2drender 1df56b8, ml-style-vm 2f16403) |
| --- | ---: | ---: |
| Bright | 2153.08 | 2130.17 |
| Liberty | 1453.08 | 1443.64 |
| Positron | 1503.31 | 1507.62 |

The small timing differences do not establish a speedup. The renderer
module grew from 3,274,692 to 3,379,030 bytes before compression and from
1,191,518 to 1,226,692 bytes with gzip level 9. This comparison includes
the full migration. Neither build used wasm-opt.

### Property scan trade-offs

On an Americana z14 tile with 7,063 features, the native six-property
benchmark took 138.5 ns per row at 203d2a9 and 45.4 ns with row caching.
The Tokyo rendering comparison over 235 views showed no clear change in
total rendering time.

The largest observed short-scan regression was **45.1%** for a fresh scan
per 16 features, from 136.3 to 197.8 ns per feature
(`(197.8 / 136.3 - 1) × 100`). This measures property evaluation including
scan creation and destruction. It does not measure frame time.

The standard `line_paint` benchmark splits 16 features across ten layers.
A separate local probe used only the first layer of [that benchmark](../benches/line_paint.rs),
its six paint keys and zoom 14.5. It built the plan and tagged features
before timing, skipped filtering and passed each result slice to `black_box`.
For the 16-feature case, each scan evaluated the same table with numeric
`brunnel = 0` and `ramp` ranging from 0 through 15 in order. The dictionary
switch cases used 1,024 features grouped into distinct tables of the stated size.

Both native builds used macOS arm64 and Rust 1.100.1 with the Cargo bench
profile. Each round evaluated 65,536 features. The table gives the median
of four run medians in ns per feature, with nine rounds per run and
alternating build order.

| Workload | 203d2a9 | c770887 |
| --- | ---: | ---: |
| Fresh scan per 8 features | 159.3 | 220.0 |
| Fresh scan per 16 features | 136.3 | 197.8 |
| Reused scan, new dictionary every 8 features | 109.7 | 135.6 |
| Reused scan, new dictionary every 32 features | 98.5 | 116.2 |

Short scans can pay for inserting rows without getting a hit. A single early
hit also keeps lookups enabled for the rest of that dictionary, even if
all subsequent keys are unique.

### Render regression check

With ml2drender `1df56b8` held fixed, ml-style-vm `203d2a9` and `c770887`
matched on **1,851 case statuses** and **1,107 RGBA hashes**. The 744
skipped cases had no images. The same nine cases exceeded the reference
pixel tolerance in both builds and their rendered images had matching hashes.

| Suite | Pass | Fail | Skip | Statuses compared | Hashes compared |
| --- | ---: | ---: | ---: | ---: | ---: |
| MapLibre GL JS | 1,087 | 9 | 744 | 1,840 | 1,096 |
| ml2drender projected views | 11 | 0 | 0 | 11 | 11 |
| Total | 1,098 | 9 | 744 | 1,851 | 1,107 |

Run the native CLI once per VM revision in separate ml2drender checkouts
with separate build directories. Set the workspace dependency
`ml2drender-style` to the corresponding VM path. Use the same toolchain
(Rust 1.100.1 on macOS arm64) and fixtures in both runs. The recorded
`fixtures/VERSION` lists MapLibre GL JS `99db4c8b80c0c2edd160fb753468cc6c2d7987a8`
and demotiles `601ae60796ceceda2cbd2ed3d2ea92d17a84be4b`.

```sh
cargo run --release --locked --bin ml2drender -- render-tests
```

Compare `target/test-report/render/results.json` from each checkout by
unique case ID. The CLI computes `hash` with fixed-key SipHash over RGBA
bytes. The following check includes skipped statuses and detects missing
or additional cases. Run it from the parent of the two checkouts.

```python
import json
from pathlib import Path

def results(checkout):
    rows = json.loads((Path(checkout) / "target/test-report/render/results.json").read_text())
    cases = {r["id"]: (r["status"], r.get("hash")) for r in rows}
    assert len(cases) == len(rows)
    return cases

before, after = results("before"), results("after")
assert before == after
print(len(after), sum(bool(h) for _, h in after.values()))
```

## Renderer-style tile evaluation

See the [prototype results and reproduction steps](measurements/renderer.md)
for a comparison of GL JS Style Spec and Wasm SIMD on decoded vector tiles.
The [worker vertex benchmark](measurements/worker-vertices.md) starts with
MVT bytes and compares fresh and reused paint scans through delivery of
line and fill buffers to JS. It reports timings and Wasm allocation requests
separately for each stage. Add [`--pipeline`](measurements/worker-pipeline.md)
to compare dual MVT decoding, shared decoding and direct geometry construction
with the same retained scans.
Use [`--cache`](measurements/worker-cache.md) to compare retaining projected
coordinates through tile completion with releasing them after their final
use. Set `WORKER_HEAP=1` and use `node --expose-gc` for an extra untimed
pass that measures retained input memory.

Two [worker diagnostics](measurements/worker-transfer.md) extend `--cache`.
With `node --expose-gc`, `WORKER_PEAK=1` tracks projected rows and points
through tessellation and samples JS heap after collection. With
`WORKER_TRANSFER=1`, a Node worker sends the used buffers of each tile to
the parent by structured clone and by transfer list. Both diagnostics run
after the traversal timings and Wasm allocation counts.

Use [`--dashes`](measurements/worker-dashes.md) to compare staging an
entire dashed family, drawing one feature at a time with the same cache,
and rereading rows after a dashed use. With `WORKER_PEAK=1` and
`node --expose-gc` this also samples the feature with the highest live
point count. The reference checks include atlas pixels and both zoom
directions of each dash buffer.

Use [`--bounded`](measurements/worker-bounded.md) to compare streaming with
unlimited reuse, caching rows as they fit and giving longer rows priority.
`WORKER_CACHE_POINTS` sets the number of projected points the two bounded
caches may retain across all source layers of one tile. The default is
2,048. Set it to zero to reload every row. The report separates retained
points from the total number of points decoded during the traversal.
Add `WORKER_PEAK=1` and `node --expose-gc` to include the current feature
in the live point count and sample JS heap.

Use [`--atlas`](measurements/worker-atlas.md) to check the same three
cache policies with a shared GL JS dash atlas on a separate Node worker.
It accepts `WORKER_CACHE_POINTS` and reports the ranges and output buffers
kept until each reply. This diagnostic runs once per tile and policy.
Leave the heap, peak and transfer flags off. Use `--bounded` for timings.

Use [`--concurrent`](measurements/worker-concurrent.md) to build tiles on
separate Node workers with a shared atlas and first-fit geometry caching.
`WORKER_IN_FLIGHT` sets the maximum batch size (default 4) and
`WORKER_CACHE_POINTS` sets the point limit per tile. The driver compares
cloning packed buffers, transferring packed buffers and transferring the
original backing stores. It reports preparation and delivery separately.
Six rounds cover all delivery orders. Add `WORKER_HEAP=1` and
`node --expose-gc` for heap snapshots outside the timed intervals.

Use [`--hybrid`](measurements/worker-hybrid.md) with the same inputs to
compare selective packing, fully packed transfer and direct transfer.
`WORKER_SPARE_PERCENT` sets the minimum percentage of a backing store
that packing must save (integer 0–100, default 50). Shared views keep
their relative offsets. The report counts copied bytes, receiver capacity
and the combined preparation and delivery time for each trial.
