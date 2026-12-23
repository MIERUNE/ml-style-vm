# MapLibre compatibility

The [Style Specification v8](../reference/v8.json) defines property types and
expression semantics. For cases it leaves open, we use the
[Style Spec implementation and fixtures](https://github.com/maplibre/maplibre-style-spec/tree/fc5c84c8a11357985d7be1004a894d9fc816c6ba).
Native SDK behavior can differ and is outside the 0.1 compatibility target.

## Reference versions

| Question | Source |
| --- | --- |
| Which Style Spec JS version supplies the current reference and evaluation fixtures? | [Package version and upstream revision](../reference/style-spec.json) |
| Where do inheritance and renderer fallback rules come from? | [Rule sources](../reference/compatibility.json) record Style Spec 26.4.4 and GL JS 6.15.0 for these decisions. |
| Which filters use legacy syntax? | The [syntax fixture](development.md#filter-syntax) keeps its own Style Spec 26.4.4 and GL JS revisions. |
| Which GL JS styles exercise the evaluator? | The [upstream workflow](../.github/workflows/upstream-oracle.yml) pins a separate render and query corpus. See [what the comparison checks](development.md#upstream-comparisons). |

## Missing values and explicit nulls

Legacy layer filters read an absent property as JavaScript `undefined`.
For example, `["==", "x", null]` requires a present null, while
`["==", ["get", "x"], null]` also matches an absent property.
The same distinction applies to legacy membership tests and their negations.
The special key `$id` uses the expression context’s ID accessor. A feature
without an ID returns null, so `["==", "$id", null]` matches that feature.
JavaScript can also represent an explicit `id: undefined`, which Rust's
`Option<Value>` does not distinguish from an absent ID.

For label templates, `resolve_tokens` replaces an absent property with
an empty string and an explicit null with the text `null`.
Expression conversion still follows the expression language's string conversion rules.

## Property names and match labels

Feature properties, explicit objects and feature state contain only the
keys supplied by the caller. Names such as `__proto__`, `constructor`,
`toString` and `hasOwnProperty` are valid data. For an absent key, `has`
returns false and `get` and `feature-state` return null. For a property set
to null, `has` returns true. A `match` label with any of these names selects
its branch like any other string. Repeating the same label, even in a
different group, is a parse error.

Style Spec JS 27.6.0 finds these names on `Object.prototype` when reading a
property (`["get", "__proto__"]` is `{}`, `["has", "toString"]` and the
legacy `["has", "__proto__"]` are true on every feature) and when checking
for duplicate `match` labels, so a single `"__proto__"` label fails with
`Branch labels must be unique.` We treat this as an upstream bug and do not
reproduce it. Until it is fixed, a style shared across engines can avoid the
difference by choosing names outside JavaScript's object prototype.

Legacy functions follow the same rule. A source function reading an absent
`constructor` property uses its default. A categorical label `constructor`
is a valid stop, and an identity `line-cap` that reads `toString` returns the
default. Style Spec JS 27.6.0 reads the inherited member, rejects the label
as a duplicate (`stop domain values must be unique`) and accepts `toString` as
an enum value. See the [legacy replay](measurements/legacy-replay/README.md#categorical-labels-and-enum-values-style-spec-js-bug).

## Color arrays and alpha

`to-color` reads `[r, g, b, a]` as straight RGB channels in the range
0–255 and alpha in the range 0–1. Omitting alpha gives 1. The VM multiplies
RGB by alpha once for compositing. `to-rgba` returns the straight channels,
preserving the original RGB even when alpha is zero.

For example, `["to-rgba", ["to-color", ["literal", [64, 32, 16, 0.5]]]]`
returns `[64, 32, 16, 0.5]` in the VM. Style Spec JS 27.6.0 treats the array
as premultiplied and returns `[128, 64, 32, 0.5]`. For a portable expression
with separate channels, use `["rgba", 64, 32, 16, 0.5]`.

The [replay measurements](measurements/expression-replay/compatibility.md)
and [Rust compatibility tests](../tests/compatibility.rs) cover both decisions.

## Source URLs

Fetch `TiledSource::url` when present, even if the style also supplies
`tiles`. Pass the response to `tile_json` to apply inline overrides.
An image source can start empty. Its `ImageSource::url` is now an
`Option<String>`. Skip fetching when it is `None`.

## Document validation

To use a paint property's default in a style document, omit the property.
An explicit `"line-width": null` has different effects depending on the API.

| Operation | Result |
| --- | --- |
| [Validate the document](usage.md#validate-a-style-document) with `Style::parse` or `style::validate` | A `PropertyType` error at the paint property. |
| [Compile only the layers](usage.md#diagnose-layer-expressions) with `CompiledLayers::compile` | The width evaluates to its default of 1 without a compilation diagnostic. |
| [Edit a layer](usage.md#apply-a-batch-of-layer-edits) with `LayerEditor::set_paint_property` or `LayerEdit::paint` | Passing JSON `null` removes the declaration, as in GL JS `setPaintProperty`. |

When inspecting a leniently compiled layer, call
`layer.paint_properties().declared(key)` or `layer.layout_properties().declared(key)`.
An omitted property returns `None` and an explicit null returns
`Some(Declared::Null)`. Both give `false` for `is_set(key)`. A declaration
that explicitly supplies the default value gives `true`.

A `text-font` expression must spell out its possible font lists as literals.
A `line-gradient` on a non-ref line layer requires a GeoJSON source with
`lineMetrics: true`. Custom DEM factors and `baseShift` require
`encoding: "custom"`. The v8 validator rejects the deprecated `constants` object.

The upstream validator accepts some inputs outside the documented source
types. Checked loading rejects arrays for `promoteId` and requires a URL
or an object for GeoJSON `data`.

Checked loading validates legacy layer filters before their permissive
conversion can hide malformed operands. The children of `none` must use
legacy syntax. Direct `compile_filter` calls keep their runtime behavior.
Hillshade light and color arrays require at least one entry. Raster layers
can specify either `resampling` or `raster-resampling`.

## Label values

For a compiled layer, a plain `text-field`, its default and string-valued
legacy stops evaluate to `Value::String`. A `format` expression produces
`Value::Formatted` and preserves the section options. A bare null in the
first position of `format` is a parse error. Later nulls and expressions
that return null can still produce empty sections.

## GeoJSON geometry

`Feature::with_geojson_geometry` projects coordinates into the tile without
clipping, simplifying, wrapping longitude or changing ring winding.
GL JS tiles GeoJSON before evaluating `within` and `distance`. A line that
crosses a tile edge, for example, can have a different nearest point after
clipping. To reproduce a renderer's geometry, pass its tiled coordinates,
extent and canonical tile ID to [`Feature::with_tile_geometry`](usage.md#supply-tile-coordinates).

## GeoJSON source filters

Use expression syntax to read a feature property in a GeoJSON source filter.
For example, write `["==", ["get", "a"], 1]`. The legacy layer filter
`["==", "a", 1]` passes validation in Style Spec 26.4.4, but compiling it as
a source expression fails because it compares a string with a number.

`Style::parse` reports this compilation error and rejects the document.
`StyleCompiler::compile` returns the error alongside a document
that omits the invalid filter. This can admit additional features.
Use strict parsing when the filter must be applied.

GeoJSON source `filter` and `clusterProperties` expressions do not bind the
style's declared `state` defaults. Matching MapLibre GL JS
(`geojson_worker_source.ts`), `["global-state", ...]` evaluates to `null`
unless global state is explicitly passed in `EvalContext`.

## Legacy composite functions

Consider a symbol size that goes from 1 at zoom 0 to 10 at zoom 2 for the same feature, with an exponential base of 2. At zoom 1, the result depends on the operation.

| Operation | Result | Reason |
| --- | --- | --- |
| Load with `Style::parse` and call `PropertyValue::evaluate` | 4.0 | Direct evaluation uses the declared base, giving the upper stop a weight of 1/3. |
| Read `PropertyValue::curve` and blend endpoint sizes | 5.5 | GL JS uses a linear weight of 1/2 for symbol sizing. |
| Call `compile_property_expression` and evaluate the result | 5.5 | Conversion uses linear zoom interpolation for interpolatable properties. |

Array outputs that cannot blend keep the lower zoom stop. Style Spec JS
blends every composite output, so `text-font` between `["A"]` and `["B"]`
gives `["ANaN"]`, and an upper `line-dasharray` stop with fewer items gives a
trailing NaN. ml-style-vm returns the lower stop instead, as the converted
`step` expression does. Number arrays whose upper stop is at least as long
blend over the lower stop's items, as in Style Spec JS.

These distinctions follow `createFunction` and `convertFunction` in `@maplibre/maplibre-gl-style-spec` 26.4.4. Use direct evaluation to preserve the original function. The [usage guide](usage.md#zoom-curves-and-legacy-functions) describes migration behavior.

## Legacy function validation

Style validation checks some legacy function fields more strictly than
Style Spec JS 27.6.0. It rejects `"base": 0`, although the reference sets a
minimum of 0. It rejects `colorSpace` on properties other than colors and
color arrays. It applies a property's minimum to each array element, so
`line-dasharray` stops such as `[-1]` fail. Style Spec JS checks only the
element type. These checks apply to identity functions too.

An identity `icon-image` that reads `""`, `null` or an array that prints as
an empty string gives no image, as in Style Spec JS. The function `default`
applies only when the property is missing.

`compile_filter` lowers malformed legacy comparisons without validating them.
A missing value counts as `null`, so `["none", ["==", "a"]]` compiles. Style
Spec JS rejects that filter in `featureFilter`, and `Style::parse` rejects it.
The [legacy replay](measurements/legacy-replay/README.md#rejected-or-permissive-input-intentional)
lists the reported cases.

## Duplicate stops in legacy functions

For `line-width: {"stops":[[1,2],[1,4],[5,8]]}` at zoom 2, `Style::parse` followed by `PropertyValue::evaluate` returns 5.0. The curve rises from 4 to 8 after zoom 1. As in MapLibre, `compile_property_expression` keeps the first output at zoom 1 and interpolates from 2 to 8, yielding 3.5. The explicit `convert_function` API reports the conflict at `stops[1][0]`, and `style::migrate` leaves the function unchanged.

## Line gradients

`Expression::is_step()` checks the outermost node, matching GL JS line gradient sampling. A `step` wrapped in `let` or `coalesce` returns false. Use `zoom_stops()` to inspect the zoom thresholds of a compiled property expression.

See [validation and evaluation limits](usage.md#compatibility-and-limits) and [compatibility tests](development.md#compatibility-cases).
