---
type: ADR
title: "ADR 0004. Apply structural style changes from a map snapshot"
status: stable
---

# ADR 0004. Apply structural style changes from a map snapshot

Proposed on 2026-12-22, revised on 2026-12-23 and accepted on 2026-12-25.

## Decision

[`LayerEditor::apply_edits`](../usage.md#apply-a-batch-of-layer-edits) accepts changes to layer membership, properties, filters, zoom ranges, drawing order, source declarations and state defaults. For unsupported changes, compile the complete document with a retained [`StyleCompiler`](../usage.md#compile-successive-revisions). Check `Compilation::into_result()` before replacing the last valid style.

## Scope

The editor batches membership and order changes for non-ref layers with property, source metadata and simple state default edits. Each surviving layer has a predecessor. Insertions and same-name replacements start a new generation. The [VM probe](../measurements/structural-edits/README.md) checks both move directions against a fresh compile.

## Context

[ADR 0002](0002-reactive-state-and-control-api.md#choosing-an-incremental-path) describes when to choose each path. The compiler already reuses the compiled data of unchanged layers. It still has to prove that each of them is unchanged. On Americana (384 layers), adding one overlay layer and source costs about 5.3 ms of thread CPU. The same revision without the overlay costs about the same. A `serde_json` equality pass over all layers alone takes 2.2–2.6 ms. In a `sample` profile of repeated add and remove, JSON equality and its key lookups took about 66% of the samples. Hashing JSON for program keys took 10% and nesting checks took 8%. Changing one paint property on an existing overlay through `LayerEditor` took 7 µs in that run. See the [measurement](../measurements/structural-edits/README.md).

## Operations

See [ml2drender’s session design](https://github.com/MIERUNE/ml2drender/blob/main/docs/issues/session-reconciliation.md) for snapshot comparison, source staging, cache identity and recovery.

### VM operations

[`LayerEdit`](../../src/style/edits.rs) supports the following operations. Here `J` stands for `serde_json::Value`.

```rust
LayerEdit::AddLayer { layer: J, before: Option<&str> }
LayerEdit::RemoveLayer { id: &str }
LayerEdit::MoveLayer { id: &str, before: Option<&str> }
LayerEdit::add_source(id: &str, source: &Source) -> Option<LayerEdit>
LayerEdit::remove_source(id: &str) -> LayerEdit
LayerEdit::SetStateDefault { key: &str, value: J }
LayerEdit::RemoveStateDeclaration { key: &str }
```

`before: None` places the layer on top. Operations apply in input order. Positions refer to IDs, never indices, so a declarative diff can express them without knowing the editor's numbering. One `apply_edits` batch may mix structural and property edits and still produces one revision.

### Reactive guarantees

1. The result evaluates exactly like a fresh compile of the final document. This includes `layout_group_index` and `layout_zoom_group_index`. It is the ADR 0002 contract, now including structure.
2. A batch is atomic. Any error leaves the previous revision intact, so a rejected snapshot keeps the last frame.
3. Validation runs on the final state of the batch. Removing a source and the layers using it in one batch succeeds in either order. Adding a layer before its source in the same batch succeeds.
4. Distinguish unsupported changes from invalid ones. Use the full path for unresolved inheritance through `ref`, unsupported state declarations, sprite, glyphs, terrain and other unhandled root changes.
5. Target one pass over the order plus work on edited declarations, their dependent expressions and affected groups. Avoid walking unchanged JSON trees. Account separately for source processing.

### Drawing order and cache identity

Expose the lists in `LayerChanges` as borrowed, read-only slices. This preserves the ordering used by `is_paint_only()` and prevents consuming a list from changing the result of `order_changed()`. Indices refer to the final layer list except for removed layers.

- `removed()` records previous indices of layers that no longer exist.
- `inserted()` records final indices of added layers.
- `order_changed()` reports a net change in layer identities or order, including removal of every layer. Source edits alone leave the order unchanged.
- `previous_index(index) -> Option<usize>` maps a surviving layer to its previous position. Insertions, including replacements, have no predecessor. The editor keeps the mapping and its insertion sentinel private.
- Report removed, added and replaced source IDs, changed defaults and every layer whose bindings changed, including layers with unchanged syntax.

Group indices name the first member in drawing order. Inserting, removing or moving a layer can change the first member of a group, or split or merge groups. `affected()` includes the members of every such group. A shift in numbering alone does not mark a layer as affected. Both public group indices stay equal to the first matching index in a fresh compilation.

### Source data and validation

Use [`Source::parse(id, input)`](../../src/source/mod.rs) to validate an owned source declaration before staging a new source. The standalone and full style paths share source checks and expression compilation. The ID identifies diagnostics. Errors include warnings in document order. Warnings alone allow parsing to succeed, so valid video and custom sources yield `Source::Unsupported`. The host decides whether it can use them. The VM checks the shape of the GeoJSON `data` field and limits expression depth. It leaves feature geometry validation to the host and moves inline data into the result without walking or copying the feature collection.

The host owns the resulting source, including compiled filters and cluster properties. It can consume the data when building an index. [`LayerEdit::add_source(id, &source)`](../../src/style/edits.rs) copies [`SourceMetadata`](../../src/source/mod.rs) into a non-exhaustive edit variant. Only GeoJSON carries `line_metrics`. The host can release the source before applying the edit. The edit borrows only the ID. Unsupported types yield `None`. The editor retains no source payload or compiled source expressions. The host checks any type-specific removal policy before issuing `LayerEdit::remove_source`.

The editor checks each inserted layer against the final source metadata and rejects a removal that would leave a layer without its source. Publish staged sources only after the entire batch succeeds.

### State declarations and runtime overrides

Translate a declaration of the form `{default: value}` and its removal to separate operations. A declared null remains distinct from deleting the declaration. Keep richer state records on the full path until they round-trip exactly. Runtime `globalState` overrides continue to use the existing evaluation path. A null or absent override reveals the default.

Validate and bind against final defaults before compiling inserted layers. Rebind existing consumers of changed keys, even under a current override, so clearing the override reveals the new value. Include root readers such as projection. The editor's `Reuse::fixed_state` assumption only holds when defaults are unchanged. Use conservative invalidation for unknown dependencies and fall back when root readers cannot be refreshed.

The editor stages final writes by key. It compares declared values, including the presence of a key, and reports `LayerChanges::changed_defaults()`. The editor indexes the layers that read defaults and refreshes filter, layout (including visibility) and paint sections separately. Incomplete layers refresh all three sections. A change to defaults starts a new program cache even when no current layer reads the changed keys. Otherwise a later edit could reuse a previously cached binding.

## Verification

The [generated edit sequences](../../src/style/edits/tests/sequences.rs) apply the same changes to an independent JSON document and to `LayerEditor`. After an accepted batch the tests check the predecessor mapping and compare layer order, both group indices, zoom bounds and evaluation results with `CompiledLayers::compile`. After an invalid insertion they compare the diagnostics with `validate` and the editor with the last accepted revision. The tests also check source membership, layer lookup and declared defaults.

The synthetic case runs in the native suite. The [public style check](../development.md#property-tests) also moves layers in Liberty and Americana and needs local snapshots. The [membership probe](../measurements/structural-edits/README.md#overlay-membership-2026-12-23) met the 50 µs VM thread CPU target on Americana for the measured overlay changes.

## Host responsibility

The host decides whether feature IDs retain their meaning across a source replacement. See the [session policy question](https://github.com/MIERUNE/ml2drender/blob/main/docs/issues/session-reconciliation.md#open-questions).
