---
type: Measurement
title: "Style migration replay"
status: stable
---

# Style migration replay

The [expression replay runner](../expression-replay/README.md) also accepts
minimal v8 style documents. Each JSON line supplies `style`, a target layer
ID in `layer`, a paint property name in `paint`, and a nonempty `cases` array.
Use the style's own `state` declarations. An optional boolean `expectValid`
checks the input even when both validators agree.

## What is checked

- The [Rust adapter](../../../examples/expression_replay/style.rs) calls
  `validate` and strict `Style::parse`. These share validation code.
- The [JS adapter](../../../examples/expression_replay/style.mjs) runs
  `validateStyleMin`, resolves layer references and compiles the selected
  filter and paint with the declared state defaults.
- Each engine migrates a separate copy and checks whether migrating again
  changes that document. It validates and compiles the migrated version.
  The two engines may produce different JSON for the same behavior.
- For each context, the runner compares filter results and evaluated paint
  between engines and across migration within each engine. Both engines
  changing in the same way still counts as a failure. Paint is evaluated
  with property defaults even when the filter is false, isolating the two
  decisions. A false filter means the paint result need not affect a pixel.

An invalid original is counted as `both_rejected` when both reject it and
the expectation permits rejection. No migration runs for that input.
The reducer retains the style and target and can trim evaluation contexts.
Standalone responses include the migrated JSON and Rust's skipped declarations.
This experiment covers non-spatial filters and selected paint properties.
It does not simulate geometry, layout, worker scheduling or rendering.

## Results with Style Spec JS 27.6.0

On 2026-12-22 the [corpus generator](corpus.mjs) paired 24 legacy filters
with 10 line paint functions from the [migration fixtures](../../../tests/compatibility/migrate.json).
It reads input values only. Each style has 45 cases from five zooms and
nine property samples paired cyclically with the seven filter features.

| Result | Styles |
|---|---:|
| Accepted and unchanged in both engines | 198 |
| Both rejected before migration | 20 |
| Only JS changed the evaluated paint on migration | 22 |
| Total | 240 |

The two legacy comparisons with a null operand (`==` and `!=` on `extra`)
account for all 20 rejected documents. All 22 differences come from the
same composite `line-width` with `base: 1.2`, paired with 22 valid filters.
For `k = 0` at zoom 5.5, the original value was 1.1719904644783714. The JS
migration changed it to 1.35. Rust recorded the skipped declaration.

The [two-stop case](composite.jsonl) isolates the [documented composite
interpolation difference](../../compatibility.md#legacy-composite-functions)
without a filter. At fixed `k = 0`, the widths go from 1 at zoom 0 to 10
at zoom 2, with base 2. At zoom 1 the exponential interpolation weight
is 1/3, while the converted JS zoom expression uses a linear weight of 1/2.

| Zoom | Original in both engines | Rust after migration | JS after migration |
|---:|---:|---:|---:|
| 0 | 1 | 1 | 1 |
| 1 | 4 | 4 | 5.5 |
| 2 | 10 | 10 | 10 |

Setting the base to 1 removes the discrepancy. The [control inputs](controls.jsonl)
also cover a feature state override, a zero global default, an inherited
filter, a linear composite, explicit null paint and a malformed expression.
Four controls pass and both engines reject the two intentionally invalid styles.

On 2026-12-23, the same corpus reproduced all three counts with the replay
runner adapted to `e010088`. Replaying the reduced requests reproduced
all 22 differences, each classified as `style_js_drift` on `line-width`.
These reports remain visible in `--new-only` mode.

## Reproduce

Use a source checkout with `ML_STYLE_SPEC` set to the installed JS package
directory. The measurement used rustc 1.100.1, Node 26.13.0 and macOS arm64.

```sh
cargo test --locked --example expression_replay -- --include-ignored
cargo build --locked --example expression_replay
run=target/debug/examples/expression_replay
data=docs/measurements/style-replay
"$run" --compare < "$data/controls.jsonl"
"$run" --compare < "$data/composite.jsonl"
node "$data/corpus.mjs" | "$run" --compare > style-differences.jsonl
"$run" --compare < style-differences.jsonl
```

The last three comparisons exit 1 to signal the reproduced discrepancies.
Use either standalone evaluator to inspect both versions of a document.

```sh
"$run" < "$data/composite.jsonl"
node examples/expression_replay/oracle.mjs "$ML_STYLE_SPEC" < "$data/composite.jsonl"
```
