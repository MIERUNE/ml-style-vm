---
type: Issue
title: Supply geometry for within and distance
status: stable
---

# Supply geometry for `within` and `distance`

Resolved for 0.2. Keep both operators built in, including in `no_std` builds. The [host supplies geometry](../usage.md#supply-tile-coordinates) and the VM owns the compiled targets. Use the same renderer path for styles with and without spatial operators.

## Can ml2drender avoid copying coordinates?

The renderer can borrow tile geometry during filtering, so a feature rejected by an attribute predicate can skip coordinate conversion. Spatial layout, paint and queries can still need geometry after selection. The host controls the [lifetime of query data](https://github.com/MIERUNE/ml2drender/blob/main/docs/issues/session-reconciliation.md#source-data-and-queries). The [native scan comparison](https://github.com/MIERUNE/ml-style-vm/blob/833b0280710a728a5d7ed1e4e47be3052ca1dd3f/docs/render/integration/spatial-host.md#native-mixed_reject90) separates preparation from evaluation.

## Should the host evaluate spatial operators?

The current API passes an original row index and a borrowed target handle to a worker-local evaluator. The earlier slot proposal required a separate target list for each plan and operator. Handles let the host cache by identity without coordinating integer slots. A restored or recompiled target may have a new identity. The VM parses and validates target GeoJSON and exposes the bundled tile algorithms. `geometry-type` still reads the feature kind directly.

### Detect a missing evaluator

Filter, property and layer scans and direct filter plans return `ScanError::MissingEvaluator` before writing output or visiting a row. A single expression reports the missing host when evaluation reaches the operator. Its defaulting API can hide the runtime error. A host with no coordinates for one feature returns `Ok(false)` for containment or `Ok(f64::NAN)` for distance.

### Compare the designs

The [renderer measurements](https://github.com/MIERUNE/ml-style-vm/blob/833b0280710a728a5d7ed1e4e47be3052ca1dd3f/docs/render/integration/spatial-host.md#recheck-after-source-option-comparisons) cover three adoption conditions.

1. Check filter hits, property values, runtime errors, pixels and queries for agreement. Keep the VM tests and renderer comparisons in the release checks.
2. Keep gzip growth within 4,096 bytes and investigate measurable slowdowns on styles without spatial operators. The size check passed. The timings did not show a consistent frame regression across all four cases. A small cost remains possible.
3. Include preparation when comparing filters whose attribute conditions reject most features before `within`. These workloads improved even though the scan with prebuilt inputs was slightly slower.

### No separate renderer path in 0.2

The [12-pair comparison](https://github.com/MIERUNE/ml-style-vm/blob/833b0280710a728a5d7ed1e4e47be3052ca1dd3f/docs/render/integration/spatial-host.md#recheck-after-source-option-comparisons) found median paired frame changes from −2.92% to +1.08% on four non-spatial workloads. The earlier slowdown of 1.8–2.7% across all four did not recur. The [dispatch controls](https://github.com/MIERUNE/ml-style-vm/blob/833b0280710a728a5d7ed1e4e47be3052ca1dd3f/docs/render/integration/spatial-host.md#isolating-dispatch-and-feature-preparation) found a small cost at the evaluation entry point, but skipping host setup did not consistently improve complete frames.

Version 0.2 uses one path for styles with and without spatial operators. Reconsider a separate path if measurements on a target device show a repeatable frame improvement with identical images and queries, following [ADR 0001](../decisions/0001-host-independence.md).

## Should filters evaluate spatial operands last?

`all` and `any` evaluate operands in the order they are written and stop once the result is known. The compiler does not reorder them by cost. In a local prototype test on a feature without `x`, `["all", ["has", "x"], ["within", …]]` never called the evaluator, while the reversed order called it once. The measured gains for filters that reject most features therefore depend on the style author placing attribute conditions first.

Defer reordering. None of the 486 Americana and Liberty filters in the comparison used either spatial operator. If a workload demonstrates a benefit, keep the following restrictions in mind.

- Limit it to the outermost `all` of a filter. Move operands that depend on `GEOMETRY` to the end and keep the relative order of the others. A filter treats a runtime error as `false`, so its decision does not change.
- Apply it only when computing the filter decision. `try_evaluate` could return `false` where it now returns an error, or the reverse.
- Do not reorder inside `any` or `!` unless the operands that move ahead cannot fail. For example, `["any", within, X]` is `true` when `within` is true, even if `X` would fail. Evaluating `X` first would turn that result into an error, which the filter treats as `false`.
- Do not move operands that call image or script callbacks, because the host can observe their order. Check whether skipping or adding such a call is also observable before moving a spatial operand past one.

## Should spatial operators be optional?

A reported experiment compared a small Wasm module built from `main` with a temporary copy that omitted parsing and evaluation of both operators. The figures are rounded. The exact revision, probe source and build flags were unavailable for independent reproduction.

| Module size | Built in | Both operators removed | Reduction |
| --- | ---: | ---: | ---: |
| Raw | 1,353 KB | 1,312 KB | 41 KB |
| gzip | 502 KB | 487 KB | 15 KB (about 3%) |

For scale, 15 KB is less than 1% of a [linked ml2drender Wasm build](https://github.com/MIERUNE/ml-style-vm/blob/833b0280710a728a5d7ed1e4e47be3052ca1dd3f/docs/render/integration/renderer-wasm-size.md) of about 1.74 MB compressed. The probe does not establish the savings in that binary. ml2drender needs both operators for style compatibility.

Do not add a `spatial` feature or split out a crate for 0.2. Requiring a new default feature for existing operators later would break callers that use `default-features = false`. Revisit only with a concrete consumer and a compatibility plan. For a repeatable comparison, record the exact revision, probe exports, removal patch, toolchain, features and linker flags. Build both variants for the same Wasm target and compare raw bytes and `gzip -9 -n` output for both the probe and the linked consumer.
