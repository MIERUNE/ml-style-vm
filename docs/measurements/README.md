# Measurements

For routine checks, see [running benchmarks](../benchmarks.md) and
[running tests](../development.md). Each record below describes a particular
revision, workload and environment. Check those details before comparing
numbers across runs. The [open issues](../issues/README.md) track follow-up work.

- [Compatibility and test coverage](#compatibility-and-test-coverage)
- [Tiles and renderer integration](#tiles-and-renderer-integration)
- [Worker geometry and transfer](#worker-geometry-and-transfer)
- [Style and state updates](#style-and-state-updates)
- [Filters and dictionaries](#filters-and-dictionaries)
- [VM, memory and individual operations](#vm-memory-and-individual-operations)

## Compatibility and test coverage

| Record | What it checks |
| --- | --- |
| [Kani proofs](numeric-cuts.md) | Numeric pruning, range tables, packed fields, masks and negative controls |
| [0.2 source compatibility](api-0.2.md) | API comparisons, renderer tests and packaged targets |
| [Call-scoped spatial evaluation](https://github.com/MIERUNE/ml-style-vm/blob/833b0280710a728a5d7ed1e4e47be3052ca1dd3f/docs/render/integration/spatial-host.md) | Linked browser module size, thread safety and spatial input checks |
| [GL JS style corpus](strict-corpus-oracle.md) | Style Spec JS and Rust validation, raw evaluation results, defaults and numeric tolerances on render and query styles |
| [Typed expression tests](expression-diff-oracle.md) | Eight expression families, specification invariants and live comparisons with Style Spec JS through the expression replay oracle |
| [Expression replay](expression-replay/README.md) | How to generate requests, compare two evaluators and replay a reduced failure |
| [Extended expression replay](expression-differential.md) | Typed and basic generators, parse differences, runtime errors and numeric precision |
| [Legacy filter and function replay](legacy-replay/README.md) | Legacy filters and stop functions compared with `featureFilter`, `normalizePropertyExpression` and `convertFunction` |
| [Style migration replay](style-replay/README.md) | Compare filters and paint before and after migrating 240 v8 styles with Rust and Style Spec JS |
| [Expression compatibility](expression-replay/compatibility.md) | Inherited property names, match labels, RGBA conversion and precision checks |
| [Fuzz seeds and typed mutations](fuzz-seeds.md) | Coverage, successful compilation and [generated style revisions](fuzz-seeds.md#generated-style-revisions) |
| [Seeded mutations](mutation-check.md) | Which test layer detects 12 single-line bugs, and the fuzz runs needed for the rest |
| [Archive and value limits](archive-dag-dos.md) | Expansion of shared subtrees and the cost of comparing deeply nested values |
| [Compilation scaling](compile-scaling.md) | Doubling-size scaling across compiler, planner and optimizer passes, plus 1 MiB Wasm stack checks |

## Tiles and renderer integration

See the [ml2drender report index](https://github.com/MIERUNE/ml2drender/blob/main/docs/measurements/README.md) for the maintained reports and tools. VM benchmarks live here. Links to historical renderer studies preserve the original scripts and inputs.

| Record | What it measures |
| --- | --- |
| [Tile replay](tile-replay.md) | Native and Wasm work counts and timings for dictionary and zoom changes, including [borrowed inputs](tile-replay.md#borrowed-matcher-inputs) and [compact bytecode](tile-replay.md#compact-bytecode-and-filter-dispatch) |
| [Filter zoom migration](https://github.com/MIERUNE/ml-style-vm/blob/833b0280710a728a5d7ed1e4e47be3052ca1dd3f/docs/render/integration/filter-zoom-migration.md) | Native and Wasm rendering of 235 Tokyo views before and after switching to general scans |
| [Property scan caching](property-scan-cache.md) | Row reuse, short scans, dictionary changes and a [render regression check](property-scan-cache.md#render-regression-check) |
| [Decoded tiles](renderer.md) | MapLibre GL JS and Wasm SIMD style evaluation across [129 OpenMapTiles tiles](renderer.md#openmaptiles-traversal) and on individual tiles |
| [Symbol order and property scans](https://github.com/MIERUNE/ml-style-vm/blob/833b0280710a728a5d7ed1e4e47be3052ca1dd3f/docs/render/integration/symbol-order-and-scans.md) | Native symbol rendering with shared draw order, layer state lookups and dynamic layout scans |
| [Renderer Wasm size](https://github.com/MIERUNE/ml-style-vm/blob/833b0280710a728a5d7ed1e4e47be3052ca1dd3f/docs/render/integration/renderer-wasm-size.md) | Linked ml2drender and style VM sizes, compression and the cost of optimizing for size |
| [MVT bytes to JS arrays](boundary.md) | Decoding, evaluation and delivery of typed output to JavaScript |
| [Composite endpoints](https://github.com/MIERUNE/ml-style-vm/blob/833b0280710a728a5d7ed1e4e47be3052ca1dd3f/docs/render/integration/composite-endpoints.md) | Typed paint columns, paired zooms, JS delivery and scan reuse across tile buckets |
| [Typed paint in rendered frames](https://github.com/MIERUNE/ml-style-vm/blob/833b0280710a728a5d7ed1e4e47be3052ca1dd3f/docs/render/integration/typed-paint-frames/README.md) | Streaming rows and two ways to fill f64 columns over 21 Chicago frames on native and Wasm SIMD, with [recorded CSVs and replay instructions](https://github.com/MIERUNE/ml-style-vm/blob/833b0280710a728a5d7ed1e4e47be3052ca1dd3f/docs/render/integration/typed-paint-frames/README.md#reproduction) |
| [Line paint row cache](line-paint-cache/README.md) | Seven-attribute selections, paint row reuse, full frame timings and two-key controls |

## Worker geometry and transfer

Start with the [offline checks](worker-tiles.md#offline-checks). For a live comparison, follow the [GL JS setup](worker-tiles.md#gl-js-setup). These records use the same [style snapshots and 129 tiles](worker-tiles.md#traversal-inputs).

| Record | What it measures |
| --- | --- |
| [GL JS worker tiles](worker-tiles.md) | Layout families, filter hits and sorted line and fill attributes on 129 OpenMapTiles tiles, plus sparse state updates |
| [Worker vertex buffers](https://github.com/MIERUNE/ml-style-vm/blob/833b0280710a728a5d7ed1e4e47be3052ca1dd3f/docs/render/integration/worker-vertices.md) | MVT decoding, filter groups, GL JS geometry and paint delivery with fresh and retained scans |
| [Shared MVT decoding](https://github.com/MIERUNE/ml-style-vm/blob/833b0280710a728a5d7ed1e4e47be3052ca1dd3f/docs/render/integration/worker-pipeline.md) | Selected source layers, one geometry load per distinct row and time to deliver the same line and fill buffers |
| [Dynamic lines and cache lifetime](https://github.com/MIERUNE/ml-style-vm/blob/833b0280710a728a5d7ed1e4e47be3052ca1dd3f/docs/render/integration/worker-cache.md) | GL JS line layouts, clipped distances, both dash buffers and the JS heap retained by tile inputs |
| [Geometry peaks and worker transfer](https://github.com/MIERUNE/ml-style-vm/blob/833b0280710a728a5d7ed1e4e47be3052ca1dd3f/docs/render/integration/worker-transfer.md) | Live projected points including pending dashes, sampled JS heap and one-way delivery of tile buffers |
| [Streaming dashed lines](https://github.com/MIERUNE/ml-style-vm/blob/833b0280710a728a5d7ed1e4e47be3052ca1dd3f/docs/render/integration/worker-dashes.md) | Incremental atlas placement, row reuse, live coordinates and the time cost of rereading MVT rows |
| [Bounded geometry caches](https://github.com/MIERUNE/ml-style-vm/blob/833b0280710a728a5d7ed1e4e47be3052ca1dd3f/docs/render/integration/worker-bounded.md) | Per-tile point limits, first-fit and longest-first reuse, repeated coordinate loads and sampled JS heap |
| [Shared dash atlas](https://github.com/MIERUNE/ml-style-vm/blob/833b0280710a728a5d7ed1e4e47be3052ca1dd3f/docs/render/integration/worker-atlas.md) | Asynchronous dash placement, deferred paint ranges and buffer capacity while a tile waits for positions |
| [Concurrent tile delivery](https://github.com/MIERUNE/ml-style-vm/blob/833b0280710a728a5d7ed1e4e47be3052ca1dd3f/docs/render/integration/worker-concurrent.md) | Simultaneous buffer peaks, worker heap and Wasm memory, packing time and delivery with up to eight workers |
| [Hybrid tile transfer](https://github.com/MIERUNE/ml-style-vm/blob/833b0280710a728a5d7ed1e4e47be3052ca1dd3f/docs/render/integration/worker-hybrid.md) | How the packing threshold affects bytes copied, receiver capacity and delivery cost |

## Style and state updates

| Record | What it measures |
| --- | --- |
| [Recoloring a layer](paint-recolor.md) | Compare typed output and reusable class indices against ordinary color evaluation on 100,000 features |
| [Paint in public styles](public-styles/README.md) | Feature-dependent line and fill paint, color classification and integer-zoom widths across 26 styles |
| [Interpolated paint](interpolate-paint.md) | Native and Wasm color ramps over feature IDs, object properties and repeated dictionary values |
| [Feature state](state-update.md) | Cost of updating paint after a state change |
| [Editable style startup](layer-edits/startup.md) | Initial parsing, retained memory and the [first-edit cost of deferred work](layer-edits/startup.md#what-deferring-work-cost) |
| [Layer edits](layer-edits/README.md) | Recompilation and layout sharing after a batch of edits |
| [Wasm size and editor startup](layer-edits/wasm-size.md) | Linked size, validation, inherited declarations and state readers |
| [Structural edits](structural-edits/README.md) | Retained compilation and incremental moves, default updates and overlay insertion or removal |
| [Session updates](https://github.com/MIERUNE/ml-style-vm/blob/833b0280710a728a5d7ed1e4e47be3052ca1dd3f/docs/measurements/structural-edits/session.md) | TypeScript backend calls, JSON bytes and retained layer references when overlays, sources and layer order change |
| [Inline GeoJSON submissions](https://github.com/MIERUNE/ml-style-vm/blob/833b0280710a728a5d7ed1e4e47be3052ca1dd3f/docs/measurements/structural-edits/geojson-submit.md) | Feature patch sizes and Wasm latency from submission through rendering for sparse and dense changes |
| [Reactive map updates](https://github.com/MIERUNE/ml-style-vm/blob/833b0280710a728a5d7ed1e4e47be3052ca1dd3f/docs/measurements/reactive-map/README.md) | JS snapshot comparison, Wasm update calls and bytes, and bounded edit replay after cache expiry |

## Filters and dictionaries

| Record | What it measures |
| --- | --- |
| [Dictionary-coded filter groups](columnar-filters.md) | Repeated groups, numeric ranges, allocation bounds, Wasm size and [changing display zoom](columnar-filters.md#changing-display-zoom) |
| [Real-tile filter profile](filter-profile.md) | Initial binding, repeated scans, dispatch and VM work by source layer |
| [Dictionary pruning after dispatch](filter-dictionary.md) | Candidates, whole batches and executed instructions ruled out on 12 OpenMapTiles tiles |
| [String specialization after dispatch](filter-specialization/README.md) | First bind and repeated Matcher scans on Wasm and native across the same 12 tiles |
| [SIMD comparisons over MVT class IDs](filter-columns/README.md) | Column preparation, equality masks and ordered feature lists on Wasm and native |
| [Shared predicate bitmaps](filter-bitmap/README.md) | Compound transportation filters and dictionary lookup on Americana and Liberty |
| [Cold filter binding](cold-bind/README.md) | String membership tables, first-use binding at z14 and z15, warm matching and Wasm size |
| [Zoom intervals and dictionary reuse](zoom-bind/README.md) | Scan setup and the distribution of dictionary widths |
| [Retained per-layer matches](filter-entry-points.md) | `FilterGroup` and `LayerPlan::filters_only` compared with the internal `Matcher` |
| [Filter batch budget](filter-batch-factor-budget.md) | How shared predicates and compiler limits affect batch splitting |
| [Americana POI experiment](poi.md) | Attribute grouping on two tiles |
| [POI traversal](poi-traversal.md) | Follow-up across 129 tiles with persistent groups and changing dictionaries |

## VM, memory and individual operations

| Record | What it measures |
| --- | --- |
| [Performance checks](performance-guards.md) | Allocation counts and a same-revision timing comparison |
| [Shared VM helpers](vm-refactoring.md) | Tile replay, thread CPU time and binary sizes for shared comparison tags and dictionary lookups |
| [Polygon containment](within.md) | Native and Wasm timings for point and line queries against 256 edges |
| [VM fallback census](vm-fallback-census.md) | Static execution paths in five real styles |
| [VM diagnostics and filter experiments](vm-profile/README.md) | Fallback causes, executed instructions, cache hits and the effect of two-key scans on rendering time |
| [Value layout](value-size.md) | Native and Wasm value sizes and renderer heap use |
| [Label expressions](let-split-text-field.md) | Evaluation of `let`, `split`, `join` and `at` in labels |
| [Compiling wide let expressions](let-bindings.md) | Name lookup costs for dense and sparse variable references |
| [Dynamic image names](dynamic-image-names.md) | Evaluation time for names built from feature properties and the change in compressed Wasm size |
| [Multi-section labels](multi-section-labels/README.md) | Four text sections with fixed scales, binding fallbacks, compressed Wasm size and [`match` compilation by key order](multi-section-labels/README.md#match-compilation) |
| [Scalar color evaluation](direct-color.md) | Cost of returning colors directly |
| [Wasm color interpolation](wasm-color-hue.md) | SIMD hue and sRGB conversion, numerical checks and paired color ramp timings |
| [CSS color names](css-names.md) | Lookup strategies for named colors |
| [Property and operator names](keyword-lookup.md) | Property lookup and recognition of expression special forms |
| [Localized numbers](intl-number.md) | Number, currency and unit label compatibility, throughput and size |
| [Collation](intl-collator.md) | Built-in Unicode comparison speed, Wasm size and optional ICU4X data |
| [Style Spec edge cases](style-edge-cases.md) | Wasm size changes after compatibility fixes |
