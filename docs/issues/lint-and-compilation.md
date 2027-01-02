---
type: Issue
title: Lint diagnostics and compiled styles
status: draft
---

# Lint diagnostics and compiled styles

Can a host inspect warnings and keep the compiled result in one pass? The immediate use case is deciding whether to accept a style or source consistently across initial load, incremental edits and full replacement while avoiding redundant compilation. [ADR 0003](../decisions/0003-incremental-updates.md#source-data-and-validation) assigns source acceptance to the host. Diagnostic category changes below are implemented; the combined parsing APIs remain deferred proposals pending host measurement.

## What callers lose today

In [validation](../../src/style/validation.rs), checking a style compiles layers and source expressions alongside diagnostics. `style::lint` returns only the findings. [`Style::parse`](../../src/style/mod.rs), [`Style::parse_with_editor`](../../src/style/mod.rs) and [`Source::parse`](../../src/source/mod.rs) run without the extra lint checks and discard warnings on success; `Style::parse_with_editor` reuses the validated layers directly for a [`LayerEditor`](../decisions/0003-incremental-updates.md) so strict initialization no longer compiles layers or GeoJSON options twice. Running `style::lint` and then building an editable style still repeats compilation. [`StyleCompiler::compile`](../../src/style/incremental.rs) retains ordinary diagnostics and a fallback style, but borrows the input, clones source declarations and skips lint checks.

## Diagnostic categories

The severity of each finding and the acceptance rules of `validate` and `parse` remain unchanged. `style::lint` classifies warnings so callers can select policies without parsing messages.

| Warning | Code |
| --- | --- |
| Unknown field at the root, in `transition` or in a GeoJSON, image or video source | `UnknownProperty` |
| Number, boolean or null used as `promoteId`, or a non-object entry in `state` | `PropertyType` |
| Empty tile list, missing tile URL and templates, or missing `terrain.source` | `Structure` |
| Source minimum zoom above maximum zoom | `ZoomRange` |

Use the existing [closed field lists](../../src/style/rules.json). Preserve extension fields on tiled sources and leave host-defined source types to the host. Arrays and non-string map entries in `promoteId` already produce errors and remain unchanged.

Real-world styles commonly carry root-level fields such as `"id"`, and MapLibre Style Spec `validateStyleMin` allows unknown root fields while rejecting unknown fields inside `transition` and closed sources (`geojson`, `image`, `video`). Callers that enforce stricter policies on nested sections while allowing root metadata can distinguish `UnknownProperty` paths by prefix: nested warnings always start with `"transition."` or `"sources["`, whereas root warnings report the bare key name.

Compatibility impact differs between the two changes. Unknown-field lint warnings were introduced after 0.2.0, so assigning them `UnknownProperty` before the next release does not affect 0.2.0 callers. Reclassifying the existing `promoteId` and `state` lint warnings from `Structure` to `PropertyType` changes 0.2.0 lint output for Rust callers and the CLI, and is recorded in [CHANGELOG.md](../../CHANGELOG.md). A host that rejects every `PropertyType` warning also rejects constant expressions producing unknown enum values; check that policy explicitly.

## Candidate APIs (deferred)

Host measurements show that the main startup cost of running validation before style installation is recompiling all style layers (for example, around 1.6 ms each for validation and compilation on a 175-layer style in Wasm), whereas standalone GeoJSON source expression compilation is under 0.01 ms. Prioritize testing whether a host can eliminate full-layer recompilation before adding new public parsing entry points.

- `Style::parse_with_editor` and `Style::parse_with_editor_str` now handle single-pass strict validation plus [`LayerEditor`](../decisions/0003-incremental-updates.md) construction without recompiling layers or GeoJSON source options. `Style::parse_with_lint(input)` (or a future `StyleParser` builder selecting lint, editor construction and [input limits](../usage.md#limit-style-input) independently) remains deferred until a host needs lint warnings alongside the compiled style and editor under [ADR 0001](../decisions/0001-host-independence.md).
- `Source::parse_with_lint(id, input) -> Result<(Self, Vec<Diagnostic>), Errors<Diagnostic>>` takes owned JSON, runs source checks with lint enabled, compiles GeoJSON options once and moves inline data into the returned source. Add it only if a host decides to reject lint-only warnings on incremental source insertions as well as full-document checks.

## Acceptance checks

1. For `UnknownProperty` and reclassified `PropertyType` warnings, verify root vs nested path prefixes (`"id"`, `"transition.extra"`, `sources["g"].typo`), scalar/null `promoteId`, non-object `state` entries and unchanged `Structure` warnings (empty `tiles`, missing `url`/`tiles`), and verify that `validate` and `Style::parse` acceptance rules remain unchanged.
2. If `Source::parse_with_lint` is added, compare standalone source findings with the source-local subset of `style::lint` on a one-source document (severity, code, path, message and order, including simultaneous structural and expression errors), excluding document-wide checks such as unused sources, terrain references and layer compatibility.
3. Before exposing `Style::parse_with_lint` or `StyleParser`, prototype single-pass validation and installation in a [host session](https://github.com/MIERUNE/ml2drender/blob/main/docs/issues/session-reconciliation.md) and measure layer compilation count, startup latency and inline GeoJSON copy behavior across initial load, incremental insertion and full replacement.
