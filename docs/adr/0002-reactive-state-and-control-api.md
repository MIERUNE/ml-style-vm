# ADR 0002. Reconcile declarative map state and keep the camera controlled

Proposed on 2026-12-22

## Decision

Let applications describe one complete map per UI update. React and Svelte
track changes in their own stores. A shared TypeScript layer collects the
declarations and submits a snapshot. The renderer applies the style, overlays,
view, state and images together. The host supplies time when it draws.

For `ml-style-vm`, the contract is **equivalence to compiling the declared
style**. An incremental update must produce the same evaluation as a fresh
compile with the same inputs. The VM owns validation, expression reuse, layer
edits and dependency information. The renderer owns the choice of update path,
cache validity, resource requests and frame history. Framework lifecycles stay
in the adapters.

This is a proposal for that boundary. [ml2drender #251](https://github.com/MIERUNE/ml2drender/pull/251)
already exposes `setStyle`, `editLayers`, `renderView` and `dispose` in the
[TypeScript API](https://github.com/MIERUNE/ml2drender/blob/69f9c5f058f5f0664df7ea0b60d2915c31dfc6d4/packages/ml2drender/src/api.ts#L609-L661).
These remain useful for direct callers. An atomic batch of layer edits alone
cannot commit a new tile source and camera together.

## Context

The [Svelte wrapper](https://github.com/MIERUNE/svelte-maplibre-gl) illustrates
what a binding has to coordinate around an imperative map.

- Its [map context](https://github.com/MIERUNE/svelte-maplibre-gl/blob/7ea1dbf1a437666efe4cfc26bc8b040e0b687d98/svelte-maplibre-gl/src/lib/contexts.svelte.ts#L110-L240)
  checks private style readiness, queues work and reconstructs layer order on
  a style switch. A layer must release its source before the binding removes
  that source. [Keyed remounts](https://github.com/MIERUNE/svelte-maplibre-gl/issues/137)
  and [overlapping instances during asynchronous updates](https://github.com/MIERUNE/svelte-maplibre-gl/issues/213)
  can leave two components claiming the same ID. [Terra Draw overlays](https://github.com/MIERUNE/svelte-maplibre-gl/issues/144)
  also need to survive base style changes.
- [Camera synchronization](https://github.com/MIERUNE/svelte-maplibre-gl/blob/7ea1dbf1a437666efe4cfc26bc8b040e0b687d98/svelte-maplibre-gl/src/lib/map/MapLibre.svelte#L510-L519)
  temporarily overrides `stop` where the private `_stop` hook exists to keep a
  gesture alive. The [padding report](https://github.com/MIERUNE/svelte-maplibre-gl/issues/110)
  describes animation problems with a bound map. A separate
  [geolocation effect loop](https://github.com/MIERUNE/svelte-maplibre-gl/issues/123)
  was [fixed with `untrack`](https://github.com/MIERUNE/svelte-maplibre-gl/commit/a5cc3ef5dd58bc43a518c38f9ba00e30d5319402)
  when reading the control during removal and registration.
  [Source and camera effect ordering](https://github.com/MIERUNE/svelte-maplibre-gl/issues/189)
  also matters when both inputs change together.
- Existing tests cover [in-place mutations around style loading](https://github.com/MIERUNE/svelte-maplibre-gl/blob/7ea1dbf1a437666efe4cfc26bc8b040e0b687d98/e2e/reactive-layer-features.e2e.ts#L6-L37),
  [state and source bindings after a swap](https://github.com/MIERUNE/svelte-maplibre-gl/blob/7ea1dbf1a437666efe4cfc26bc8b040e0b687d98/e2e/style-swap-state.e2e.ts)
  and [repeated features in queries](https://github.com/MIERUNE/svelte-maplibre-gl/blob/7ea1dbf1a437666efe4cfc26bc8b040e0b687d98/e2e/query-rendered-duplicates.e2e.ts).
  A [query component](https://github.com/MIERUNE/svelte-maplibre-gl/issues/46)
  needs a distinct UI key for each occurrence of a feature, even when its
  [feature ID is missing](https://github.com/MIERUNE/svelte-maplibre-gl/issues/140).

## React and Svelte 5

| Concern | React | Svelte 5 | Shared contract |
| --- | --- | --- | --- |
| Change detection | Immutable replacements, fresh equal props | Nested `$state` mutations through proxies | Compare captured values and send only changes |
| Lifecycle | Discarded renders, Strict Mode cleanup and setup | Effects and `{#key}` remounts | Collect committed declarations and release by owner |
| Camera | `view` and `onViewChange` | `bind:view` | The store accepts or modifies a proposed `View` |

Both examples put `points` and `dots` in an application overlay. The
component names are illustrative.

```tsx
<Map style={style} view={view} onViewChange={setView} globalState={{ selectedId }}>
  <GeoJSONSource id="points" data={points}>
    <CircleLayer id="dots" paint={{ "circle-radius": radius }} />
  </GeoJSONSource>
</Map>
```

```svelte
<Map {style} bind:view globalState={{ selectedId }}>
  <GeoJSONSource id="points" data={points}>
    <CircleLayer id="dots" paint={{ 'circle-radius': radius }} />
  </GeoJSONSource>
</Map>
```

## Proposed TypeScript boundary

The following types sketch the observable behavior of a session. The imports
are existing renderer types. All other types here are proposed.

```ts
import type { FeatureState, RenderedImage, StyleSpecification, View } from '@ml2drender/wasm'

type Runtime = {
  globalState?: Record<string, unknown>
  featureState?: readonly FeatureState[]
  images?: Record<string, { width: number, height: number, rgba: Uint8ClampedArray }>
}
type Overlay = Runtime & {
  scope: string
  style: Pick<StyleSpecification, 'sources' | 'layers' | 'state'>
  beforeId?: string
}
type MapSnapshot = Runtime & {
  style: StyleSpecification
  view: View
  overlays?: readonly Overlay[]
}
type Diagnostic = { path: string, message: string }
type Outcome =
  | { status: 'applied' | 'unchanged', revision: number, diagnostics: readonly Diagnostic[] }
  | { status: 'rejected', diagnostics: readonly Diagnostic[] }
  | { status: 'superseded' | 'disposed' }
type Frame = {
  revision: number
  sequence: number
  image: RenderedImage
  needsRedraw: boolean
}
interface MapSession {
  submit(next: MapSnapshot): Promise<Outcome>
  subscribe(invalidate: () => void): () => void
  render(nowMs: number): Promise<Frame | undefined>
  present(frame: Frame, draw: (image: RenderedImage) => void): boolean
  dispose(): void
}
```

Each snapshot replaces the previous declaration. Omitting an overlay, image
or feature override removes it. Omitting a global override restores the
scope's style default. `submit` captures values synchronously, even during
initialization. The promise reports validation and publication independently
of tile loading. Mutating a proxy, array or image buffer later cannot change
a submitted value.

A binding reads reactive fields while tracking dependencies. Reference
equality is a shortcut for immutable inputs only. Compare the values of
fresh records, preserve array order and include pixel contents in image
equality. A binding can capture only changed branches and share the rest.
Any patch sent over Wasm must identify its base revision. Fall back to a full
snapshot if the receiver has moved on.

## When an update takes effect

1. **Collect.** Resolve declarations from a completed UI update in declared
   order. Ignore abandoned renders. Cleanup releases only its own registration,
   even if a new component already uses the same public ID.
2. **Submit.** Share validation for equal pending values. A different value
   supersedes the pending submission, even if it matches the applied state.
   Settle superseded promises immediately. Ignore late success and failure by
   submission identity, including the first B in B → C → B.
3. **Apply.** Validate the complete candidate before publishing one revision.
   On rejection, report paths and retain the previous style, view, state and
   resource requests. A failed initial submission leaves no applied map.
   A correction can be submitted immediately.
4. **Present.** At render start, capture the applied revision and assign a
   session-wide sequence number. Return `undefined` if no frame is available.
   `present` calls `draw` synchronously and returns `true` only for this
   session's current revision with a sequence newer than the last presented
   frame. Queries follow the frame on screen, even while the next revision
   is loading.

If a submission changes tile template A to B and zoom 10 to 12, the first new
request uses B at zoom 12. No observer sees B at 10 or A at 12. Stage changes
until the renderer can check submission identity and publish in one step.
Ignoring a stale promise after it has mutated the live renderer is too late.

With A still on screen, submitting A has four distinct outcomes.

| Applied | Pending | Action |
| --- | --- | --- |
| A | None | Return `unchanged` without a backend update |
| A | B | Supersede B and return `unchanged` |
| B | None | Apply A again and reject late B frames once A is applied |
| B | A | Share the pending submission for A |

`dispose` is idempotent. It detaches subscriptions, settles pending and future
submissions as `disposed`, suppresses late draws and releases owned resources
as work finishes. A new session can reuse the same public IDs immediately.

## Overlay identity and validation

The base has a reserved scope and owns the snapshot's top-level overrides.
Each overlay has a stable scope, local source, layer and image IDs, and local
state. Look up features by scope, source, source layer and feature ID. Return
scoped identities in queries. Selecting feature 42 in the overlay's `points`
source must survive a base switch even if the new base also has `points`
with a feature 42. The base feature must remain unselected.

| Final declaration | Result |
| --- | --- |
| A source and its last layer leave in either order | Remove both without a transient error |
| An overlay layer lacks its source | Keep it inactive with a diagnostic and retry when the source returns |
| A declared source lacks tiles | Apply the revision and report resource needs |
| An image is missing | Evaluate available fallbacks and reevaluate consumers on arrival |
| An overlay's `beforeId` is absent from the base | Append in overlay order and restore placement when the anchor returns |
| Duplicate scope, duplicate layer ID within a scope or invalid expression | Reject the entire submission |

Resolve inactive overlay declarations before sending active layers to the VM.
Keep the existing validation policy for standalone styles. Layers within a
fragment retain their declared order. Overlays targeting the same base anchor
use array order.

**Open choice.** Prototype renderer-side scopes first. Each fragment keeps
standard Style Spec fields, but lookups and queries must carry scope. The
alternative is a flat document with TypeScript rewriting IDs in both
directions. Compare both with a Terra Draw overlay, colliding IDs, `ref`,
`global-state`, `feature-state` and computed names such as
`["image", ["concat", "pin-", ["get", "kind"]]]`. Rewriting literal names
alone misses the computed case.

## Choosing an incremental path

| Change since the applied revision | Renderer action |
| --- | --- |
| Equal values | Skip the update across Wasm |
| View, state or image only | Reevaluate affected consumers using [evaluation inputs](../usage.md#inspect-evaluation-inputs) and [state keys](../usage.md#select-updates-by-feature-state-key) |
| Only paint, layout, filter or zoom bounds on fixed layers | Use one [`LayerEditor::apply_edits` batch](../usage.md#apply-a-batch-of-layer-edits) when equivalent to a fresh compile |
| Source, layer order, bindings, root defaults or other structural changes | Compile the complete style with a retained [`StyleCompiler`](../usage.md#compile-successive-revisions) |

For example, a legacy `ref` child inherits its parent's filter in the declared
style. [The editor freezes inherited fields](../../src/style/edits/tests.rs)
when it is created. Editing only the parent can leave the child with the old
filter. Expand the edits to affected children or compile the document again.

The [GL JS audit](../issues/gl-js-api.md) separates VM
edit results from renderer invalidation. Keep compatible decoded tiles, glyphs,
sprites and buckets. A paint change can still require new per-feature data.

## Resources, camera and time

- **Resources.** Keep Core's Sans-I/O `needs()` and `provide()` loop. Match
  responses by resource identity and generation. Reuse an outstanding tile
  across a compatible pan. Retire incompatible requests on source replacement
  even if the URL repeats. Ignore both stale successes and stale failures.
- **Camera.** A separate controller emits proposed views for drag, wheel and
  inertia. Accepting a proposal emits no new proposal. An external zoom during
  a drag resets the baseline to the accepted view and current pointer. Continue
  with the next delta. For delayed stores, associate proposals with a sequence
  and discard acknowledgements older than the latest accepted command.
- **Clock.** Draw with monotonic `nowMs`. Start a paint property's
  `*-transition` on the first frame observing its target. On interruption,
  sample its current value as the next starting value. An equal submission
  never restarts a transition. Repeating a timestamp alone advances nothing.
  Replay includes timed submissions and resource arrivals.
- **Scheduling.** `subscribe` returns an unsubscribe function. Invalidate on
  publication and relevant resource completion. While a transition or fade
  advances, `needsRedraw` requests another host frame. `isLoading` alone waits
  for notification. Drawing and input handling stay under host control.

## Acceptance criteria

Run the same traces through thin React and Svelte 5 bindings with a controlled
clock and delayed resources. Neither binding should need private map fields,
a style readiness queue or its own style merge.

| Trace | Required observation |
| --- | --- |
| Recreate equal React paint and state objects 100 times | Zero additional Wasm updates, recompilations or bucket evictions. Count draws separately |
| Repeat Strict Mode setup and cleanup, then finish old work | One owner per ID, no stale cleanup or callback, no handles after disposal |
| Mutate a Svelte filter array twice before initialization | The first applied filter contains the final value without cloning the tree in application code |
| Switch base A → B → A with colliding IDs, then finish the original A download | Overlay order, images, query identity and selection survive. Stale responses cannot change output or diagnostics |
| Drag, accept an external zoom and continue dragging | No echoed update, lost delta or rollback on a delayed acknowledgement |
| Submit style, view and state before loading, then supersede a pending change | No `onLoad` gate, mixed request or late error. Invalid input preserves the last applied revision |
| Reverse parent and child teardown and restore missing dependencies | Both orders yield the same map. Missing sources, anchors and images recover without a remount |

Before acceptance, compare settled incremental output with fresh compilation
and animated output with a replay of the same history. On Liberty and Americana,
the [Wasm snapshot probe](../measurements/reactive-map/README.md) already
measured serialized bytes, Wasm call counts, equal-render overhead (shared vs
unshared references), sequential React Strict Mode and Svelte 5 updates, and
edit replay after cache expiry; [native layer measurements](../measurements/layer-edits/README.md)
cover filter and zoom compilation inside the VM. Concurrent submissions,
handle ownership across mounts, overlay scopes, paint transitions and
input-to-presentation drag latency (p50 and p95 against a direct camera
controller) still need end-to-end measurements.
