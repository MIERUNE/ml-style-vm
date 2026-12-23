---
type: Issue
title: Renderer integration roadmap
status: draft
---

# Renderer integration roadmap

These questions grew out of ml2drender PRs #107–#117. For current APIs, see the [plan guide](../usage.md#choose-a-plan). The [benchmark checklist](renderer-benchmark.md) tracks the remaining work between evaluating a tile and displaying a frame.

## Renderer API priorities

The [GL JS call-site audit](gl-js-api.md) complements the ml2drender findings. Both integrations can use the same evaluation plans while keeping bucket construction, vertex packing and drawing in the renderer.

| Priority | Current status | Remaining check |
| --- | --- | --- |
| P0 · Caller-owned numeric and color columns | [Optional paint columns](../usage.md#write-typed-paint-columns) tested on [four road layers](../measurements/typed-paint-frames/README.md#four-road-layers) | Include worker transfer and GPU upload in a complete frame. |
| P1 · Composite paint at z and z + 1 | Available with `PaintScan::<2>` | Check interpolation and upload in a GPU renderer. |
| P2 · Batched feature-state changes | Deferred | Measure ID lookup, buffer updates and transfer for many changed IDs. |

### Paint columns and paired endpoints

P1 sizing (2026-12-20, [composite-endpoints.md](../measurements/composite-endpoints.md)): the z+1 composite paint pass is 28–31% of native property time on Americana (about 80–105 µs per tile) and zero on the Liberty subset. A one-pass API can only remove shared per-feature overhead, estimated at about a third of that. The column API handles both cases.

The [initial P0/P1 implementation](../measurements/composite-endpoints.md#direct-vm-output) writes caller-owned f32 or f64 columns and skips `Value` construction for unshared VM numbers and colors that need no cache entry. Against packing `PropertyScan` rows into f32 columns, paired composite paint on two Americana tiles took 18.4–19.5% less time on native arm64 and 11.7–12.4% less with Wasm SIMD and synchronous JS delivery. Every output bit matched. Renderers that compute opacity or line geometry in f64 can preserve that precision with borrowed bucket rows.

In a [21-frame Chicago line replay](../measurements/typed-paint-frames/README.md), f64 columns preserved every paint value and pixel. Direct output reduced median paired frame sequence time by 0.08–1.06% against streaming rows. Against columns populated through `Value`, the change ranged from −0.16% to +0.06%. The [four-layer follow-up](../measurements/typed-paint-frames/README.md#four-road-layers) also compares the column writes and reads in the draw loop. The optional `paint-columns` feature targets callers that already need packed data. The choice between the two benchmark paths stays in `internal-testing`.

[Reusing a paint scan across buckets](../measurements/composite-endpoints.md#reusing-a-paint-scan-across-buckets) reduced native composite paint time by 1.84–2.17% across the two Americana tiles in either order. Allocation requests fell from 1,351 to 1,068–1,113. The [worker vertex benchmark](../measurements/worker-vertices.md) includes sorting, geometry, expansion to vertex ranges and JS delivery. The [shared decoder](../measurements/worker-pipeline.md) passes packed geometry offsets to GL JS and reuses scaled coordinates across families within each tile. The [line and cache experiment](../measurements/worker-cache.md) passes dictionaries for dynamic lines and clips and releases a cached row after the final family that needs it. The [Node worker comparison](../measurements/worker-transfer.md#worker-to-parent-delivery) measures buffer delivery. Packing, metadata and GPU uploads still need to be included in a complete frame measurement.

### Feature-state changes

The [state update measurements](../measurements/state-update.md) cover the cost of reevaluating paint. Literal `feature-state` VM compilation (PR #57), per-layer `global-state` and `feature-state` key extraction (PRs #71, #73), `PropertyPlan::dependencies()` (PR #76), and `GlobalState::changed_keys()` / `LayerGlobalStateKeys::is_empty()` (PR #77) are available to renderers. A single hover update costs well under 1 µs of evaluation, so a separate batched `feature-state` update API remains deferred unless a workload justifies it.

The [line bucket fixture](../measurements/worker-tiles.md#sparse-feature-state-updates) checks P2 correctness for sparse writes by ID and key against full VM evaluation and GL JS. A renderer still needs to measure ID lookup, buffer updates and transfer costs for its own workload.

### Benchmark contract

Give both engines the same MVT, style, zoom and state. Allow each to choose its data representation, grouping and evaluation order. Require identical ordered feature indices per layer and equivalent typed property columns, including defaults and both composite endpoints. Specify numeric tolerances, color encoding and precision before timing.

For JS integration, measure through delivery of JS-readable output, including required decoding, transfers and conversions. Report evaluation on decoded inputs separately. The [decoded tile prototype](../measurements/renderer.md) checks selected values before packing. The [vertex benchmark](../measurements/worker-vertices.md) compares the resulting line and fill buffers byte for byte.

## Renderer inputs

The VM exposes [map-wide properties](../usage.md#evaluate-map-wide-properties), [source metadata](../usage.md#read-source-metadata), [borrowed feature parts](../usage.md#evaluate-selected-properties) and [state keys](../usage.md#select-updates-by-global-state-key). Passing owned JSON to [`Style::parse`](../usage.md#validate-a-style-document) moves sources and metadata into the style. Local cache control through `TiledSource::volatile` remains deferred until a renderer needs it.

### Script support and global state

Dynamic `GlobalState` reads and single unconditional `is-supported-script` predicates use context inputs in the VM. The predicate accepts literals, properties, stringified scalar properties and global strings. It can also select constant numeric or color results. The compiler keeps a program on the tree if a host call could be skipped, repeated, or followed by a guard or another operation that could restart evaluation. Each source occurrence must see the host response in evaluation order.

With `internal-verify-vm`, scalar and paint verification replay the single observed query when checking the tree. A missing, additional or different query fails verification. Exercise callback counts, failed guards, skipped branches, paint samples and archive round trips with `cargo test --locked --features 'internal-testing internal-verify-vm archive' --lib supported_script`.

Two optimizations remain open. Measure whether folding global overrides into prepared scans helps when only a few keys change. Use the layer's reported keys to identify unaffected consumers. For conditional script checks, consider a lazy opcode only if it preserves callback order and reduces work on real labels.

### Projection intervals

For the `globe` shorthand the projection changes from vertical perspective at zoom 11 to Mercator at zoom 12. A renderer could use constant intervals to simplify its bucket cache keys. Investigate exposing the intervals of root properties for a given global state. Check both endpoints and monotonicity through the transition.

## Other performance experiments

- Evaluate equality and membership against columns of MVT dictionary IDs using SIMD or word operations. Compare match masks with the existing [tag and dictionary paths](vm-perf-and-tooling.md#open-experiments).
- Check whether combining a paint color with a separate opacity in the [direct writer](../measurements/composite-endpoints.md#direct-vm-output) saves work. Preserve [renderer precision](../measurements/composite-endpoints.md#renderer-precision) through the final multiplication.
- Measure temporary strings and arrays in tree evaluation of `format`, `concat` and `let` expressions on Wasm before introducing reusable scratch storage.

## Correctness and portability

[Dependency tests](../../tests/dependency_noninterference.rs) vary inputs and keys outside the reported sets. They also check that optimization preserves results and never widens dependencies on generated cases. A proof for arbitrary compositions of `let`, `coalesce`, `case`, `match` and `format` remains open. See [VM equivalence](formal-vm-equivalence.md).

| Open question | Suggested check |
| --- | --- |
| Do native and Wasm evaluations agree? | Compare a fixed corpus on x86-64, arm64 and wasm32, including transcendental functions near stop boundaries and rounding ties. Record any tolerances before considering a deterministic math option. |
| Do accepted inputs fit the target stack? | Run worst-case compilation, evaluation and drop on Wasm as well as the [native limits tests](../../tests/limits.rs). |
| Do string operations agree with JS? | Extend [string tests](../../tests/js_strings.rs) with generated astral characters, combining marks, UTF-16 slice boundaries and locale-sensitive case mappings. |
| Can state overrides change types or exceed limits? | Test default fallback, nonfinite numbers, nested objects and large state dictionaries in feature and global state. |
| Are value conversions and comparisons total? | Check signed zero, subnormals, infinities, NaN, integer limits, whitespace and CSS colors in coercions and ordering. |

## Tracking changes across revisions

- Extend the [specification checks](perf-hardening-formalization.md#verification) with a report of changed operators, property types, defaults, enum values and expression support on each Style Spec update.
- Record the distribution of `Dependencies` flags and state key counts alongside [VM coverage](perf-hardening-formalization.md#test-infrastructure). Track how many layers need reevaluation after a single key changes.
- Supplement [allocation checks](../benchmarks.md#allocation-regression-checks) and [Wasm sizes](../measurements/tile-replay.md#wasm-benchmark-sizes) with per-module size, peak live bytes and maximum stack use.
