---
type: ADR
title: "ADR 0003. Incremental updates and atomic style edits"
status: stable
---

# ADR 0003. Incremental updates and atomic style edits

The incremental evaluation contract was accepted on 2026-12-24. Structural edits were proposed on 2026-12-22, revised on 2026-12-23 and accepted on 2026-12-25.

## Decision

An incremental update must evaluate exactly like a fresh compile of the same style with the same inputs. A rejected edit leaves the last valid revision usable.

The VM validates a single style document, reuses compiled expressions across revisions, applies atomic layer edits and reports dependencies. The host decides which declarations changed and chooses the update path. Callers that already know the changed fields can submit edits directly. See [ml2drender session reconciliation](https://github.com/MIERUNE/ml2drender/blob/main/docs/issues/session-reconciliation.md) for one implementation.

## Choosing an incremental path

| Change | Host action |
| --- | --- |
| Equal declarations | Keep the compiled style without calling the VM |
| View, state or image availability | Select consumers using [evaluation inputs](../usage.md#inspect-evaluation-inputs) and [state keys](../usage.md#select-updates-by-feature-state-key) |
| Inline GeoJSON data with unchanged source options | Reuse the [compiled source options](#source-data-and-validation) and update the data on the host |
| Paint, layout, filter or zoom bounds | Batch `LayerEdit::paint`, `layout`, `filter` or `zoom_range` in [one revision](#atomic-layer-edits) |
| Layer order | Use `LayerEdit::move_layer` and track [surviving layers](#drawing-order-and-cache-identity) |
| Membership of non-`ref` layers and supported sources | Batch `LayerEdit::add_layer`, `remove_layer`, `add_source` or `remove_source` after [validating new sources](#source-data-and-validation) |
| Simple state defaults | Apply `LayerEdit::set_state_default` or `remove_state_declaration` and [refresh consumers](#state-declarations-and-runtime-overrides) |
| Bindings, richer state records, sprite, glyphs, terrain or other unsupported changes | Compile the complete document with a retained [`StyleCompiler`](../usage.md#compile-successive-revisions) |

The host supplies the state of the feature being evaluated. An empty dependency set can skip work only when the analysis rules out computed reads.

Use the editor only when the batch expresses the same change as the complete document. On the full compilation path, check `Compilation::into_result()` before replacing the last valid style.

For example, a legacy `ref` child inherits its parent's filter in the declared style. [The editor freezes inherited fields](../../src/style/edits/tests.rs) when it is created. Editing only the parent can leave the child with the old filter. Expand the edits to affected children or compile the document again.

## Atomic layer edits

[`LayerEditor::apply_edits`](../usage.md#apply-a-batch-of-layer-edits) applies [`LayerEdit` operations](../../src/style/edits.rs) in input order and commits them as one revision. A batch can mix structural and property changes. Positions refer to layer IDs. Passing `None` for `before` places the layer on top.

Source references are checked against the final batch. For example, a layer can be added before its source in the same batch. Removing both also works in either order. Removing only the source while a layer still uses it rejects the entire batch, including any property edits.

### Drawing order and cache identity

`LayerChanges` exposes its lists as borrowed, read-only slices. This preserves the ordering used by `is_paint_only()` and prevents consuming a list from changing the result of `order_changed()`. Indices refer to the final layer list except for removed layers.

- `removed()` records previous indices of layers that no longer exist.
- `inserted()` records final indices of added layers.
- `order_changed()` reports a net change in layer identities or order, including removal of every layer. Source edits alone leave the order unchanged.
- `previous_index(index) -> Option<usize>` maps a surviving layer to its previous position. Insertions, including replacements, have no predecessor. The editor keeps the mapping and its insertion sentinel private.
- The editor reports removed, added and replaced source IDs, changed defaults and every layer whose bindings changed, including layers with unchanged syntax.

`layout_group_index` and `layout_zoom_group_index` must each identify the same first member in drawing order as a fresh compile. Inserting, removing or moving a layer can change the first member of a group, or split or merge groups. `affected()` includes the members of every such group. A shift in numbering alone does not mark a layer as affected.

The [GL JS audit](../issues/gl-js-api.md) separates VM edit results from renderer invalidation. A paint change can still require new per-feature data.

### Source data and validation

The [lint and compilation proposal](../issues/lint-and-compilation.md) covers hosts that need to inspect additional warnings before accepting a compiled source. The current contract below uses ordinary validation.

Use [`Source::parse(id, input)`](../../src/source/mod.rs) to validate an owned source declaration before staging a new source. The standalone and full style paths share source checks and expression compilation. The ID identifies diagnostics. Errors include warnings in document order. Warnings alone allow parsing to succeed, so valid video and custom sources yield `Source::Unsupported`. The host decides whether it can use them. The VM checks the shape of the GeoJSON `data` field and limits expression depth. It leaves feature geometry validation to the host and moves inline data into the result without walking or copying the feature collection.

The host owns the resulting source, including compiled filters and cluster properties. It can consume the data when building an index. [`LayerEdit::add_source(id, &source)`](../../src/style/edits.rs) copies [`SourceMetadata`](../../src/source/mod.rs) into a non-exhaustive edit variant. Only GeoJSON carries `line_metrics`. The host can release the source before applying the edit. The edit borrows only the ID. Unsupported types yield `None`. The editor retains no source payload or compiled source expressions. The host checks any type-specific removal policy before issuing `LayerEdit::remove_source`.

The editor checks each inserted layer against the final source metadata and rejects a removal that would leave a layer without its source. Publish staged sources only after the entire batch succeeds. The host decides whether feature IDs retain their meaning across a source replacement. See the [session policy question](https://github.com/MIERUNE/ml2drender/blob/main/docs/issues/session-reconciliation.md#open-questions).

### State declarations and runtime overrides

Translate a declaration of the form `{default: value}` and its removal to separate operations. A declared null remains distinct from deleting the declaration. Keep richer state records on the full path until they round-trip exactly. Runtime `globalState` overrides continue to use the existing evaluation path. A null or absent override reveals the default.

Validate and bind against final defaults before compiling inserted layers. Rebind existing consumers of changed keys, even under a current override, so clearing the override reveals the new value. Include root readers such as projection. The editor's `Reuse::fixed_state` assumption only holds when defaults are unchanged. Use conservative invalidation for unknown dependencies and fall back when root readers cannot be refreshed.

The editor stages final writes by key. It compares declared values, including the presence of a key, and reports `LayerChanges::changed_defaults()`. The editor indexes the layers that read defaults and refreshes filter, layout (including visibility) and paint sections separately. Incomplete layers refresh all three sections. A change to defaults starts a new program cache even when no current layer reads the changed keys. Otherwise a later edit could reuse a previously cached binding.

When refreshing built-in paint, the editor reuses the previous program and declaration metadata for each untouched property whose expression reads no changed default. A reused expression that reads global state can keep an older defaults object alive until the expression is released. The editor still visits the paint declarations and rebuilds transition metadata. A previously incomplete paint section is compiled in full because the editor tracks failures by section.

## Cost of an update

A retained compiler still checks unchanged layers for equality. On Americana (384 layers), [compiling a revision](../measurements/structural-edits/README.md) with or without one additional overlay and source took about 5.3 ms of thread CPU. A `serde_json` equality pass alone took 2.2–2.6 ms. In a profile of repeated additions and removals, equality and key lookups accounted for 66% of samples, hashing for 10% and nesting checks for 8%. Editing one paint property on an existing overlay took 7 µs.

The editor targets one pass over the layer order plus work on edited declarations, dependent expressions and affected groups. It should avoid traversing unchanged JSON trees. Measure source processing separately.

## Verification

The [layer editor tests](../../src/style/edits/tests.rs) check layer order, source membership, declared defaults and group indices after edits. They compare invalid insertions with `validate` and check that a rejected batch preserves the last accepted revision.

A separate [generated sequence check at `1a00a3f`](https://github.com/MIERUNE/ml-style-vm/blob/1a00a3f91c1ab412045ce5d5bdbf5474048a366a/src/style/edits/tests/sequences.rs) applies the same changes to an independent JSON document and to `LayerEditor`. After each accepted batch it checks the predecessor mapping and compares layer order, both group indices, zoom bounds and evaluation results with `CompiledLayers::compile`. It also covers moves on local Liberty and Americana snapshots.

Check both move directions, inherited values, property removal and repeated edits against fresh compilation. The [structural probe](../measurements/structural-edits/README.md) covers moves. Its [membership probe](../measurements/structural-edits/README.md#overlay-membership-2026-12-23) met the 50 µs VM thread CPU target on Americana for the measured overlay changes. The [native measurements](../measurements/layer-edits/README.md) cover compilation. The [renderer measurements](https://github.com/MIERUNE/ml2drender/blob/main/docs/measurements/reactive-map/README.md) cover host updates and replay.
