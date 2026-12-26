---
type: Issue
title: Lint diagnostics and compiled styles
status: draft
---

# Lint diagnostics and compiled styles

Can a host inspect warnings and keep the compiled result in one pass? The immediate use case is deciding whether to accept a source on both initial load and incremental insertion. [ADR 0003](../decisions/0003-incremental-updates.md#source-data-and-validation) assigns that decision to the host. The APIs below are proposals for the 0.2 series.

## What callers lose today

At `e50565a`, [validation](../../src/style/validation.rs) produces a compiled style and diagnostics. `style::lint` returns only the findings. [`Style::parse`](../../src/style/mod.rs) and [`Source::parse`](../../src/source/mod.rs) run without the extra lint checks and discard warnings on success. Running lint and then parsing repeats compilation, including GeoJSON filters and cluster properties. [`StyleCompiler::compile`](../../src/style/incremental.rs) retains ordinary diagnostics and a fallback style, but borrows the input, clones source declarations and skips lint checks.

## Proposed diagnostic categories

Keep the severity of each finding and the acceptance rules of `validate` and `parse`. Let callers distinguish the following lint warnings without parsing messages.

| Warning | Proposed code |
| --- | --- |
| Unknown field at the root, in `transition` or in a GeoJSON, image or video source | New `UnknownProperty` |
| Number, boolean or null used as `promoteId`, or a non-object entry in `state` | `PropertyType` |
| Empty tile list, missing tile URL and templates, or missing `terrain.source` | Keep `Structure` |
| Source minimum zoom above maximum zoom | Keep `ZoomRange` |

Use the existing [closed field lists](../../src/style/rules.json). Preserve extension fields on tiled sources and leave host-defined source types to the host. Arrays and non-string map entries in `promoteId` already produce errors. Leave those errors unchanged.

The unknown-field warnings first appeared after 0.2.0. Reclassifying existing `Structure` warnings changes observable output for Rust callers and the CLI. Document the old and new codes in the changelog before release. A host that rejects every `PropertyType` warning also rejects constant expressions producing unknown enum values. Check that policy explicitly.

## Candidate APIs

Start with `Source::parse_with_lint(id, input)` taking owned JSON. Run the source checks with lint enabled, compile the GeoJSON options once and move inline data into the returned source. A separate borrowed lint call followed by parsing would compile the expressions twice.

Consider `Style::parse_with_lint(input)` with the same `StyleInput` choices as `Style::parse` when a host can consume the resulting style. Reuse the result of `validation::check(input, true)` through `assemble_cow`. For both methods the proposed return type is `Result<(Self, Vec<Diagnostic>), Errors<Diagnostic>>`. Success includes all warnings. Failure includes every finding in the same order as lint, including warnings. Keep the existing methods unchanged.

A caller that also needs a [layer editor](../decisions/0003-incremental-updates.md) currently obtains it with `Style::parse_lenient_with_editor`. Creating an editor separately recompiles layers. A future `StyleParser` could let callers select lint, editor construction and [input limits](../usage.md#limit-style-input) independently without adding a method for every combination. Defer that API until a host demonstrates the need and the cost under [ADR 0001](../decisions/0001-host-independence.md).

## Acceptance checks

1. Compare standalone source findings with the source-local subset of `style::lint` on a one-source document. Check severity, code, path, message and order, including simultaneous structural and expression errors. Exclude document-wide checks such as unused sources, terrain references and layer compatibility.
2. Cover the warning cases above, invalid GeoJSON filters and cluster properties, custom sources and video. Check that ordinary validation and parsing still accept the same documents. Compare owned and borrowed whole-style inputs if that API is added.
3. Count option compilations per GeoJSON declaration and check that an owned inline payload moves without a deep copy. Measure initial load and source insertion separately in a [host session](https://github.com/MIERUNE/ml2drender/blob/main/docs/issues/session-reconciliation.md). A single VM call cannot ensure reuse across separate host calls.
