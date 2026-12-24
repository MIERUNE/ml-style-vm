---
type: ADR
title: Keep style evaluation independent of the host and rendering backend
status: stable
---

# ADR 0006. Keep style evaluation independent of the host and rendering backend

Accepted on 2026-12-24

## Decision

The public API exposes MapLibre Style semantics, dependencies, diagnostics and evaluation results. It contains no backend formats, spatial I/O or rendering policy. ml2drender is the primary integration and performance test, but its needs alone do not define the API.

A caller should be able to consume results in its own order and storage where the style semantics allow it. Look for unnecessary copies, conversions and repeat scans at that boundary before adding an API.

## GL JS as a design check

Replacing the style evaluator in MapLibre GL JS with ml-style-vm is a thought experiment. We do not intend to ship or maintain a backend for GL JS. The exercise asks where the VM API assumes too much about ml2drender. For example, would a worker have to copy feature data twice or repeat a scan to evaluate paint at two zoom endpoints?

Use [GL JS call sites](https://github.com/MIERUNE/ml-style-vm/blob/833b0280710a728a5d7ed1e4e47be3052ca1dd3f/docs/render/integration/gl-js-api.md) to find these assumptions and GL JS results to check compatibility. A gap in this hypothetical integration alone does not justify a public API change. Identify a concrete cost or limitation for a use case in the table below.

## Current and potential uses

ml2drender on CPU is the only supported host today. The API is meant to serve other uses too. A candidate can justify an addition once it has a working example and a measurement. A candidate that exists only on paper helps review the shape of an API but does not justify adding one. Update the status here when we commit to supporting a candidate.

| Use case | Status | What the caller needs from the VM | What to check in the host |
| --- | --- | --- | --- |
| ml2drender on CPU | Supported | Consume matching features and paint values as a stream. Reuse compiled work across edits. | Measure the first view and subsequent frames separately. Compare pixels and query results. |
| Future GPU renderer | Candidate | Identify shared values and write typed values into caller-owned storage. | Measure attribute bytes, uploads and frame time. The renderer chooses uniforms, buffer layouts and shaders. |
| SVG export | Candidate | Preserve numeric and color precision and identify repeated paint values. | Preserve drawing order and compositing when sharing CSS declarations. Compare output size and rendered appearance. |
| Queries over a tileset | Candidate | Evaluate a predicate independently of visible style layers and identify the attributes it reads. | Select tiles, decode geometry when needed and handle duplicate or clipped features. Compare results with a full scan. |
| Interactive GIS tools such as QGIS | Candidate | Inspect dependencies and diagnostics, evaluate selected features and validate incremental edits. | Adapt native attribute storage, manage undo and redo, and keep the last valid revision usable after a rejected edit. |

## Where responsibilities meet

### Select features before materializing them

For a road query, the host can use [required property keys](../usage.md#find-the-feature-properties-a-style-reads) and [filter constraints](../usage.md#check-when-a-filter-can-match) to narrow a scan. Keep any extra fields needed for IDs, output and other consumers. With `PropertyKeys::All`, retain access to every attribute. Push a condition into a data provider only when its treatment of types, missing values and nulls cannot exclude a valid match. Evaluate the original predicate on the remaining candidates.

For drawing, [`FilterGroup` and `Matches`](../usage.md#retain-matches-by-layer) already retain ordered feature indices by visible layer. A tileset query can instead [compile a standalone filter](../usage.md#compile-a-filter). Zero opacity alone says nothing about membership in that query. The host decides whether drawing, hit testing or label placement still needs a feature.

### Share evaluation without prescribing storage

Consider a data-driven road color that happens to be white for every selected feature. A CPU renderer could share paint, a GPU renderer could set a uniform and an SVG exporter could reuse a CSS declaration. The host decides how to exploit the equality.

Distinguish a constant proven before evaluation from equal results observed during a scan. Only the former can avoid the initial evaluations. The API reports the former today, for example through `PropertyValue::is_feature_constant`. Reporting observed equality is a possible extension that must meet the criteria below. It applies to those rows and inputs only. Reconsider reuse when the selection, zoom, state or style changes. Equal values at two zoom endpoints alone do not prove a constant interval. Proving constancy over a zoom interval from `zoom_stops` and expression structure is an example of a static fact the VM can report without evaluating features.

Keep [streaming and retained results](../usage.md#choose-a-plan) available for callers with different lifetimes. Caller-owned typed paint columns remain an [internal experiment](https://github.com/MIERUNE/ml-style-vm/blob/833b0280710a728a5d7ed1e4e47be3052ca1dd3f/docs/render/integration/renderer-cooperation-and-roadmap.md#paint-columns-and-paired-endpoints). A GIS adapter for columnar input or an opt-in trace explaining a rejected feature would also need a concrete workload before becoming public API.

### Keep editing and resource lifetimes separate

The VM compiles and validates declarations and reports dependencies. Hosts own source data, spatial indexes, caches, editing history and scheduling. Follow [ADR 0002](0002-reactive-state-and-control-api.md) and [ADR 0004](0004-structural-layer-edits.md) when comparing an incremental edit with a fresh compile. A host can use the same dependency information to refresh a map or update an inspector.

## Review criteria for a public API

Apply these criteria to new APIs and to existing ones when they come up for review.

1. Identify the caller, either a supported host or a candidate with a working example, and the specific conversion, allocation, second scan or repeated analysis that the existing plans require.
2. Explain which facts the VM knows that the caller cannot obtain cheaply. Keep backend formats, spatial I/O and rendering policy in the host.
3. Compare equivalent outputs and measure the complete operation, including the cost of preparing inputs and consuming results. Check that the addition preserves `no_std` support and does not add avoidable WebAssembly code size for callers that do not use it. For a diagnostic feature, check the result on a known example and measure the cost when disabled.
4. Check on paper that a second use case, which may be a candidate, can keep its natural access pattern. It does not need an implementation. A faster bulk path should leave a streaming caller free to consume one row at a time.

For example, [paired paint output](https://github.com/MIERUNE/ml-style-vm/blob/833b0280710a728a5d7ed1e4e47be3052ca1dd3f/docs/render/integration/composite-endpoints.md#direct-vm-output) took 18.4–19.5% less time than packing `Value` rows on two Americana tiles in native code and 11.7–12.4% less with Wasm and JS delivery. The [Chicago CPU replay](https://github.com/MIERUNE/ml-style-vm/blob/833b0280710a728a5d7ed1e4e47be3052ca1dd3f/docs/render/integration/typed-paint-frames/README.md) saved at most 1.06% across 21 frames compared with streaming rows. The workloads differ. Use each measurement only for the operation it covers.

## Consequences

- GPU buffer layouts, shader conventions, tile I/O, spatial indexes, host wire formats and a production GL JS backend remain out of scope for `ml-style-vm`.
- New public APIs are added only when a supported host or a working example of a candidate demonstrates a measurable boundary cost or missing semantic fact under the criteria above.
- Future backends (GPU, SVG, tileset query engines and GIS editors) can reuse the same compiled expressions, dependency analysis and incremental edit contracts without breaking streaming CPU callers or inflating WebAssembly builds.
- Move an existing public API that fails these criteria behind `internal-testing` or remove it. Prefer doing so before the 0.2 release, while breaking changes are already planned.
- Typed paint columns stay behind `internal-testing` until a supported host or a working example of a candidate shows a gain over its complete operation.
- Some conversions stay in host adapters even when the VM could perform them. Moving one into the VM needs a measurement.
