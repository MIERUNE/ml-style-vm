---
type: ADR
title: Apply structural style changes from a map snapshot
status: draft
---

# ADR 0004. Apply structural style changes from a map snapshot

Proposed on 2026-12-22, revised on 2026-12-23

## Current API

[`LayerEditor::apply_edits`](../usage.md#apply-a-batch-of-layer-edits) accepts
changes to layer membership, properties, filters, zoom ranges, drawing order,
source declarations and state defaults.
For unsupported changes, compile the complete document with a retained
[`StyleCompiler`](../usage.md#compile-successive-revisions). Check
`Compilation::into_result()` before replacing the last valid style.

## Prototype scope

The prototype adds, removes and moves non-ref layers in the same transaction as property and state edits. The VM accepts source IDs, types and `lineMetrics`. The host owns payloads, URL resolution, tile requirements and promoted IDs. The session stages vector, raster, raster-dem, image and GeoJSON sources, including URL-backed data. It checks the new declaration in isolation and shares source construction with full style compilation. Changes to existing source options still use full compilation.

Each surviving layer has a predecessor in the editor. Insertions and
same-name replacements start a new generation. The renderer allocates
monotonic IDs for layers and layout groups within the handle. A surviving
member with unchanged filter and layout can transfer a group's ID. The
renderer compares required inputs and frees retired buckets, transitions
and source state. Its ID maps contain only live groups. New vector consumers
can widen the attributes required by the decoder and force a tile reload.

For existing inline GeoJSON sources with unchanged options, the session can send changed features and removed IDs. This requires unique stable IDs, the same order among survivors and append-only insertions. Filtering, clustering, generated IDs, ambiguous IDs, reordering and dense changes use whole-source replacement. The [GeoJSON submission probe](https://github.com/MIERUNE/ml-style-vm/blob/833b0280710a728a5d7ed1e4e47be3052ca1dd3f/docs/measurements/structural-edits/geojson-submit.md) compares wire size and frame latency. The renderer stages both kinds of data changes before applying declaration edits. A data-only batch skips the layer editor. The session retains the latest complete capture per source for replay and keeps the previous frame's query results until presentation.

The [VM probe](../measurements/structural-edits/README.md) checks both move
directions against a fresh compile. The [session probe](https://github.com/MIERUNE/ml-style-vm/blob/833b0280710a728a5d7ed1e4e47be3052ca1dd3f/docs/measurements/structural-edits/session.md)
measures patch sizes. The prototype now accepts simple default declarations
and their removal in the same batch. The session falls back when entering
or leaving scoped mode changes the encoding of reserved base names.

## Context

[ADR 0002](0002-reactive-state-and-control-api.md#choosing-an-incremental-path)
describes when to choose each path. The compiler already reuses the
compiled data of unchanged layers. It still has to prove that each of them is
unchanged. On Americana (384 layers), adding one overlay layer and source
costs about 5.3 ms of thread CPU. The same revision without the overlay costs
about the same. A `serde_json` equality pass over all layers alone takes
2.2–2.6 ms. In a `sample` profile of repeated add and remove, JSON equality and
its key lookups took about 66% of the samples. Hashing JSON for program keys
took 10% and nesting checks took 8%. Changing one paint property on an
existing overlay through `LayerEditor` took 7 µs in that run.
See the [measurement](../measurements/structural-edits/README.md).

Declarative bindings add and remove layers often. Svelte `{#if}` blocks,
scoped overlays and drawing tools mount layers on top of a large base style.
Sharing helps when array positions stay fixed. In the [session probe](https://github.com/MIERUNE/ml-style-vm/blob/833b0280710a728a5d7ed1e4e47be3052ca1dd3f/docs/measurements/structural-edits/session.md),
moving a single base layer left only 10 of 384 captured references intact.
Changing just the overlay anchor or a declared default sent the entire
style to the backend, including 1 MiB of unchanged inline GeoJSON.

## Proposed operations

Keep `MapSession`, `MapSnapshot` and scoped overlays declarative.
The [session](https://github.com/MIERUNE/ml2drender/blob/250562fbb50d22fe93c270d33fda1ef7008c672f/docs/interactive-map-api.md)
owns composition, anchor resolution, pending work and presentation.
Compare the latest candidate with the last applied snapshot. Match unique
layer IDs within each scope and overlay fragments by scope before comparing
their fields. Preserve mutable input capture. A matching ID alone says
nothing about the contents. Use the full path for ambiguous IDs or a
change in escaping of base IDs that cannot be mapped safely.

### One renderer transaction

Both bindings send a renderer-owned `StyleEdit` batch with base and target
style revisions. A view or runtime override can advance the session
revision without changing the style revision on the handle. The renderer
checks the base against the live handle, translates declarations into VM
edits and stages validation, compilation, source indexes and cache changes.
The session publishes the result together with the matching view and overrides.
A data-only batch can skip layer compilation entirely.
Keep the existing public `editLayers` calls working through an adapter.

On a stale base, expired handle without an equivalent base, or unsupported
operation, rebuild from the latest complete captured snapshot. A rejected
edit leaves the previous revision intact. Never retry invalid input through
a more permissive parser. Recheck that the candidate is still current after
asynchronous work. Preserve the previous frame and its query index until a
new frame is presented. Recovery must include current source data and order.
The projection snapshot omits inline data and a last-write map of property
edits cannot reconstruct structural changes.

Use separate set and remove operations in the internal patch. A missing
field removes its declaration. An explicit JSON null must pass through
normal document validation. Keep the full path if the VM representation
would turn it into a removal. Legacy public edits retain their null semantics.

### VM operations

The prototype adds these declaration operations to
[`LayerEdit`](../../src/style/edits.rs). Here `J` stands for `serde_json::Value`.

```rust
LayerEdit::AddLayer { layer: J, before: Option<&str> }
LayerEdit::RemoveLayer { id: &str }
LayerEdit::MoveLayer { id: &str, before: Option<&str> }
LayerEdit::add_source(id: &str, source: &Source) -> Option<LayerEdit>
LayerEdit::remove_source(id: &str) -> LayerEdit
LayerEdit::SetStateDefault { key: &str, value: J }
LayerEdit::RemoveStateDeclaration { key: &str }
```

`before: None` places the layer on top. Operations apply in input order.
Positions refer to IDs, never indices, so a declarative diff can express
them without knowing the editor's numbering. One `apply_edits` batch may mix
structural and property edits and still produces one revision.

### Reactive guarantees

1. The result evaluates exactly like a fresh compile of the final document.
   This includes `layout_group_index` and `layout_zoom_group_index`. It is the
   ADR 0002 contract, now including structure.
2. A batch is atomic. Any error leaves the previous revision intact, so a
   rejected snapshot keeps the last frame.
3. Validation runs on the final state of the batch. Removing a source and
   the layers using it in one batch succeeds in either order. Adding a layer
   before its source in the same batch succeeds.
4. Distinguish unsupported changes from invalid ones. Use the full path for
   unresolved inheritance through `ref`, unsupported state declarations,
   sprite, glyphs, terrain and other unhandled root changes.
5. Target one pass over the order plus work on edited declarations,
   their dependent expressions and affected groups. Avoid walking
   unchanged JSON trees. Account separately for source processing.

### Drawing order and cache identity

Expose the lists in `LayerChanges` as borrowed, read-only slices. This preserves the ordering used by `is_paint_only()` and prevents consuming a list from changing the result of `order_changed()`. Indices refer to the final layer list except for removed layers.

- `removed()` records previous indices of layers that no longer exist.
- `inserted()` records final indices of added layers.
- `order_changed()` reports a net change in layer identities or order, including removal of every layer. Source edits alone leave the order unchanged.
- `previous_index(index) -> Option<usize>` maps a surviving layer to its previous position. Insertions, including replacements, have no predecessor. The editor keeps the mapping and its insertion sentinel private.
- Report removed, added and replaced source IDs, changed defaults and every
  layer whose bindings changed, including layers with unchanged syntax.

Group indices name the first member in drawing order. Inserting, removing or moving a layer can change the first member of a group, or split or merge groups. `affected()` includes the members of every such group. A shift in numbering alone does not mark a layer as affected. Both public group indices stay equal to the first matching index in a fresh compilation.

The renderer owns stable layer and layout group IDs for the lifetime of a
handle. Transfer layer identity through the predecessor map. Give a new
generation to a removed and re-added layer or source, even with the same
public name. Use the layer ID for transitions and the group ID for cached
buckets. Rebuild small position-based lookup tables in drawing order.
An anchor move alone must not rekey every tile.

If a group's first layer changes, carry its cache identity through a
surviving member only when source generation, exact layout and required
bucket inputs are compatible. Retain the existing projection, zoom, wrap
and pixel-ratio distinctions. A hash match alone is insufficient. On splits
and merges, discard ambiguous entries. Recompute order-dependent symbol
placement and picking even when geometry survives.

### Source data and validation

Use [`Source::parse(id, input)`](../../src/source/mod.rs) to validate an owned source declaration before staging a new source. The standalone and full style paths share source checks and expression compilation. The ID identifies diagnostics. Errors include warnings in document order. Warnings alone allow parsing to succeed, so valid video and custom sources yield `Source::Unsupported`. The host decides whether it can use them. The VM checks the shape of the GeoJSON `data` field and limits expression depth. It leaves feature geometry validation to the host and moves inline data into the result without walking or copying the feature collection.

The host owns the resulting source, including compiled filters and cluster properties. It can consume the data when building an index. [`LayerEdit::add_source(id, &source)`](../../src/style/edits.rs) copies [`SourceMetadata`](../../src/source/mod.rs) into a non-exhaustive edit variant. Only GeoJSON carries `line_metrics`. The host can release the source before applying the edit. The edit borrows only the ID. Unsupported types yield `None`. The editor retains no source payload or compiled source expressions. The renderer uses the compiled expressions directly. The host checks any type-specific removal policy before issuing `LayerEdit::remove_source`.

The editor checks each inserted layer against the final source metadata and rejects a removal that would leave a layer without its source. Publish staged sources only after the entire batch succeeds. The session separately validates suspended declarations and preserves its missing-source diagnostics.

For a change confined to existing GeoJSON `data`, stage either a feature update or a complete replacement. A feature update preserves the order of surviving rows and invalidates tiles touching either the old or new bounds. The session keeps the latest complete capture for replay. A replacement reuses source configuration, filters and cluster expressions, rebuilds the index and invalidates that source's derived tiles, buckets and dependent placement. Accept late resource responses only for the current source and data generation, even when the URL repeats.

For the prototype an unchanged source ID, type and options preserve
runtime state by feature ID, matching complete replacement. The new
index derives promoted IDs again and assigns generated IDs after filtering.
Reordering features with generated IDs can attach an override to a
different feature. Prefer explicit stable IDs or `promoteId` for selections.

### State declarations and runtime overrides

Translate a declaration of the form `{default: value}` and its removal
to separate operations. A declared null remains distinct from deleting
the declaration. Keep richer state records on the full path until they
round-trip exactly. Runtime `globalState` overrides continue to use the
existing evaluation path. A null or absent override reveals the default.

Validate and bind against final defaults before compiling inserted layers.
Rebind existing consumers of changed keys, even under a current override,
so clearing the override reveals the new value. Include root readers such
as projection. The editor's `Reuse::fixed_state` assumption only holds
when defaults are unchanged. Use conservative invalidation for unknown
dependencies and fall back when root readers cannot be refreshed.

The prototype stages final writes by key. It compares declared values, including the presence of a key, and reports `LayerChanges::changed_defaults()`. The editor indexes the layers that read defaults and refreshes filter, layout (including visibility) and paint sections separately. Incomplete layers refresh all three sections. A change to defaults starts a new program cache even when no current layer reads the changed keys. Otherwise a later edit could reuse a previously cached binding.

The renderer rebinds root projection, sky and light expressions with
`RootProperties::rebind_state_defaults` before publishing the new style.
An explicit projected view retains precedence. The renderer continues to
evaluate runtime overrides separately. The session records the final
operation per key for cache expiry and drops removals of keys absent from
the original document. Changes to records with fields beyond `default`
still use complete replacement.

## Integration and acceptance criteria

- The prototype covers moves, data replacement and a complete overlay
  mount and unmount with a source and scoped default. The session keeps
  the accepted order and live additions for expiry. Removing an added
  layer drops its accumulated writes. Replacing an original name replays a
  remove/add pair so no previous declaration leaks into the new generation.
- Expand the synthetic differential tests to random sequences on
  Liberty, Americana and synthetic styles with shared layouts. After each
  accepted batch it compares layers and group indices with
  `LayerCompiler::compile` on the final document. It also compares the
  diagnostics of added layers with `validate`. After each rejected batch it
  compares with the last accepted revision.
- The [membership probe](../measurements/structural-edits/README.md#overlay-membership-2026-12-23)
  measures the 50 µs VM thread CPU target on Americana. Session and rendering
  measurements are separate.
- With a warm renderer, require zero full replacements for supported edits,
  zero unchanged GeoJSON bytes for a move, and zero unrelated bucket rebuilds
  on an independent overlay insertion. Measure bytes across the binding,
  source index builds, bucket reuse, submission and first-frame p50/p95.
  Compare outputs with the same accepted declaration, view and resources.
  For transitions, compare the same update history at fixed timestamps.
- Exercise A → B → A with delayed responses, rejected mixed batches,
  cache expiry, repeated IDs, a removed group leader and an override cleared
  after a default change. Check frame pixels and scoped query results,
  including the previous presentation during an outstanding update.

## Open questions

- Which source replacements should keep feature state when the same textual
  IDs acquire different meanings? Match full session behavior for supported
  cases and fall back for ambiguous changes.
