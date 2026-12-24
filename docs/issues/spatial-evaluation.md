---
type: Issue
title: Supply geometry for within and distance
status: draft
---

# Supply geometry for `within` and `distance`

For 0.2, keep both operators built in, including in `no_std` builds. Compare ways of supplying geometry before changing the public API. The result decides whether 0.2 ships with the current coordinate input or [moves geometry to the host](#should-the-host-evaluate-spatial-operators). Coordinate access, the choice of spatial algorithms and Wasm size are separate questions under [ADR 0006](../adr/0006-backend-independent-evaluation.md).

## Can ml2drender avoid copying coordinates?

`geometry-type` reads the feature kind. Only `within` and `distance` read feature coordinates. [`Layer::needs_geometry()`](../../src/style/mod.rs) reports a potential read anywhere in the layer. An individual feature may never reach that expression. For example, a filter that tests the road class before `within` can reject a path without reading any points.

In [ml2drender at ae84d28](https://github.com/MIERUNE/ml2drender/blob/ae84d28/crates/core/src/render/mod.rs), a bucket with a geometry reader can trigger `scaled_geometry` before the per-feature filter runs. The renderer scales and rounds integer tile coordinates into owned `Vec<Vec<[f64; 2]>>` values. Borrowing could avoid allocating that copy. Deferring access until an operator runs could also skip decoding and scaling for rejected features. Measure these effects separately.

1. Profile real styles using each operator. Count features prepared, spatial operations reached, vertices converted and bytes allocated. Time coordinate preparation and complete frames separately. Include a short-circuiting filter and a style with no spatial operators as controls.
2. If preparation is significant, compare borrowed coordinates and lazy access against the [owned tile input](../usage.md#supply-tile-coordinates). Keep the VM's algorithms and the host's existing scaling and rounding rules. Check whether repeated reads cancel any savings.
3. Compare filter hits, property values, runtime errors and pixels. Cover missing coordinates, empty parts, tile boundaries, holes and antimeridian crossings. Measure query retention separately because the [query index](https://github.com/MIERUNE/ml2drender/blob/ae84d28/crates/core/src/query.rs) can outlive the tile. [Preprocessing raw GeoJSON](geojson-geometry.md) is a separate issue.

## Should the host evaluate spatial operators?

Prototype this before releasing 0.2. If the slot design meets the adoption conditions below, extend it to every evaluation entry point and remove the coordinate input before the release, because removing it later would break callers. If it does not, release 0.2 with the current coordinate input.

The host would own feature geometry and any prepared or indexed targets. The VM would keep the expression semantics and ask for an answer by `(row, slot)` only when evaluation reaches the operator.

- **Targets:** A plan lists its targets through `within_targets()` and `distance_targets()`, with opaque `WithinTarget` and `DistanceTarget` handles. Duplicates within a plan share a slot. Each list numbers its slots from zero, and a slot is valid only for that plan and operator. Both are plain integers, so document which list each evaluator method indexes.
- **Preparation:** The host builds its own arrays in target order using ordinary code. There is no `bind` callback or VM-issued target ID. The host chooses whether a cache lives for a style, worker or tile.
- **Rows:** The caller passes the original data row explicitly. The VM never infers it from a position in a filtered or sorted selection.
- **Errors:** Both evaluator methods return a `Result`. The host keeps a preparation failure with its slot and returns it only when evaluation reaches that slot, so a skipped branch cannot fail. Missing feature coordinates are not a preparation failure. They still produce `false` for `within` and `NaN` for `distance`. A missing required point can still raise a runtime error for `distance`.
- **Bundled algorithms:** Keep the GL JS-compatible calculations in the crate as helpers that a host can call. Separate them from the evaluator so that they could move to another crate later.

### What stays in the VM

- `geometry-type` remains a feature input. It does not read coordinates, and filters use it for dispatch.
- The compiler still parses and validates the GeoJSON arguments of `within` and `distance`, because they are part of the style. Only the preprocessing needed for calculation moves to the helpers.

### Detect a missing evaluator

Removing coordinates must not turn a forgotten evaluator into a silent `false` or `NaN`. A scan whose plan depends on `GEOMETRY` should report an error before evaluating any row when no evaluator is supplied. This replaces `LayerScanError::MissingTile`. `Expression::try_evaluate` should return an error when evaluation reaches a spatial operator without an evaluator. `Expression::evaluate` still replaces runtime errors with the default value, so document that it can hide this mistake. A feature without coordinates is a separate case, and the evaluator answers it with `Ok(false)` or `Ok(NaN)`.

[`FilterScan::evaluate`](../../src/compiler/fused/plan.rs) returns statistics and [`PropertyScan::evaluate`](../../src/style/batch/property.rs) returns values, so neither can report this error today. Prefer checking once when the scan is set up over making every row fallible.

### Compare the designs

Compare the current owned coordinates, borrowed coordinates and the slot design from the same revision. Keep attribute-only filters on the existing batch path in all three. Otherwise the result mixes the cost of slots with the loss of batching. Adopt the slot design only if it meets these conditions:

1. Filter hits, property values, runtime errors and pixels match the current implementation.
2. Styles without spatial operators show no measurable slowdown in the first view or in evaluation. With the current coordinate input removed, the ml2drender Wasm module grows by at most 4 KB (4,096 bytes) after gzip, about 0.2% of its size. This limit replaced an earlier zero-growth condition after prototypes that kept both inputs grew by 7–8 KB and shortened the first frame by 19–25% when attributes rejected 90–99% of features. Stubbing the old calculations while keeping their API still left 4,109 bytes, so measure a build that actually removes the input.
3. Filters whose attribute conditions reject most candidates before `within` run faster, including the cost of preparing targets.

Also check `no_std` builds, slot order after loading an archive, and whether the trait can avoid a `Sync` bound that would exclude hosts with `RefCell` caches.

### Finish the change before 0.2

If the conditions are met:

1. Support `(row, slot)` in every filter, property, layer and standalone expression entry point, including the batch paths.
2. Remove the feature coordinate and tile inputs, including `Feature::with_geometry`, `EvalContext::with_canonical` and `set_tile` on each scan. Move the tests that use them to the bundled helpers.
3. Update ml2drender and compare its pixels and query results.
4. Record the decision in an ADR.

## Should filters evaluate spatial operands last?

`all` and `any` evaluate operands in the order they are written and stop once the result is known. The compiler does not reorder them by cost. In a local prototype test on a feature without `x`, `["all", ["has", "x"], ["within", …]]` never called the evaluator, while the reversed order called it once. The measured gains for filters that reject most features therefore depend on the style author placing attribute conditions first.

Consider this after the design comparison. While the host copies coordinates before running the filter, reordering saves only the spatial calculation.

- Limit it to the outermost `all` of a filter. Move operands that depend on `GEOMETRY` to the end and keep the relative order of the others. A filter treats a runtime error as `false`, so its decision does not change.
- Apply it only when computing the filter decision. `try_evaluate` could return `false` where it now returns an error, or the reverse.
- Do not reorder inside `any` or `!` unless the operands that move ahead cannot fail. For example, `["any", within, X]` is `true` when `within` is true, even if `X` would fail. Evaluating `X` first would turn that result into an error, which the filter treats as `false`.
- Do not move operands that call image or script callbacks, because the host can observe their order. Check whether skipping or adding such a call is also observable before moving a spatial operand past one.

A general cost model is unnecessary because spatial operators are the only operands known to be much more expensive than attribute tests. Before implementing this, count how often real styles place a spatial operand before an attribute condition.

## Should spatial operators be optional?

A reported experiment compared a small Wasm module built from `main` with a temporary copy that omitted parsing and evaluation of both operators. The figures are rounded. The exact revision, probe source and build flags were unavailable for independent reproduction.

| Module size | Built in | Both operators removed | Reduction |
| --- | ---: | ---: | ---: |
| Raw | 1,353 KB | 1,312 KB | 41 KB |
| gzip | 502 KB | 487 KB | 15 KB (about 3%) |

For scale, 15 KB is less than 1% of a [linked ml2drender Wasm build](../render/integration/renderer-wasm-size.md) of about 1.74 MB compressed. The probe does not establish the savings in that binary. ml2drender needs both operators for style compatibility.

Do not add a `spatial` feature or split out a crate for 0.2. Requiring a new default feature for existing operators later would break callers that use `default-features = false`. Revisit only with a concrete consumer and a compatibility plan. For a repeatable comparison, record the exact revision, probe exports, removal patch, toolchain, features and linker flags. Build both variants for the same Wasm target and compare raw bytes and `gzip -9 -n` output for both the probe and the linked consumer.
