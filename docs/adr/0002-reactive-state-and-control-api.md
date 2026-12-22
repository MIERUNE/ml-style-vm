# ADR 0002. Design for declarative, reactive state reconciliation and controlled interaction

Proposed on 2026-12-22

## Decision

Treat map rendering as an incremental derivation from declarative state snapshots rather than mirroring MapLibre GL JS's imperative mutation API as the primary host interface:

1. **Snapshot-first state reconciliation**: Hosts pass the desired declarative state (`style`, `view`, `global_state`, `feature_state`, runtime `images`, and explicit `time`) rather than manually coordinating imperative mutations (`setStyle`, `addSource`, `addLayer`, `setPaintProperty`, `setFilter`, `setFeatureState`) across async readiness events.
2. **Automatic fast-path routing**: Internally reconcile consecutive style snapshots into the cheapest incremental update:
   - In-place `layout`, `paint`, `filter`, or zoom-range edits on a fixed layer list route through `ml_style_vm::style::LayerEditor::apply_edits`, preserving decoded tiles, unaffected layout groups, and feature-independent geometry buckets.
   - Structural style changes (layer insertion, removal, reordering, source changes, or root property changes) route through `ml_style_vm::style::StyleCompiler` reuse while preserving compatible decoded tiles, sprites, and glyphs.
3. **Sans-I/O and synchronous state validity**: State updates are always synchronously valid with no "style not loaded yet" error states. Missing external assets are reported purely as a derived `needs()` set for the current snapshot and supplied via `provide()`.
4. **Controlled camera and explicit clock**: Keep `View` as an immutable value external to the renderer. Interactive input controllers (pan, zoom, rotate, inertia) emit proposed next `View` values (or camera intents) to the host's reactive store rather than mutating hidden internal camera state. Pass animation time (`now_ms`) explicitly into `render` and return whether another frame is pending (`needs_redraw` / next deadline), leaving scheduling to the host.

## Context

In MapLibre GL JS, reactive UI frameworks (React, Vue, Solid, Svelte, signal-based stores) consistently run into structural friction:

- **Imperative API vs. async lifecycle races**: Operations such as `addLayer`, `setPaintProperty`, and `setFeatureState` mutate internal `Map` state and fail or drop updates before `style.load`. Replacing a base style with `setStyle` destroys imperatively added layers, sources, images, and feature state unless callers maintain an external reconciler or rely on `setStyle(..., {diff: true})`, which has edge cases around GeoJSON sources, expressions, and custom images.
- **Dual-source-of-truth camera**: User gestures and inertia mutate GL JS's internal `Transform` directly while application state holds a controlled `viewState`. Synchronizing the two creates echo loops (`move` -> state update -> `jumpTo` -> `move`), frame jitter, or broken gesture continuity.
- **Coupled state, I/O, clock, and worker queues**: Network fetches, Web Worker `postMessage` pipelines, implicit `requestAnimationFrame` transition clocks, and mutable style/source caches live behind one stateful `Map` object. Callers cannot treat pixels as a pure, reproducible function of `(state, resources, time)`.

`ml-style-vm` and `ml2drender` already provide most of the underlying primitives required for a reactive architecture:

- Sans-I/O resource loop (`Renderer::needs()` / `Renderer::provide()`).
- Immutable per-render `View` and `RenderOptions` (`globalState`, `featureState`) in `@ml2drender/wasm` and `@ml2drender/node`.
- Incremental expression reuse across style revisions (`ml_style_vm::style::StyleCompiler`) and atomic in-place layer editing (`ml_style_vm::style::LayerEditor::apply_edits`, including `LayerEdit::Paint` from `MIERUNE/ml-style-vm#100`).
- Live style replacement (`MIERUNE/ml2drender#224`), live paint editing with feature-independent bucket reuse (`MIERUNE/ml2drender#230`), and deterministic fade/timed-wait replay (`MIERUNE/ml2drender#229`).

However, the live edit primitives currently exist only in Rust (`crates/core`) as imperative methods and are not yet exposed to WASM / TypeScript (`crates/wasm`, `packages/ml2drender`). Defining the reactive boundary before expanding the public JS/TS API avoids locking in GL JS's imperative pain points.

## Evidence from `MIERUNE/svelte-maplibre-gl`

Building a Svelte 5 reactive wrapper over MapLibre GL JS (`MIERUNE/svelte-maplibre-gl`) exposed concrete structural limitations that cannot be fully solved from outside GL JS:

| Friction pattern | Concrete workaround required in `svelte-maplibre-gl` | Related issues |
| --- | --- | --- |
| **Gesture vs. reactive camera conflict** | `MapLibre.svelte` must monkey-patch private `camera.stop` with `camera._stop(true)` around `map.jumpTo(..., { reactivity: true })` so reactive camera updates do not cancel ongoing user gestures, read private `getUpdateTransform(camera)` and `camera._bearingSnap`, and compare values with `1e-14` globe rounding tolerances and `wouldChangePadding` to avoid feedback loops. Even with these guards, `padding` during animations or controls mutating the camera (`GeolocateControl`) still trigger infinite `$effect` loops or broken animations. | `#110`, `#123` |
| **Async style readiness & ordering races** | `MapContext` inspects private `map.style._loaded`, queues operations in `_pending` until `styledata`, cancels stale queued writes with `AbortController`, and defers `addSource` / `addLayer` into `queueMicrotask` so `{#key}` destroys old IDs before mounting new ones. Concurrent source (`setTiles`, async) and camera updates still race across component effect order, and async/pending component mounts can still collide on duplicate IDs. | `#137`, `#189`, `#213` |
| **Destructive `setStyle` & overlay preservation** | Because `map.setStyle()` wipes runtime sources, layers, root overrides (`light`, `sky`, `terrain`, `projection`), and `globalState`, `MapContext` maintains parallel `userSources` / `userLayers` / `base*` / `user*` tracking, reverses `previousLayers` in `_mergeUserLayers` to reconstruct `beforeId` anchors inside `transformStyle`, and re-syncs `globalState` inside `untrack()` on `style.load`. External plugins that add layers directly (e.g., Terra Draw) still break on base-style switches. | `#144` |
| **Imperative `feature-state` & per-property diffing** | `RawLayer.svelte` and `FeatureState.svelte` manually snapshot and diff `prevPaint` / `prevLayout` / `prevKeys` / `prevIdentifier` into per-key imperative calls (`setPaintProperty`, `removeFeatureState`, `setFeatureState`) and must manually refresh bound source references on `style.load`. | — |
| **Order-dependent creation, teardown & reference errors** | GL JS throws if `removeSource` runs while any layer still references it, if `addLayer`/`setTerrain` runs before its source or `beforeId` target exists, or if `updateImage` changes dimensions (`Image.svelte` must `removeImage` first). `RawSource`, `RawLayer`, and `Terrain` all rely on `queueMicrotask` + `firstRun` cancellation in `onDestroy` to preserve top-down creation order (`addSource` -> `addLayer` -> `setTerrain`) and ensure old `onDestroy` cleanups run before `{#key}` remounts, while still depending on child-before-parent teardown order across nested components (fragile when layers live in sibling subtrees or under React Strict Mode / async mounts). | `#137`, `#213` |
| **No reactive query derivation** | `QueryRenderedFeatures.svelte` has no structured change signal for rendered feature sets, so it increments a reactive counter on every `'render'` event, re-runs `queryRenderedFeatures`, synthesizes missing `feature.id` values, and deduplicates cross-tile/multi-layer splits manually. | `#46`, `#140` |

These workarounds demonstrate that bolting reactivity onto an imperative map engine always leaks private internals, lifecycle races, and partial-update bugs. Solving them requires making declarative state snapshots, compositional style layering (base style + overlays without destructive resets), controlled camera state, and explicit derived invalidation first-class in the renderer itself.

## Design benchmark: React and Svelte 5

Use **React** and **Svelte 5** together as the primary validation targets for the Core and JS/TS APIs. Because their reactivity models differ along key axes, an API that supports both with thin adapters will generalize cleanly to other reactive frameworks (Vue, Solid, Angular, signals):

| Axis | React | Svelte 5 | Requirement on Core / TS layer |
| --- | --- | --- | --- |
| State updates | Immutable replacement | Direct `$state` mutation (including nested fields) | Idempotent commits; structural/value equality short-circuits; proxy-safe snapshots |
| Change detection | Reference equality, frequent re-renders with fresh equal objects | Fine-grained Proxy dependency tracking | Cheap no-op when serialized/structural values match; fine-grained patch path for single-property writes |
| Camera control | Controlled component (`view` + `onViewChange`) | Two-way binding (`bind:view`) | External `View` as single source of truth; gestures emit proposed next views rather than mutating hidden state |
| Lifecycle | Strict Mode double mount/unmount | Component mount/unmount and `{#key}` remounts | Synchronous idempotent lifecycle with clean disposal and no duplicate-ID microtask races |

Target ergonomics on top of the same `ml2drender` Core:

```tsx
// React
<Map style={style} view={view} onViewChange={setView} globalState={{ selectedId }}>
  <GeoJSONSource id="points" data={points}>
    <CircleLayer paint={{ "circle-radius": radius }} />
  </GeoJSONSource>
</Map>
```

```svelte
<!-- Svelte 5 -->
<Map {style} bind:view globalState={{ selectedId }}>
  <GeoJSONSource id="points" data={points}>
    <CircleLayer paint={{ 'circle-radius': radius }} />
  </GeoJSONSource>
</Map>
```

### Acceptance criteria

The Core + JS/TS API design is considered satisfactory only when **thin** React and Svelte 5 adapters can satisfy all of the following without private monkey-patching, `waitForStyleLoaded` queues, or manual base/user style merging:

1. **Fresh equal objects stay cheap**: Re-creating equal prop objects on every React render (e.g., `paint={{ "circle-radius": radius }}`, `globalState={{ selectedId }}`) does not trigger recompilation, bucket eviction, or redundant WASM crossings.
2. **React Strict Mode resilience**: Mount -> unmount -> remount cycles never fail with duplicate source/layer IDs or leak WASM handles or resources.
3. **Svelte nested mutations work**: Mutating nested reactive properties (e.g., inside `paint`, `layout`, `globalState`, or `view`) propagates cleanly without requiring callers to clone whole trees.
4. **Overlays survive base-style switches**: Changing `style` preserves declared overlay sources, layers, images, and state in both React and Svelte without destructive resets or ID collisions.
5. **No camera/gesture feedback loops**: User gestures/inertia and external controlled or bound `view` updates never fight, cancel ongoing gestures, or trigger infinite effect loops.
6. **No `onLoad` readiness gate**: Updating `style`, `view`, `globalState`, `featureState`, or overlays works synchronously from initial mount without waiting for `style.load`.
7. **Order-independent mount/unmount and dangling-reference safety**: Adding or removing sources, layers, `beforeId` targets, or images in any component lifecycle order (e.g., parent `<GeoJSONSource>` unmounting before child `<CircleLayer>`, or a layer temporarily referencing an absent source/image) never throws order-dependent errors; commits reconcile the whole snapshot atomically and treat missing references non-fatally.

## Responsibility split

| Layer | Responsibility |
| --- | --- |
| `ml-style-vm` | Pure compilation, validation, cross-revision program reuse (`StyleCompiler`), atomic fixed-order edits (`LayerEditor`), and dependency introspection (`global_state_keys`, `feature_state_keys`, `PropertyKeys`, `needs_geometry`). Optional structural diff helper if JSON-level diffing belongs next to `LayerEditor`. |
| `ml2drender` Core | Stateless-facing `Renderer` that reconciles declarative state snapshots (`style` or scoped base + overlay fragments, `view`, `global_state`, `feature_state`, `images`, `time`), routes to `LayerEditor` or `StyleCompiler` automatically, manages decoded tile/bucket/glyph caches, and exposes pure `needs()` / `provide()` / `render()` outputs plus revision/query invalidation signals. |
| WASM / TS / UI bindings | Thin reactive surface (snapshot commit with cheap equality short-circuits, explicit `needs` / readiness subscription, controlled `View` + decoupled gesture controller emitting `onViewChange`, explicit frame scheduling). React and Svelte 5 adapters remain thin layers over this shared TS API. |

## Consequences

### Benefits

- **No readiness races**: Declarative hosts can render at any time from initial state without waiting for `style.load` or manually re-applying runtime overlays after base-style switches.
- **Single source of truth for camera and state**: Controlled camera frameworks integrate without `move`/`jumpTo` feedback loops; state snapshots can be serialized, replayed, or time-traveled deterministically.
- **Fast path without API fragmentation**: Callers write one declarative state update and still get warm buckets, warm decoded tiles, and single-layer recompilation when only paint/layout/filter/zoom properties change.
- **Clear quality bar**: Adapter thinness across both React and Svelte 5 directly tests whether Core exposes the right abstractions.

### Trade-offs and open questions

- **Base-style vs. overlay ID collisions**: External base styles and app/plugin overlays (e.g., Terra Draw, reusable UI components) can easily collide on generic source, layer, sprite image, or `global-state` IDs (`"geojson"`, `"points"`, `"highlight"`, `"pin"`). Two designs remain open to compare:
  - *Option A — Scoped style fragments in the renderer*: Compose a base style with scoped overlay fragments (`scopeId`), keeping 100% standard MapLibre Style JSON inside each fragment while isolating `(scopeId, id)` across scopes and preserving overlay caches/state untouched when the base scope changes. Requires explicit cross-scope ordering (e.g., slots) and scope-aware queries/feature-state.
  - *Option B — Single flat style in Core with host-side ID rewriting*: Keeps Core and `ml-style-vm` strictly single-document, but rewriting dynamic expressions (e.g., `["image", ["concat", ...]]`), `ref`, `global-state`, and query results in JS is fragile and leaky.
- **Reconciliation overhead across the JS/WASM boundary**: Re-serializing a large style JSON on every slider drag or React re-render would negate `LayerEditor`'s sub-millisecond fast path. The JS/TS layer needs cheap reference and shallow/structural equality checks before crossing WASM, turning unchanged subtrees into no-ops and narrow changes into compact `LayerEdit` batches.
- **Declarative transitions**: Paint transitions (`*-transition`) and symbol fades depend on previous rendered state across time. Core must define clear semantics for how `reconcile(next_state, now_ms)` starts, interrupts, and completes transitions without hidden timers.
- **Imperative ergonomics**: Non-reactive callers (CLI tools, server-side scripts, GL JS ports) still benefit from low-level Rust helpers (`set_paint_property`, `apply_layer_edits`, `set_style`). Keep them as internal or lower-level Rust building blocks while making the high-level JS/TS API declarative-first.

### Next steps before acceptance

1. Prototype style-snapshot reconciliation (JS structural-equality / reference short-circuit -> `LayerEdit` batch when layer structure is unchanged, falling back to `set_style` otherwise) and measure frame latency on slider/toggle updates and React no-op re-renders over Liberty and Americana.
2. Evaluate Option A (scoped style fragments) vs. Option B (flat host composition) against base-style switching with overlays and plugins (e.g., Terra Draw).
3. Specify the controlled gesture/camera contract (`View` + pointer/wheel/inertia intent producer) for `examples/browser` and verify zero drag lag under both a React controlled store and a Svelte 5 `$state` binding.
4. Revisit and accept or amend this ADR once thin React and Svelte 5 prototype adapters pass all seven acceptance criteria.
