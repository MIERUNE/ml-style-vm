# MapLibre compatibility

The [Style Specification v8](../reference/v8.json) defines property types and
expression semantics. For cases it leaves open, we use the
[Style Spec implementation and fixtures](https://github.com/maplibre/maplibre-style-spec/tree/825d7121b0540ab97ce2161d3b459b8a6c1bf7fb).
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

## Source URLs

Fetch `TiledSource::url` when present, even if the style also supplies
`tiles`. Pass the response to `tile_json` to apply inline overrides.
An image source can start empty. Its `ImageSource::url` is now an
`Option<String>`. Skip fetching when it is `None`.

## Document validation

`Style::parse` and `validate` reject explicit `null` values for paint properties
in a style document. Omit the property to use its default. For runtime edits,
`CompiledLayers::compile` treats `null` as a reset, as GL JS does in
`setPaintProperty`.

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
| Load with `Style::parse` and call `PropValue::evaluate` | 4.0 | Direct evaluation uses the declared base, giving the upper stop a weight of 1/3. |
| Read `PropValue::curve` and blend endpoint sizes | 5.5 | GL JS uses a linear weight of 1/2 for symbol sizing. |
| Call `compile_property_expression` and evaluate the result | 5.5 | Conversion uses linear zoom interpolation for interpolatable properties. |

These distinctions follow `createFunction` and `convertFunction` in `@maplibre/maplibre-gl-style-spec` 26.4.4. Use direct evaluation to preserve the original function. The [usage guide](usage.md#zoom-curves-and-legacy-functions) describes migration behavior.

## Duplicate stops in legacy functions

For `line-width: {"stops":[[1,2],[1,4],[5,8]]}` at zoom 2, `Style::parse` followed by `PropValue::evaluate` returns 5.0. The curve rises from 4 to 8 after zoom 1. As in MapLibre, `compile_property_expression` keeps the first output at zoom 1 and interpolates from 2 to 8, yielding 3.5. The explicit `convert_function` API reports the conflict at `stops[1][0]`, and `style::migrate` leaves the function unchanged.

## Line gradients

`Expression::is_step()` checks the outermost node, matching GL JS line gradient sampling. A `step` wrapped in `let` or `coalesce` returns false. Use `zoom_stops()` to inspect the zoom thresholds of a compiled property expression.

See [validation and evaluation limits](usage.md#compatibility-and-limits) and [compatibility tests](development.md#compatibility-cases).
