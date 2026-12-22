# MapLibre GL JS evaluation calls and VM API coverage

Status — open. Source audit, 2026-12-20.

Reviewed local GL JS 6.23.0 at `09dcd1c147916f91a2c83849f4e41623a99df579`
(Style Spec dependency range `^27.6.0`) against ml-style-vm `2eeec0f`.
Paths below are relative to GL JS `src/`. Counts describe call sites and
conditions. Actual frequencies vary with the style, tile and update sequence.
See [VM usage](../usage.md) and the [current tile prototype](../measurements/renderer.md).

See the [shared renderer API priorities and benchmark contract](renderer-cooperation-and-roadmap.md#renderer-api-priorities).

The [MVT boundary experiment](../measurements/boundary.md) now measures
attribute decoding, composite endpoints and typed output on three fixtures.
Americana exceeds 3× and Liberty stays below 2×. Worker integration, layout
sharing, rich text fidelity and feature-state updates remain open.

## Layer and state edits, 2026-12-22

`LayerEditor::apply_edits` accepts layout, paint, filter and zoom changes for multiple
layers in a single revision. It reports the layers it recompiled and peers in
their old and new layout groups (paint-only edits leave layout groups unchanged).
The four single-edit setters use the same validation and change reporting.
Hosts can update one override with `GlobalState::with_value` or `without_key`
and replace the snapshot with `EvalContext::set_global_state`. Pair each feature
with its state using `with_feature_with_state` or `set_feature_with_state`.
The renderer still owns resource requests, bucket invalidation, transition timing
and frame boundaries. The [ADR 0004](../adr/0004-structural-layer-edits.md)
prototype supports insertion, removal and reordering, and reports previous
positions for every surviving layer. The renderer can replace existing inline GeoJSON
[without recompiling layers](../measurements/structural-edits/session.md#inline-geojson-prototype-2026-12-23).
Simple state defaults and their removal now share the editor's atomic batch.
Projection, sky and light programs can be rebound independently of the layer
list. The [membership probe](../measurements/structural-edits/README.md#overlay-membership-2026-12-23)
covers a new layer and inline GeoJSON source. Remote and clustered source
membership, source option changes, inherited layers and richer state
declarations remain open.
See the [native measurements](../measurements/layer-edits/README.md).

The [Wasm replay check](../measurements/reactive-map/README.md#bounded-replay)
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
| Worker indexing, style/style_layer_index.ts 35–70 | Compile the filter for each updated worker layer. Group by layout, then source and source-layer. | CompiledLayers::filter_groups, layout_group_index and layout_zoom_group_index | Compare worker families after visibility and source partitioning. The corpus check covers grouping by layout and zoom. |
| Tile parse, source/worker_tile.ts 85–127, 193–218 | Read each present source-layer once, including promoted IDs. Test family head visibility with floored minzoom. Recalculate family before populate and again for pending builders before build. | TagTable, Environment::with_filter_zoom, Layer::is_hidden | Host supplies overscaled tile zoom separately from display zoom. Test fractional minzoom since Layer::is_hidden uses the literal bound. |
| Line and fill, data/bucket/line_bucket_builder.ts 136–155, 235 and fill_bucket_builder.ts 51–60, 174 | One head filter per candidate per family. Evaluate optional sort keys after acceptance. Geometry can load after filtering. Paint population follows geometry production. | MatcherScan::evaluate_many returns ordered indices. LayerPlan::filters_only handles full features when IDs or spatial inputs are needed. | Retain feature indices through sorting. Geometry decoding and vertex ranges belong to the host. |
| Symbols, data/bucket/symbol_bucket_builder.ts 107–161 and symbol_bucket.ts 490–514 | Skip when text and icon are absent. Use getTileFilter per family, resolve enabled text and icons per accepted feature. Populate paint at the end of each contiguous run of quads sharing a formatted section. | PropertyPlan, resolves_tokens and resolve_tokens | Keep image availability, section overrides, shaping and placement explicit. A matched feature can yield zero or many paint runs. |
| Property classification, style/properties.ts 469–507, 589–624 | DataDrivenProperty folds constant and camera values at recalculation. Source and composite expressions remain feature-dependent. | Kind, Dependencies::scope, PropertyPlan and PropertyScan | Use dependencies for cache validity, including images, state and sample inputs. Kind alone is insufficient. |
| Paint arrays, data/program_configuration.ts 224–232, 297–307, 550–555, 723–725 | Per enabled binder and emitted range, source evaluates once at zoom 0, composite twice at bucket zoom and zoom + 1. Values fill a vertex range. Cross-faded patterns have a separate path. | The typed column test checks six line and three fill properties per hit and across sorted GL JS vertex ranges. | Extend coverage to other layer types. Leave packing, interpolation and buffer ownership to the renderer. |
| State edits, data/program_configuration.ts 573–599, 736–739 | For each changed ID, visit every recorded position. Update state-dependent binders only, including both composite endpoints. | PropertyScan::evaluate_with_state and LayerScan::evaluate_with_state | Host owns ID to range mapping. Measure sparse updates before proposing a stateful batch API. |

## Benchmark changes before API changes

1. Capture a worker trace for a line, fill and formatted symbol fixture.
   Count family candidates, ordered matches, emitted ranges, source calls,
   composite endpoint pairs, section runs and updates per changed ID.
   Include a shared layout with different paints and a fractional minzoom.
2. Replay equivalent work on both sides. Compare layer IDs, original feature
   indices, endpoints and section values before timing. Report filtering,
   property evaluation and total separately. The current prototype deduplicates
   by filter JSON and evaluates a subset of declarations once per match.
   Its speedups do not predict full worker latency.
3. Compare filter groups plus per-layer PropertyScan against LayerScan::evaluate_many
   where the requested keys and output order permit equivalent work. Charge
   regrouping and output conversion when needed. Measure a JS consumer with
   batch transfer separately from the Wasm-resident loop.
4. If per-feature calls or output materialization dominate, prototype an
   indexed scan accepting ordered, possibly repeated feature indices and
   selected outputs. Test numeric and color columns alongside variable-size
   text. Require matching results and a measured gain before adding public API.

The VM owns expression semantics and evaluation plans. An adapter can own
batch transfer and typed outputs. The renderer owns layout, vertex buffers,
state invalidation and drawing.

## Typed output experiment on 5b34bf8

Start with numbers on the [verified tile workloads](../measurements/renderer.md#typed-output-workload).
The Liberty subset isolates numeric dynamic output. Americana also exercises
color and text, including string defaults on formatted expressions.

- Freeze ordered match indices. Compare consuming PropertyScan values,
  converting those values to preallocated f32 columns and writing the same
  columns from numeric VM results. Check f32 bits against the converted
  baseline, including missing inputs and NaN defaults.
- In src/compiler/mod.rs, Program::eval_with currently wraps the numeric
  result in Value. A sink after PropertyRows::row still pays this cost.
  Count actual VM hits, dictionary memo hits, shared outputs, cached rows
  and tree fallbacks. Preserve these optimizations across variants.
- Keep buffers and plans outside timing. Report the conversion and direct
  paths against each other for equivalent output. The Value-only case
  measures evaluator cost without producing the columns.
- For colors, fix the color space, premultiplication and precision before
  comparing output. Test typed writes separately from JS view creation and
  memory growth. Keep these experiments internal until the gain is measured.
