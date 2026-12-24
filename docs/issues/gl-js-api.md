---
type: Issue
title: MapLibre GL JS evaluation calls and VM API coverage
status: draft
---

# MapLibre GL JS evaluation calls and VM API coverage

Source audit, 2026-12-20. The VM coverage below includes subsequent
changes to the public API and worker tests.

Reviewed local GL JS 6.23.0 at `09dcd1c147916f91a2c83849f4e41623a99df579`
(Style Spec dependency range `^27.6.0`) against ml-style-vm `2eeec0f`.
Paths below are relative to GL JS `src/`. Counts describe call sites and
conditions. Actual frequencies vary with the style, tile and update sequence.
See [VM usage](../usage.md) and the [current tile prototype](../measurements/renderer.md).

See the [shared renderer API priorities and benchmark contract](renderer-cooperation-and-roadmap.md#renderer-api-priorities).

The [MVT boundary experiment](../measurements/boundary.md) now measures
attribute decoding, composite endpoints and typed output on three fixtures.
Americana exceeds 3× and Liberty stays below 2× on that workload.
The [worker comparisons](#differential-checks-2026-12-22) cover line and
fill data. End-to-end scheduling and formatted symbols remain open.

## Layer and state edits, 2026-12-22

`LayerEditor::apply_edits` accepts layout, paint, filter and zoom changes for multiple
layers in a single revision. It reports the layers it recompiled and peers in
their old and new layout groups (paint-only edits leave layout groups unchanged).
The four single-edit setters use the same validation and change reporting.
Hosts can update one override with `GlobalState::with_value` or `without_key`
and replace the snapshot with `EvalContext::set_global_state`. Pair each feature
with its state using `with_feature_and_state` or `set_feature_and_state`.
The renderer still owns resource requests, bucket invalidation, transition timing
and frame boundaries. The [ADR 0004](../decisions/0004-structural-layer-edits.md)
prototype supports insertion, removal and reordering, and reports previous
positions for every surviving layer. The renderer can replace existing inline GeoJSON
[without recompiling layers](https://github.com/MIERUNE/ml-style-vm/blob/833b0280710a728a5d7ed1e4e47be3052ca1dd3f/docs/measurements/structural-edits/session.md#inline-geojson-prototype-2026-12-23).
Simple state defaults and their removal now share the editor's atomic batch.
Projection, sky and light programs can be rebound independently of the layer list. The [membership probe](../measurements/structural-edits/README.md#overlay-membership-2026-12-23) covers a new layer and inline GeoJSON source. [ml2drender #335](https://github.com/MIERUNE/ml2drender/pull/335) added remote and clustered sources to session edits. Use `LayerEdit::add_source` and `LayerEdit::remove_source` for every supported type. Existing source option changes, inherited layers and richer state declarations remain open. See the [native measurements](../measurements/layer-edits/README.md).

The [Wasm replay check](https://github.com/MIERUNE/ml-style-vm/blob/833b0280710a728a5d7ed1e4e47be3052ca1dd3f/docs/measurements/reactive-map/README.md#bounded-replay)
found that reapplying the entire edit history made cache expiry depend on
the number of prior updates. [ml2drender #271](https://github.com/MIERUNE/ml2drender/pull/271)
(`541cbe9`) bounds restoration to at most one batch (zero batches when edits
restore the base declaration), preserves clearing inherited `ref` fields, and
leaves the previous revision intact on rejected edits. No VM change was needed.

## Differential checks, 2026-12-22

The [corpus test](../measurements/strict-corpus-oracle.md#layout-groups-property-scans-and-symbols)
checks ordered layer groups against Style Spec JS, mixed property scans against
JS values, and text and icon templates against GL JS's substitution helper.
The [worker tile test](../measurements/worker-tiles.md) checks visible
layout families, ordered hits and paint across GL JS line and fill vertex ranges.
The [state fixtures](../measurements/worker-tiles.md#sparse-feature-state-updates)
check repeated IDs and sparse updates. Geometry generation, shaping and
placement still require renderer-level comparisons.

## Calls and coverage

| Phase and source | Work unit | Existing VM support | Remaining work |
|---|---|---|---|
| Main update, style/style.ts 787–811 and style/style_layer.ts 335–368 | Update transitions on changed paint layers. Recalculate layout and transitioning paint for every layer in order before the visibility test on this update path. | Environment, PropertyValue dependencies and scope, PropertyPlan | Keep transition time, previous values, visibility and scheduling in the host. Avoid repeating environment-only work per feature. |
| Edits, style/style.ts 357–446, 1383–1408, 1468–1480 | Filter changes update the layer. Paint edits may require relayout. Changed global keys affect source reloads, individual paint values and visibility separately. | StyleCompiler retains the prior revision. EvalContext supplies global state. | Track affected keys and host resources. Expression reuse alone does not tell a host which buckets to rebuild. |
| Worker indexing, style/style_layer_index.ts 35–70 | Compile the filter for each updated worker layer. Group by layout, then source and source-layer. | CompiledLayers::filter_groups, layout_group_index and layout_zoom_group_index | The [worker test](../measurements/worker-tiles.md#what-is-compared) checks visible families by source layer. Extend it to more styles. |
| Tile parse, source/worker_tile.ts 85–127, 193–218 | Read each present source-layer once, including promoted IDs. Test family head visibility with floored minzoom. Recalculate family before populate and again for pending builders before build. | TagTable, Environment::with_filter_zoom, Layer::is_hidden | Host supplies overscaled tile zoom separately from display zoom. Test fractional minzoom since Layer::is_hidden uses the literal bound. |
| Line and fill, data/bucket/line_bucket_builder.ts 136–155, 235 and fill_bucket_builder.ts 51–60, 174 | One head filter per candidate per family. Evaluate optional sort keys after acceptance. Geometry can load after filtering. Paint population follows geometry production. | [`FilterGroup::evaluate_many` and `Matches::features_for`](../usage.md#retain-matches-by-layer) give ordered indices. `LayerPlan::filters_only` handles full features when IDs or spatial inputs are needed. | Retain feature indices through sorting. Geometry decoding and vertex ranges belong to the host. |
| Symbols, data/bucket/symbol_bucket_builder.ts 107–161 and symbol_bucket.ts 490–514 | Skip when text and icon are absent. Use getTileFilter per family, resolve enabled text and icons per accepted feature. Populate paint at the end of each contiguous run of quads sharing a formatted section. | PropertyPlan, resolves_tokens and resolve_tokens | Keep image availability, section overrides, shaping and placement explicit. A matched feature can yield zero or many paint runs. |
| Property classification, style/properties.ts 469–507, 589–624 | DataDrivenProperty folds constant and camera values at recalculation. Source and composite expressions remain feature-dependent. | Kind, Dependencies::scope, PropertyPlan and PropertyScan | Use dependencies for cache validity, including images, state and sample inputs. Kind alone is insufficient. |
| Paint arrays, data/program_configuration.ts 224–232, 297–307, 550–555, 723–725 | Per enabled binder and emitted range, source evaluates once at zoom 0, composite twice at bucket zoom and zoom + 1. Values fill a vertex range. Cross-faded patterns have a separate path. | The typed column test checks six line and three fill properties per hit and across sorted GL JS vertex ranges. | Extend coverage to other layer types. Leave packing, interpolation and buffer ownership to the renderer. |
| State edits, data/program_configuration.ts 573–599, 736–739 | For each changed ID, visit every recorded position. Update state-dependent binders only, including both composite endpoints. | PropertyScan::evaluate_with_state and LayerScan::evaluate_with_state | Host owns ID to range mapping. Measure sparse updates before proposing a stateful batch API. |

## Benchmark changes before API changes

1. Extend the [worker fixtures](../measurements/worker-tiles.md) to formatted
   symbols and fractional minimum zooms. Include layers with a shared
   layout and different paints. Count candidates, hits, sort order, paint
   ranges, section runs and updates per changed ID.
2. Compare layer IDs, original feature indices, composite endpoints and
   section values before timing. Report filtering, property evaluation
   and the complete worker path separately.
3. Compare filter groups plus per-layer `PropertyScan` with
   `LayerScan::evaluate_many` where both produce equivalent rows. Include
   regrouping, output conversion and delivery to a JS consumer.
4. Test indexed scans on ordered, possibly repeated indices and variable-size
   text if calls or output materialization dominate.

## Typed output experiment on 5b34bf8

The [original workload](../measurements/renderer.md#typed-output-workload)
isolated numeric dynamic output on Liberty and included color and text on
Americana. The [direct VM writer](https://github.com/MIERUNE/ml-style-vm/blob/833b0280710a728a5d7ed1e4e47be3052ca1dd3f/docs/render/integration/composite-endpoints.md#direct-vm-output)
now compares packed, typed and direct output for numbers and premultiplied
colors. It preserves shared results, cache hits and property defaults.
The [Chicago replay](https://github.com/MIERUNE/ml-style-vm/blob/833b0280710a728a5d7ed1e4e47be3052ca1dd3f/docs/render/integration/typed-paint-frames/README.md) follows
one line layer through CPU drawing on native and Wasm SIMD. The writer
remains internal. The [renderer benchmarks](renderer-benchmark.md) still
need to account for GL JS worker messages and GPU uploads.

The VM owns expression semantics and evaluation plans. An adapter can own
batch transfer and typed outputs. The renderer owns layout, vertex buffers,
state invalidation and drawing.
