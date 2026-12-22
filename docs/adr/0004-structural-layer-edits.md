# ADR 0004. Add and remove layers and sources through the layer editor

Proposed on 2026-12-22

## Current API

[`LayerEditor::apply_edits`](../usage.md#apply-a-batch-of-layer-edits) accepts
paint, layout, filter and zoom-range changes on existing layers. For a
different layer list or a change to a source, pass the complete document
to a retained [`StyleCompiler`](../usage.md#compile-successive-revisions).
Use `Compilation::into_result()` before replacing the last valid style.

## Context

[ADR 0002](0002-reactive-state-and-control-api.md#choosing-an-incremental-path)
describes when to choose each path. The compiler already reuses the
compiled data of unchanged layers. It still has to prove that each of them is
unchanged. On Americana (384 layers), adding one overlay layer and source
costs about 5.3 ms of thread CPU. The same revision without the overlay costs
about the same. A `serde_json` equality pass over all layers alone takes
2.2–2.6 ms. In a `sample` profile of repeated add and remove, JSON equality and
its key lookups took about 66% of the samples. Hashing JSON for program keys
took 10% and nesting checks took 8%. Compiling the overlay layer itself
through `LayerEditor` takes 7 µs. See the [measurement](../measurements/structural-edits/README.md).

Declarative bindings add and remove layers often. Svelte `{#if}` blocks,
scoped overlays and drawing tools mount layers on top of a large base style.
The renderer session already knows which layers are the same, because
capture shares unchanged subtrees by reference. The VM should not need to
compare them again.

## Proposed operations

The proposed variants would extend [`LayerEdit`](../../src/style/edits.rs)
with the following operations. Here `J` stands for `serde_json::Value`.

```rust
LayerEdit::AddLayer { layer: J, before: Option<&str> }
LayerEdit::RemoveLayer { id: &str }
LayerEdit::MoveLayer { id: &str, before: Option<&str> }
LayerEdit::AddSource { id: &str, source: J }
LayerEdit::RemoveSource { id: &str }
```

`before: None` places the layer on top. Operations apply in input order.
Positions refer to IDs, never indices, so a declarative diff can express
them without knowing the editor's numbering. One `apply_edits` batch may mix
structural and property edits and still produces one revision.

### Reactive guarantees

The extension would need to satisfy the following rules.

1. The result evaluates exactly like a fresh compile of the final document.
   This includes `layout_group_index` and `layout_zoom_group_index`. It is the
   ADR 0002 contract, now including structure.
2. A batch is atomic. Any error leaves the previous revision intact, so a
   rejected snapshot keeps the last frame.
3. Validation runs on the final state of the batch. Removing a source and
   the layers using it in one batch succeeds in either order. Adding a layer
   before its source in the same batch succeeds.
4. Unsupported cases fail with a diagnostic and change nothing. The caller
   falls back to `StyleCompiler`, which stays the general path. These cases
   include a `ref` on an added layer, removing a layer that remaining `ref`
   layers inherit from, and changes to state defaults, sprite, glyphs,
   terrain or other root sections.
5. Cost grows with the edited layers plus one integer pass over the layer
   list. Unchanged layer declarations are not traversed.

### Indices and change reports

Indices in `LayerChanges` refer to the layer list after the batch.
The proposal adds two fields and a lookup method.

- `removed`: indices before the batch of layers that no longer exist.
- `inserted`: indices after the batch of added layers.
- `previous_index(index) -> Option<usize>`: the index before the batch, for
  migrating renderer caches keyed by position. Keying by ID avoids the need.

Group indices name the first member in drawing order. Inserting, removing or
moving a layer can change the first member of a group, or split or merge
groups. `affected` includes the members of every such group. A shift in
numbering alone does not mark a layer as affected.

### Validation

Move the per-layer part of `check_with_cache` into one function used by
both full validation and the editor. That function covers source
compatibility, `source-layer`, zoom bounds, properties and filter state.
The editor runs it on added layers. Moved layers keep their diagnostics,
because no layer check depends on position. The editor keeps source
declarations without the `data` field, enough for layer checks such as
`lineMetrics`. It still never retains source data. `RemoveSource` fails while
a remaining layer uses the source, as in GL JS.

## Integration and acceptance criteria

- The TypeScript session would translate insertions, removals and moves
  into structural edits. It would still fall back to
  `setStyle` for large reorders or unsupported changes. The ml2drender
  binding needs serialized forms of the new operations.
- Test random sequences of the new operations on Liberty, Americana and
  synthetic styles with shared layouts. After each accepted batch, compare
  layers and group indices with [`CompiledLayers::compile`](../../src/style/mod.rs)
  on the final document. Check diagnostics for added layers against
  `validate`. After each rejected batch, compare with the last accepted revision.
- The target for adding or removing one overlay layer and its source on
  Americana is under 50 µs of thread CPU. The [existing probe](../measurements/structural-edits/README.md)
  measured about 5.3 ms for the full document and 7 µs for a paint edit.
  The structural operation through the editor has yet to be measured.

## Open questions

- A GeoJSON source with `clusterProperties` compiles expressions into
  `CompiledStyle::geojson`. The editor returns only `CompiledLayers` today.
  Either expose compiled options for added sources from the editor, or
  reject such sources until the renderer needs them.
- Replacing a source with the same ID (`RemoveSource` then `AddSource`)
  must invalidate renderer resources. The VM can only report it.
