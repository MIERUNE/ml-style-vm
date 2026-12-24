---
type: Measurement
title: "Legacy filter and function replay"
status: stable
---

# Legacy filter and function replay

On 2026-12-22, three generators produced 180,000 requests for legacy layer
filters and stop-based property functions. The
[expression replay example](../../../examples/expression_replay/main.rs)
compared them with Style Spec JS 27.6.0. The
[shared classifier](../../../examples/expression_replay/known.rs) confirmed the
cause of 8,293 of the 9,022 differences. The other 729 fall into six groups.
Three are evaluation differences in ml-style-vm and one is a gap in its
validation. One is a defect that both engines share with different results.
The last is HCL rounding.

## Request modes

The replay protocol accepts an optional `mode`. Requests without it are
expression requests, as before. In all modes, `expression` holds the input
and each case supplies zoom, feature, feature state and images.

| Mode | Rust | Style Spec JS |
|---|---|---|
| `filter` | `compile_filter`, then `Expression::evaluate` | `featureFilter(input, 'filter', globalState).filter(globals, feature)` |
| `function` | One-layer style from `StyleCompiler::compile`, then `PropertyValue::try_evaluate` | `validateStyleMin` on the same style, then `normalizePropertyExpression(...).evaluate(...)` |
| `function-convert` | The same validation, then `compile_property_expression` | The same validation, then `createPropertyExpression(convertFunction(...))` |

Function requests also name `layerType` and `property`, for example
`"circle"` and `"paint.circle-radius"`. Both sides read the property
specification from the pinned reference. They wrap the value in a style with
one layer and one source. The source is a GeoJSON source with line metrics,
or a raster source for raster layers.

Rejections map onto the existing outcomes as follows.

- A validation error at the property path is a `parse_error` on either side.
  Rust paths quote names, as in `layers[0].paint["circle-radius"]`. JS
  messages start with `layers[0].paint.circle-radius`. Errors at any other
  path abort the comparison as a protocol error.
- `StyleCompiler::compile` returns the same fallback style as
  `Style::parse_lenient`, which replaces a rejected property with its default.
  It also returns the diagnostics used above.
- `featureFilter` reports parse errors by throwing a plain `Error`
  (`src/feature_filter/index.ts:281`). A plain `Error` from `featureFilter`,
  `normalizePropertyExpression` or `convertFunction` becomes a `parse_error`.
  Any other exception, such as a `TypeError`, is a `parse_exception`.
- Filters apply their default `false` to runtime errors in both engines, as
  `featureFilter` does. `StylePropertyFunction.evaluate` also catches
  exceptions and returns the specification default
  (`src/expression/index.ts:641`). Rust function evaluation has no runtime
  errors, apart from enum checks on converted expressions.
- The JS oracle silences `console.warn`, which reports these fallbacks.

## Generators

All three generators are reproducible from `--seed`. They use a ChaCha stream
that differs from the extended generators for the same seed.

`--generator filter` builds legacy trees up to three levels deep. They contain
`==`, `!=`, `<`, `>`, `<=`, `>=`, `in`, `!in`, `has`, `!has`, `all`, `any` and
`none`, including empty groups. Keys include `$type`, `$id`, `id`, the empty
string, `__proto__`, `constructor`, `toString` and `hasOwnProperty`. Values
mix numbers, signed zero, numeric strings, booleans, `null`, geometry names,
arrays and objects. Some `in` filters have 203 values, which GL JS searches
with a binary search. Some nodes have the wrong arity or a non-string key.
A few use expression syntax, which changes the syntax of the whole tree.
Each request has six features. They cover the three geometry types, numeric,
string, null and missing IDs, and present, null and missing properties. Two
features have their own properties named like `Object.prototype` members.

`--generator function` and `--generator function-convert` share one strategy.
They generate zoom, property and composite functions with the `exponential`,
`interval`, `categorical` and `identity` types, an invalid `linear` type, or
no type. Optional fields are `base` (including 0 and `"2"`), `default` and
`colorSpace` (`rgb`, `lab`, `hcl` and an invalid `hsv`). Stops can be empty,
unsorted or duplicated. Categorical labels can be strings, integers,
booleans, fractions, `null` or a mix. Values come from 21 properties:

- numbers: `circle-radius`, `circle-opacity`, `text-size`, `symbol-sort-key`
  and `raster-opacity`;
- colors: `fill-color`, `fill-outline-color`, `text-color` and
  `line-gradient`;
- arrays: `line-dasharray`, `circle-translate`, `text-offset` and `text-font`;
- `text-field` (formatted), `icon-image` (resolvedImage) and `icon-padding`;
- enums: `text-anchor`, `symbol-placement`, `line-cap` and `visibility`;
- the boolean `fill-antialias`.

The generator reads each property's `property-type` and `expression`
fields from the reference. It favors the function kinds that the property
allows and still generates some that validation should reject. Each request
evaluates 42 cases: zooms 0, 1, 2.5, 3.75, 5, 10 and 22, each combined with
six features. Stops use zooms 0, 1, 2.5, 5, 10, 15 and 22, so some cases fall
on a stop and others between stops. Feature properties include numbers,
numeric strings, colors, booleans, arrays, `null` and enum values named
`toString` and `constructor`.

## Results

Base `4df2277` with the changes in this branch, release profile on macOS
arm64, rustc 1.100.1, Node 26.13.0 and `@maplibre/maplibre-gl-style-spec`
27.6.0 (`825d7121`). Each generator ran 20,000 requests for each of three
seeds with `--compare --new-only`.

| Generator | Seed | Matched | Both rejected | Differences | Known | New |
|---|---:|---:|---:|---:|---:|---:|
| filter | 1 | 13,741 | 5,528 | 731 | 727 | 4 |
| filter | 2 | 13,849 | 5,453 | 698 | 695 | 3 |
| filter | 3 | 13,806 | 5,503 | 691 | 679 | 12 |
| function | 1 | 10,330 | 7,977 | 1,693 | 1,497 | 196 |
| function | 2 | 10,315 | 7,977 | 1,708 | 1,535 | 173 |
| function | 3 | 10,338 | 7,995 | 1,667 | 1,507 | 160 |
| function-convert | 1 | 10,957 | 8,438 | 605 | 535 | 70 |
| function-convert | 2 | 10,984 | 8,398 | 618 | 566 | 52 |
| function-convert | 3 | 10,953 | 8,436 | 611 | 552 | 59 |

Confirmed causes, summed over the three seeds:

| Cause | filter | function | function-convert | Classification |
|---|---:|---:|---:|---|
| `inherited-property` | 1,774 | 78 | 25 | Style Spec JS bug |
| `filter-arity` | 327 | | | Intentional: permissive `compile_filter` |
| `categorical-label` | | 359 | 319 | Style Spec JS bug |
| `inherited-enum` | | 44 | | Style Spec JS bug |
| `undefined-result` | | 2,742 | | Representation |
| `formatted-string` | | 22 | | Representation |
| `positive-base` | | 797 | 773 | Intentional: stricter Rust validation |
| `color-space-type` | | 421 | 268 | Intentional: stricter Rust validation |
| `array-minimum` | | 76 | 71 | Style Spec JS validation gap |
| `enum-value` | | | 197 | Intentional: documented enum check |

Unclassified reports, grouped by symptom with
[`groups.py`](groups.py). The grouping describes the reports. It does not
confirm causes.

| Group | filter (1/2/3) | function (1/2/3) | function-convert (1/2/3) | Classification |
|---|---|---|---|---|
| `id-null-ordering` | 4/3/12 | | | ml-style-vm difference, fixed below |
| `composite-array-interpolation` | | 109/104/90 | | Shared defect, Rust changed below |
| `identity-array-string` | | 8/12/8 | | ml-style-vm difference, fixed below |
| `identity-empty-image` | | 12/5/6 | | ml-style-vm difference, fixed below |
| `identity-field-validation` | | 24/21/21 | 23/18/21 | ml-style-vm validation gap, fixed below |
| `color-rounding` | | 43/31/35 | 47/34/38 | Rounding |

Every `color-rounding` report uses HCL interpolation. The largest
premultiplied channel difference was 1.57e-16, and all of them round to
the same 8-bit RGBA. As in the [expression replay](../expression-replay/README.md#results),
these counts can change between debug and release builds.

## Confirmed causes

[`known.rs`](../../../examples/expression_replay/known.rs) labels a reduced
report only after a substitution removes the suspected cause and the engines
agree, or differ only by another confirmed cause. For lookups, the Rust
result must stay the same and the JS result must change. The
[controls](../expression-replay/legacy-controls.jsonl) hold one minimal input
for each cause and group below, apart from rounding.

### Inherited JS names (Style Spec JS bug)

Legacy filters read `ctx.properties()[key]` and test `key in props`
(`src/expression/compound_expression.ts:374-465`). Source functions read
`feature.properties[parameters.property]` (`src/function/index.ts:173-176`).
Both see `Object.prototype`. `["!has", "constructor"]` is false for every
feature in JS. An identity `text-field` reading an absent `constructor`
returns `function Object() { [native code] }`. Rust treats these names as
ordinary keys. The classifier renames the key to `__absent__`.

### Categorical labels and enum values (Style Spec JS bug)

Validation tracks categorical labels with `value in stopDomainValues` on a
plain object (`src/validate/validate_function.ts:292`). The label
`constructor` is reported as a duplicate. Identity functions accept an enum
value when `propertySpec.values[input]` is truthy
(`src/function/index.ts:278-283`). A `line-cap` identity returns `toString`
for that input. Rust accepts the label and returns the default `butt`.
[`tests/compatibility.rs`](../../../tests/compatibility.rs) pins both, and
the inherited property lookup, without Node.

### Rejected or permissive input (intentional)

- `filter-arity`: `["none", ["==", "a"]]` lowers to a comparison with `null`
  in `compile_filter`. JS converts it to `["filter-==", "a", undefined]` and
  rejects it (`src/feature_filter/index.ts:374-383`). Rust style validation
  rejects the same filter. The substitution appends `null`.
- `positive-base`: Rust rejects `"base": 0`. The reference sets a minimum of 0,
  which JS accepts. `tests/validate_document.rs` keeps this check.
- `color-space-type`: Rust rejects `colorSpace` on properties that are not
  colors. JS validates only the enum value.
- `array-minimum`: Rust applies the `line-dasharray` minimum of 0 to each
  element. JS validates array elements against their type only
  (`src/validate/validate_array.ts:27-30`).
- `enum-value`: a converted identity function returns the feature value as
  is in JS (`src/function/convert.ts:34-41`). Rust reports a runtime error for
  a string that is not an enum value, as described in the
  [usage guide](../../usage.md#compatibility-and-limits).

### Representation

- `undefined-result`: without a function or specification default, JS
  returns `undefined` and Rust returns `null`. Adding a valid default must
  make both engines return it.
- `formatted-string`: JS can return a string for a formatted property, which
  GL JS wraps with `Formatted.factory`. Rust returns the single section that
  this would produce.

## Unclassified groups

These remain visible to `--compare --new-only`. The table above was recorded
before the fixes described under [After the fixes](#after-the-fixes).

### `$id` ordering with null (ml-style-vm)

`["<=", "$id", null]` and `[">=", "$id", null]` are true in JS for a feature
without an ID or with a null ID. `filter-id-<=` compares `typeof` and then
uses `null <= null` (`src/expression/compound_expression.ts:430-454`).
`compile_filter` returns false, although `["==", "$id", null]` is true in both
engines. `src/filter.rs:114` gives the presence rule only to property keys.
Rust style validation rejects a null comparison value, so this affects only
filters compiled directly.

### Identity functions (ml-style-vm)

- `identity-array-string`: an identity `icon-image` or `text-field` reading
  `[1, 2]` gives `1,2` in JS (`input.toString()`, `src/function/index.ts:262-266`)
  and `[1,2]` in Rust (`to_js_string` in `src/function.rs:304-312`).
- `identity-empty-image`: for `""` or `null`, JS gives no image. With `""`,
  `ResolvedImage.fromString` returns `null`, which `coalesce` keeps
  (`src/expression/types/resolved_image.ts:19-21`). With `null`, `toString`
  throws, and the specification default, which is absent, applies. Rust
  returns the function's `default`.
- `identity-field-validation`: JS rejects `"base": "2"` on an identity
  function. `src/style/validation/legacy.rs:45` returns before checking
  `base` and `colorSpace` for identity functions, so Rust accepts it.

### After the fixes

Three groups now agree with Style Spec JS:

- Legacy `<=` and `>=` against a null `$id` lower to a missing-ID test.
- Identity `text-field` and `icon-image` print arrays and objects like
  JavaScript `String()`.
- Identity functions validate `base` and `colorSpace`.

A follow-up fixed `identity-empty-image` and changed composite array outputs:

- An identity `icon-image` that reads an empty name gives no image instead of
  the function `default`.
- A composite array output keeps the lower zoom stop when Style Spec JS would
  return NaN: non-number items, or an upper stop with fewer items. The new
  `composite-array-step` cause in
  [`known.rs`](../../../examples/expression_replay/known.rs) confirms each
  report by dropping the zoom stops above the lower one. Both engines then
  read that stop, and the Rust result must not change.

Seed 1 with `--compare --new-only`, release build:

| Generator | Differences | New before | After first fixes | After follow-up |
|---|---:|---:|---:|---:|
| filter | 728 | 4 | 0 | 0 |
| function | 1,683 | 196 | 164 | 43 |
| function-convert | 617 | 70 | 47 | 47 |

`composite-array-step` classified 102 function reports. All remaining new
reports are `color-rounding`. In the
[controls](../expression-replay/legacy-controls.jsonl), the empty image input
now agrees, and the two composite array inputs report `composite-array-step`.

### Composite functions with array outputs (shared defect)

Composite functions always interpolate between zoom stops
(`src/function/index.ts:144-153`), also for properties that are not
interpolatable. `interpolateArray` maps over the lower array
(`src/util/interpolate-primitives.ts:5-9`). For `text-font` between `["A"]`
and `["B"]`, JS returns `["ANaN"]` and Rust returned `[NaN]`. For
`line-dasharray` between `[1,2]` and `[3]`, JS returns `[2, NaN]` and Rust
truncated to `[2]`. Neither result was usable. The
converted expression uses `step` for these properties, and ml-style-vm now
keeps the lower stop for these inputs. Number arrays whose upper stop is at
least as long still blend over the lower stop's items, matching Style Spec JS.

## Reproduce

```sh
export ML_STYLE_SPEC="$PWD/node_modules/@maplibre/maplibre-gl-style-spec"
cargo test --locked --example expression_replay -- --include-ignored
cargo build --locked --release --example expression_replay
run=target/release/examples/expression_replay
for g in filter function function-convert; do
  for s in 1 2 3; do
    "$run" --generate 20000 --generator "$g" --seed "$s" --compare --new-only > "$g-$s.jsonl"
  done
done
python3 -I docs/measurements/legacy-replay/groups.py function-1.jsonl
"$run" --compare < docs/measurements/expression-replay/legacy-controls.jsonl
```

Each comparison exits with 1 because unclassified groups remain. Counts go to
stderr and reduced reports to stdout. Pass a saved report file back to
`--compare` to replay it.
