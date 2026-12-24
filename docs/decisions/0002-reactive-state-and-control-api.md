---
type: ADR
title: "ADR 0002. Preserve evaluation across declarative map updates"
status: stable
---

# ADR 0002. Preserve evaluation across declarative map updates

Accepted on 2026-12-24

## Decision

An incremental update must evaluate exactly like a fresh compile of the
declared style with the same inputs. A rejected edit leaves the last valid
revision usable. This is the contract a renderer can rely on when it
reconciles a sequence of map snapshots.

The VM validates styles, reuses compiled expressions across revisions,
applies atomic layer edits and reports dependencies. The renderer's shared
TypeScript session compares captured values, composes scoped fragments and
chooses the update path. Keep JSON diffing out of the VM. A caller that
already knows the changed fields can supply edits directly.

The VM evaluates one style document. The host composes overlays, translates scoped IDs and owns the presentation timeline. See [ml2drender session reconciliation](https://github.com/MIERUNE/ml2drender/blob/main/docs/issues/session-reconciliation.md) for an implementation example.

## Choosing an incremental path

| Change | What the caller can reuse |
| --- | --- |
| Equal declarations | Keep the compiled style without calling the VM |
| View, state or image availability | Select consumers using [evaluation inputs](../usage.md#inspect-evaluation-inputs) and [state keys](../usage.md#select-updates-by-feature-state-key) |
| Paint, layout, filter or zoom bounds on fixed layers | Submit one [`LayerEditor::apply_edits` batch](../usage.md#apply-a-batch-of-layer-edits) when equivalent to a fresh compile |
| Reorder existing layers | `LayerEdit::MoveLayer` in the [ADR 0004 prototype](0004-structural-layer-edits.md) |
| Replace inline GeoJSON data with unchanged source options | The host can reuse the compiled source options. See [ADR 0004](0004-structural-layer-edits.md#source-data-and-validation) |
| Added or removed non-ref layers and basic inline GeoJSON sources | Batch the [structural edits](0004-structural-layer-edits.md) and validate each new payload on the host |
| Simple state defaults | Apply `LayerEdit::set_state_default` or `LayerEdit::remove_state_declaration` and refresh the root sections that read those keys |
| Bindings, richer state records or other structural changes | Compile the complete style with a retained [`StyleCompiler`](../usage.md#compile-successive-revisions) |

For example, a legacy `ref` child inherits its parent's filter in the declared
style. [The editor freezes inherited fields](../../src/style/edits/tests.rs)
when it is created. Editing only the parent can leave the child with the old
filter. Expand the edits to affected children or compile the document again.

The [GL JS audit](../issues/gl-js-api.md) separates VM edit results from renderer invalidation. A paint change can still require new per-feature data.

A feature-state change may affect several tile fragments. The renderer owns
the association between scoped IDs and those fragments. It supplies the
state of the feature being evaluated. An empty dependency set can skip
work only when the analysis rules out computed reads.

## Verification and ownership

Compare accepted batches with fresh compilation, including inherited values,
property removal and repeated edits. After a rejected batch, compare with
the last accepted revision. The [native measurements](../measurements/layer-edits/README.md)
cover compilation. The [Wasm measurements](https://github.com/MIERUNE/ml-style-vm/blob/833b0280710a728a5d7ed1e4e47be3052ca1dd3f/docs/measurements/reactive-map/README.md)
cover transfer, framework updates and replay after cache expiry.
