---
type: Measurement
title: "Typed expression differential proptest and spec invariants (2026-12-22)"
status: stable
---

# Typed expression differential proptest and spec invariants (2026-12-22)

`tests/expression_properties.rs` pairs typed recursive expression generators (`number`, `string`,
`boolean`, `color`, `string[]`, `number[]`, `formatted`, `resolvedImage`) and specification
invariant proptests with the persistent JSON-Lines Node oracle of the
[expression replay example](expression-replay/README.md)
(`examples/expression_replay/oracle.mjs`), backed by `@maplibre/maplibre-gl-style-spec`.

The original `scripts/expression-oracle.mjs` now imports the replay oracle for callers
using the old JSONL entry point. The request format stays the same. Responses also include
straight `rgba` color channels, `numberArray`/`colorArray` tags, UTF-16 strings and runtime
error paths. The findings and throughput below were recorded with the former implementation.

The replay example covers the same `number`/`string`/`boolean`/`color` families through its own
generators (`--generator typed|basic`). This suite adds the array, `formatted` and
`resolvedImage` families, `collator` comparisons, VM vs tree and bound vs runtime `global-state`
checks, and invariants that need no Node.

## Shared replay support

The property tests now use the [replay adapter and classifier](expression-replay/README.md#separating-known-differences).
The tests retain the
numeric bound `1e-9 * max(1, |a|, |b|)`. The replay CLI retains its ULP
limits. With seed 20261222, the expression `cos(tan(round(ln2)))` gave
0.01338820214867596 in Rust and 0.013388202148675738 in JS on macOS arm64.
The difference passes the property bound and exceeds the replay bound.
Live locale comparisons use the ICU feature. Offline tests still exercise
the fallback collator when ICU is disabled.

Set `PKG` to the local directory of the built Style Spec 27.6.0 package
containing `dist/index.mjs` to reproduce the combined run.

```sh
PROPTEST_RNG_SEED=20261222 PROPTEST_CASES=256 ML_STYLE_SPEC="$PKG" \
  cargo test --locked --release --all-features --test expression_properties \
  --example expression_replay -- --include-ignored
```

## Slice indices near integer angles

Two CI witnesses from #129 use `acos(cos(±1))`. The resolved image took
the last character of `"0"` with an end index of `(-Infinity) ^ acos(cos(-1))`.
At 1 that power is negative infinity so the slice is empty and yields null.
Either adjacent double gives positive infinity and keeps the image name.
On macOS arm64, Node 26.13.0 and Rust 1.100.1 both returned
`0.9999999999999999` on the PR and on `90ddf74` with the default features.

The second witness sliced `[1,2,3,4]` starting at `acos(cos(n / n))` with
`n = -2.5`. Truncating the angle gave index 0 in Rust and 1 in JS on Ubuntu.

[The Ubuntu run on 93979e8](https://github.com/MIERUNE/ml-style-vm/actions/runs/51078842047/job/157718320905)
found the same boundary inside `upcase(slice(typeof(n), acos(cos(obj.k))))`.
With `n = 0` and `obj.k = 1`, index 0 produced `NUMBER` and index 1 produced
`UMBER`. The original classifier checked only a top-level slice. Replay now
walks expression arguments, skips literal data and replaces one bound's
angle at a time while preserving the enclosing expression.

The replay labels a difference `slice-angle-rounding` only after checking
equal input to the trigonometric calculation, an observed one-ULP difference
that crosses the integer boundary (or changes the parity test at 1 with a
negative infinite base), and both engines reproducing both original outputs
with explicit angles. Numbers inside arrays must match bit for bit. Tests
model both host rounding directions and reject an unrelated value change.
Reproduce with the pinned package in `PKG`.

```sh
ML_STYLE_SPEC="$PKG" cargo test --locked --features 'internal-testing internal-verify-vm archive' \
  --test expression_properties --example expression_replay -- slice_
ML_STYLE_SPEC="$PKG" cargo test --locked --no-default-features \
  --test expression_properties --example expression_replay -- slice_
```

## Original design

- **Wire schema** (shared with `examples/expression_replay/wire.rs`): distinguishes `NaN`, `-0`, `+Inf`, `-Inf`, `undefined` vs `null`,
  `Color`, `Formatted`, `ResolvedImage`, `Padding`, `ProjectionDefinition`, `ParseError`,
  `ParseException`, `RuntimeError`, and uncaught JS `Exception` (`TypeError`, `RangeError`, etc.).
- **No per-case process spawn**: spawns `node examples/expression_replay/oracle.mjs` once per test binary
  and streams one JSON-Lines request/response per generated expression (4 evaluation cases each).
- **Dual-mode**:
  - Without `ML_STYLE_SPEC`: verifies internal equivalence (`try_evaluate` vs `evaluate_tree`,
    bound vs runtime `global-state`) plus 6 specification-invariant test suites (prototype-key
    isolation across `has`/`get`/`feature-state`/`array`/`enum`, `to-string`/`to-boolean`/`typeof`
    totality, boolean algebra & ordering laws, string/array sequence laws, numeric & interpolation
    bounds, and `projectionDefinition`/`number-format` runtime safety).
  - With `ML_STYLE_SPEC`: additionally compares parse acceptance/rejection and raw evaluation
    outcomes (`evaluateWithoutErrorHandling`) against `@maplibre/maplibre-gl-style-spec`, shrinking
    any novel discrepancy to a minimal JSON counterexample while explicitly filtering documented
    upstream divergences.

## Findings against `@maplibre/maplibre-gl-style-spec@27.6.0`

Verified upstream quirks/bugs in `maplibre/maplibre-style-spec@27.6.0` (recorded here as reference
and guarded in `tests/expression_properties.rs`):

1. **`Object.prototype` leak in `get` / `has` / `feature-state`** (`src/expression/compound_expression.ts:106-112`):
   - On `{}`: `["has", "toString"]` returns `true` (even via `evaluate()`), `["to-string", ["get", "toString"]]`
     returns JS `undefined`, and `["upcase", ["to-string", ["get", "toString"]]]` / `["split", ...]`
     throw an uncaught JS `TypeError`.
2. **`Object.prototype` leak in `enum` runtime check** (`src/expression/index.ts:55`):
   - `!(val in this._enumValues)` accepts `"toString"` as a valid enum value in `evaluate()`.
3. **`Object.prototype` leak in `array` item-type assertion** (`src/expression/definitions/assertion.ts:44`):
   - `["array", "toString", ["get", "x"]]` parses as `array<undefined>` because `!(type in types)` matches `Object.prototype.toString`.
4. **3-arg `index-of` UTF-16 vs code-point mismatch** (`src/expression/definitions/index_of.ts:73`):
   - `["index-of", "a", "😀a", 2]` returns `1` (`< fromIndex`) because `fromIndex` is UTF-16 while the returned index counts Unicode code points.
5. **`in` falsy short-circuit and implicit string coercion** (`src/expression/definitions/in.ts:54,70`):
   - `["in", "", ""]` returns `false` (contradicting `["index-of", "", ""] == 0`), `["in", "a", 0]` returns `false` instead of `RuntimeError`, and `["in", 1, "a1b"]` / `["in", null, "null"]` coerce non-string needles to strings.
6. **`projectionDefinition` null crash and raw return** (`src/expression/types/projection_definition.ts:38`, `src/expression/definitions/coercion.ts:180`):
   - `null` throws uncaught `TypeError: Cannot read properties of null (reading 'from')`; `"globe"` returns raw string `"globe"` instead of `ProjectionDefinition`.
7. **`number-format` invalid runtime options** (`src/expression/definitions/number_format.ts:106`):
   - Throws raw JS `RangeError` rather than `RuntimeError` when runtime `locale` / `currency` / `unit` / fraction digits are invalid.
8. **Feature boundary confirmed — `collator` without `intl-collator`**:
   - Proptest automatically shrunk `["<", ["to-string", ["get", "obj"]], "NaN", ["collator", {"case-sensitive": false, "diacritic-sensitive": false}]]` when `intl-collator` was disabled (`'{' < 'N'` differs between ASCII fallback and UCA). With `--features intl-collator`, all cases match.
9. **Zero `ml-style-vm` bugs found**:
   - All 16 tests (8 differential expression families, 6 spec-invariant suites, targeted edge cases, and prototype-key regression guards) pass with zero mismatches against `ml-style-vm` VM vs tree, bound vs unbound `global-state`, and Style Spec 27.6.0.

## Throughput (Apple Silicon, Style Spec 27.6.0, former `scripts/expression-oracle.mjs`)

| Mode | Cases / family | Tests | Wall time |
|---|---:|---:|---:|
| Debug, standalone (no Node) | 256 | 16/16 | 0.82s |
| Debug, `--all-features` standalone | 256 | 16/16 | 0.72s |
| Release, `--all-features` + Style Spec 27.6.0 oracle | 512 | 16/16 | 2.38s |
| Release, `--all-features` + Style Spec 27.6.0 oracle (8 diff families) | 2,000 | 8/8 | 11.17s |

## Reproduce

```sh
O=/tmp/ml-style-spec-27
npm install --prefix "$O" --ignore-scripts --no-save --package-lock=false \
  "@maplibre/maplibre-gl-style-spec@$(node -p "require('./reference/style-spec.json').version")"

# Standalone (internal VM vs tree, bound vs runtime global-state, and spec invariants)
cargo test --locked --all-features --test expression_properties

# Differential against pinned Style Spec JS
PROPTEST_CASES=512 \
ML_STYLE_SPEC="$O/node_modules/@maplibre/maplibre-gl-style-spec" \
  cargo test --locked --release --all-features --test expression_properties
```
