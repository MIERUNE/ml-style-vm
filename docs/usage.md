# Evaluating styles

For a complete document, start with [JSON input](#choose-a-json-entry-point)
and [validation](#validate-a-style-document).
For a renderer, [choose a plan](#choose-a-plan) and
[identify the inputs](#inspect-evaluation-inputs) that can change its results.
When the style changes, [apply a batch of layer edits](#apply-a-batch-of-layer-edits)
or [compile the next revision](#compile-successive-revisions).

## Choose a JSON entry point

If you have JSON text, pass it directly to the string API. These functions
check [nesting](#expression-nesting) before deserialization. If you already
have a `serde_json::Value`, use the corresponding value API.

| Task | JSON text | Parsed value |
| --- | --- | --- |
| [Validate and compile a style](#validate-a-style-document) | `Style::parse_str` | `Style::parse` |
| Load a style without validation | `Style::parse_lenient_str` | `Style::parse_lenient` |
| Load leniently with an optional [editor](#apply-a-batch-of-layer-edits) | `Style::parse_lenient_with_editor_str` | `Style::parse_lenient_with_editor` |
| [Detect legacy layer filter syntax](#compile-a-filter) | `compile_filter_str` | `compile_filter` |
| Require expression filter syntax | `compile_filter_expression_str` | `compile_filter_expression` |
| Compile against a result type | `compile_expression_str` | `compile_expression` |
| Apply property-specific camera restrictions | `compile_property_expression_str` | `compile_property_expression` |

Even the lenient text loaders return an error for malformed or excessively
nested JSON. The expression compilers take a parsed property specification
in both forms.

## Compile a filter

Use `compile_filter` for a layer's `filter` field. It detects legacy syntax using
the same rules as MapLibre GL JS. For example, `["==", "class", "class"]` tests
whether the feature's `class` property equals the string `"class"`.
Use `compile_filter_expression` to force expression syntax. It reads both operands
as string literals, so the same input is always true.

## Choose a plan

Choose by the output your caller needs. Share a plan across workers and
create one scan per worker.

| Output | API |
| --- | --- |
| One value per feature | [`Expression::scan` or `PropertyValue::scan`](#evaluate-expressions-at-a-fixed-zoom) |
| One boolean per feature and filter | [`FilterPlan`](#evaluate-multiple-filters-at-a-known-zoom) |
| Selected paint or layout values for features you already chose | [`PropertyPlan`](#evaluate-selected-properties) |
| A callback for each matching layer, optionally with property values | [`LayerPlan`](#evaluate-a-group-of-layers) |
| Owned feature indices per visible layer for reuse after the call | [`FilterGroup` and `Matches`](#retain-matches-by-layer) |

For example, use `LayerPlan` to filter a tile and evaluate paint in one pass.
If you cache the matches, use `PropertyPlan` to reevaluate paint for just
those features.

### Bind the evaluation environment

`Globals` holds zoom, pitch, bearing, relative symbol depth and global state. An `Environment` adds
image resources, script support and an optional filter zoom. Use `EvalContext::from(&env)` for
individual evaluations and single-expression scans. Filter, property and layer
plans bind the environment once with `plan.scan(&env)`. Pass the feature to
`scan.evaluate` or the feature and its state to `scan.evaluate_with_state`.
Filter and layer scans honor `env.filter_zoom` for filters. Properties use the
display zoom. Changing the original environment leaves existing scans intact.
Borrowed callbacks can still return different answers on successive calls.

For `is-supported-script`, supply a function that checks whether your text
engine can render the entire string legibly. The host can account for the
shaping engine and any loaded plugins. The default accepts all strings.

```rust
use ml_style_vm::{Environment, EvalContext, compile_expression};
use serde_json::json;

let expr = compile_expression(&json!(["is-supported-script", "東京"]), &json!({"type":"boolean"}), None).unwrap();
// Example host with ASCII-only text support.
let env = Environment::default().with_supported_script(&str::is_ascii);
assert_eq!(expr.evaluate(&EvalContext::from(&env)).to_json(), json!(false));
```

For direct evaluation, `EvalContext::with_supported_script` accepts the same
callback. If the renderer caches labels, invalidate them when support changes.
Callbacks for script support and image lookup must be `Sync`, so environments,
contexts and scans can move between worker threads. Borrow shared data such as
an image map rather than state behind a `RefCell`.

Set sample inputs (`line_progress`, `heatmap_density`, `elevation` and
`accumulated`) on the individual context or property scan before each sample.

`Expression::explain()` returns `analysis::ExpressionInfo`. Its `ExecutionPath`
is the static plan (`Constant`, `Compiled` or `Interpreted`) before runtime
fallbacks, zoom specialization and caching. A compiled expression can still fall
back to the interpreter for some inputs.

## Evaluate expressions at a fixed zoom

`Globals::default()`, `EvalContext::default()` and `EvalContext::new(&feature)` use zoom 0.
Use `EvalContext::at_zoom(z).with_feature(&feature)` to specify the camera zoom.
Pass `f64::NAN` only when the zoom is unspecified.

To supply per-feature state, use
`EvalContext::at_zoom(z).with_feature_with_state(&feature, &state)`.
In a loop, call `ctx.set_feature_with_state(&feature, &state)` for each pair.
Selecting a feature with `with_feature` or `set_feature` clears prior feature state.

Call `expression.scan()` or `property.scan()` once per worker. Pass the current
`EvalContext` to each evaluation. The scan specializes composite expressions
on first use and refreshes them when the zoom changes. Supported steps and
numeric interpolations share compiled intervals across scans.

Use `Expression::try_evaluate` for runtime errors and `Expression::evaluate` for fallback values. Inspect `is_feature_constant`, `is_zoom_constant` and `needs_geometry` when planning evaluation. Other inputs such as feature state and available images can also affect results.

`PropertyValue` and `ExpressionScan` also provide `try_evaluate`. They return expression errors directly. For enum properties, an unknown string result produces a runtime error at the expression root. The ordinary evaluator returns the property default. A legacy function that selects its own default returns that value in `Ok`.

When supplying a property specification to `compile_expression` or `compile_property_expression`, keep numeric defaults and numeric array elements within the inclusive `minimum` and `maximum` bounds. Errors point to `default` or the offending array element.

For a filter and one property, keep both scans outside the feature loop.

```rust
use ml_style_vm::{EvalContext, Feature, Object, Properties, Value, style::{Style, Paint}};
use serde_json::json;

let doc = Style::parse(json!({"version": 8,
    "sources": {"map": {"type": "vector", "url": "local://tilejson"}},
    "layers": [{
    "id": "roads", "type": "line", "source": "map", "source-layer": "road",
    "filter": ["==", ["get", "class"], "primary"],
    "paint": {"line-width": ["interpolate", ["linear"], ["zoom"], 10, 1, 14, ["get", "width"]]}
}]})).unwrap();
let layer = &doc.layers()[0];
let mut filter = layer.filter().unwrap().scan();
let mut width = layer.paint(Paint::LineWidth).scan();
let props = Object::from_iter([("class".into(), Value::from("primary")), ("width".into(), Value::Number(5.))]);
let road = Feature::new(Properties::Object(props.into()));
let ctx = EvalContext::at_zoom(12.).with_feature(&road);
assert!(filter.evaluate(&ctx).is_truthy());
assert_eq!(width.evaluate(&ctx).as_f64(), Some(3.));
```

Scans share compiled code and keep dictionary mappings local to each worker.
You can reuse a scan when switching tiles or zooms. For several properties or
layers, use a `PropertyPlan` or `LayerPlan` to share work across expressions.

## Inspect evaluation inputs

Use `PropertyValue::from` to wrap a `Value` or `Expression`. Passing an
`Arc<Expression>` shares the compiled program. The accessors `as_literal()`
and `as_expression()` borrow the underlying value when available. Both can
return `None` for a legacy function. Use `evaluate()` for all three forms.
Use `is_constant()` to check zoom and feature dependence even when the
property is an expression. Use `PropertyMap::declared` to check how a
property was written in the original JSON.

Use `property.evaluate(&ctx)` to supply the same feature state, image lookup, and globals as a prepared property. A constant property may still read the sprite dictionary. `is_input_independent()` checks whether a property or expression requires any external evaluation input.

`Expression::dependencies()` and `PropertyValue::dependencies()` return a set of inputs collected at compile time. The set includes all branches and let bindings. It includes global state reads in styles, even when the style declares defaults.

```rust
use ml_style_vm::{analysis::Dependencies as D, compile_filter};
use serde_json::json;

let filter = compile_filter(&json!(["==", ["get", "class"], ["global-state", "selected"]]), None).unwrap();
let inputs = filter.dependencies();
assert!(inputs.contains(D::FEATURE_PROPERTIES | D::GLOBAL_STATE));
assert!(!inputs.intersects(D::GEOMETRY | D::FEATURE_ID));
```

`Kind` describes feature and zoom dependence. For example, `line-progress` has `Kind::Constant` and depends on `Dependencies::LINE_PROGRESS`. Check `dependencies().is_empty()` when testing whether evaluation needs external inputs. Spatial predicates require both feature coordinates and a canonical tile ID. The `SUPPORTED_SCRIPT` flag marks expressions that can call the host’s script support check. Without a callback, `is-supported-script` returns true without evaluating its argument.

`Dependencies::scope()` tells a host how long one result can be kept. `Scope::Environment` results serve every feature of a frame, `Scope::Feature` results serve one feature, and `Scope::Sample` results must be evaluated for every sample. Intersect the dependencies with `Dependencies::ENVIRONMENT_INPUTS` to find which camera, global state or sprite changes invalidate a kept result. For example, a `text-field` that reads only properties has no environment inputs, so its text can be stored with the tile and reused across zooms.

Symbol filters can read `pitch` and `bearing` in degrees (both default to zero). For `distance-from-camera`, pass the symbol’s depth along the view direction relative to the map center with `Globals::with_distance_from_camera`. The ratio defaults to one, which applies everywhere on an unpitched map.

Standalone filters accept all three operators. `StyleCompiler` rejects them in other layer filters and in paint or layout properties. Include each input reported by `Dependencies::PITCH`, `Dependencies::BEARING` or `Dependencies::DISTANCE_FROM_CAMERA` in any filter cache key. Relative depth can vary between symbols in the same view.

### Supply tile coordinates

For `within` and `distance`, pass the source layer's extent and canonical tile ID to
`Feature::with_tile_geometry`. Both this method and `with_geojson_geometry` bind the tile ID to the coordinates.
`EvalContext::with_canonical` only supplies a fallback for raw coordinates from `with_geometry`.
An extent of zero is invalid. The builder scales each point in place to an
extent of 8192, preserving fractional values and coordinates outside the tile.
Use `Feature::with_geometry` for coordinates already in those units.
Use `GeometryType::from_mvt(code)` for a tile geometry code. Code zero maps to
`GeometryType::Unknown`. An absent geometry type yields null. GeoJSON input
maps multi-part geometries to the type of their parts.

If your host already tiles GeoJSON, pass the resulting coordinates to
`with_tile_geometry` to evaluate the same shapes the renderer draws.
`with_geojson_geometry` projects the original coordinates directly.
See [GeoJSON preprocessing](compatibility.md#geojson-geometry) for cases
where clipping or simplification changes the result.

```rust
use ml_style_vm::{CanonicalTileId, EvalContext, Feature, GeometryType, compile_expression};
use serde_json::json;
use std::num::NonZeroU32;

let feature = Feature::default()
    .with_geometry_type(GeometryType::Point)
    .with_tile_geometry(vec![vec![[2048., 2048.]]], NonZeroU32::new(4096).unwrap(), CanonicalTileId { z: 0, x: 0, y: 0 });
let ctx = EvalContext::new(&feature);
let distance = compile_expression(
    &json!(["distance", {"type": "Point", "coordinates": [0, 0]}]),
    &json!({"type": "number"}),
    None,
).unwrap();
assert_eq!(distance.try_evaluate(&ctx).unwrap().as_f64(), Some(0.));
```

### Read source metadata

When a style supplies both a TileJSON URL and tile templates, fetch the URL
and apply the templates as overrides. See [source URLs](compatibility.md#source-urls).

For a vector source, `TiledSource::promote_id` preserves either a shared property name or a map of names by source layer. Use the vector tile layer name for the lookup. The caller supplies the resulting feature ID to the evaluator. Retain the original ID when the source layer has no override.

```rust
use ml_style_vm::source::Source;
use serde_json::json;

let source = Source::from_json(json!({
    "type": "vector", "url": "tiles.json",
    "promoteId": {"roads": "road_id"}
}));
let ids = source.tiled().unwrap().promote_id.as_ref().unwrap();
assert_eq!(ids.property_for_layer("roads"), Some("road_id"));
assert_eq!(ids.property_for_layer("water"), None);
```

For GeoJSON, `GeoJsonOptions::promote_id` holds the string form only. A source-layer map leaves this option unset.

`TileJson::min_zoom` and `TileJson::max_zoom` preserve fractional zoom levels as `f64`. Callers that select integer tile levels choose how to round these bounds.

`TiledSource::url` is kept when the style also lists `tiles`. Fetch the document and pass it to `TiledSource::tile_json`. Fields set in the style take precedence and the document supplies the rest. `ImageSource::url` is optional because an image source may start empty and receive its image at runtime.

`TileJson::attribution` and `GeoJsonOptions::attribution` preserve raw strings, including HTML. Sanitize untrusted markup before rendering it as HTML. For tiled sources, an empty style string overrides the document with `Some("")`. A missing or null field defers to TileJSON. A non-string, non-null style value masks the document and resolves to `None`.

For vector sources, `TileJson::sparse` defaults to `false`. A style can explicitly set `false` to override a sparse TileJSON document. Missing or null style values defer to the document. When enabled, the renderer can slice an ancestor tile after a 404. A 204 still represents an existing empty tile. The caller handles fetching and slicing.

`TileJson::encoding` preserves a recognized `TileEncoding::Vector` or `TileEncoding::Dem` value. A non-null style field overrides TileJSON. Missing and unknown names leave the field unset.

For vector sources, `vector_encoding()` returns `VectorEncoding::Mvt` (the default) or `VectorEncoding::Mlt`. The caller supplies the tile decoder. For raster DEM sources, `dem_encoding()` defaults to `DemEncoding::Mapbox`. For `DemEncoding::Custom`, read the coefficients from `TiledSource::dem_factors`.

### Select updates by global state key

Call `Layer::global_state_keys()` once per compiled layer revision. Cache the
returned `analysis::LayerGlobalStateKeys` (skipping layers where `is_empty()` is
true) and compare snapshots with `GlobalState::changed_keys(previous, next)` to
check every group that intersects the changed keys. A single key can affect
multiple groups. With incomplete inputs `global_state_keys()` returns `None`, so
keep the layer eligible for a full update.

```rust
use ml_style_vm::{GlobalState, style::Style};
use serde_json::json;

let style = Style::parse_lenient(json!({"layers":[{
    "id":"roads", "type":"line",
    "layout":{"visibility":["global-state","show"]},
    "paint":{"line-width":["number",["global-state","width"],1]}
}]}));
let layer = &style.layers()[0];
let keys = layer.global_state_keys().unwrap();
assert!(!keys.is_empty());
assert!(keys.visibility.contains("show"));
assert!(!keys.layout.contains("show"));
assert!(keys.paint.contains("width"));
assert!(layer.paint("line-width").global_state_keys().contains("width"));

let next = GlobalState::from_values(&json!({"width": 3})).unwrap();
let changed: Vec<&str> = GlobalState::changed_keys(None, Some(&next)).collect();
assert_eq!(changed, ["width"]);
```

Use `Expression::global_state_keys()` for a filter or expression and
`PropertyValue::global_state_keys()` to select individual properties. These
sets include every branch and binding, even when compilation fixed the
value of a global. The host decides which resources to rebuild. Runtime
dependency flags still describe the inputs needed for evaluation.

### Select updates by feature state key

Call `Layer::feature_state_keys()` to find which feature-state keys a layer's
paint properties read, or `PropertyValue::feature_state_keys()` and
`Expression::feature_state_keys()` for individual properties and expressions.
A computed key or an uncompiled layer declaration yields `PropertyKeys::All`,
for which `contains` is always true.

```rust
use ml_style_vm::{analysis::PropertyKeys, style::Style};
use serde_json::json;

let style = Style::parse_lenient(json!({"layers":[{
    "id":"roads", "type":"line",
    "paint":{"line-width":["case",["boolean",["feature-state","hover"],false],4,1]}
}]}));
let layer = &style.layers()[0];
assert_eq!(layer.feature_state_keys(), PropertyKeys::Known(["hover".into()].into()));
assert!(layer.paint("line-width").feature_state_keys().contains("hover"));
```

### Find the feature properties a style reads

`Expression::property_keys()` and `PropertyValue::property_keys()` inspect compiled expressions, filters and legacy functions on demand. `Layer::property_keys()` also includes paint, layout and token substitution in `text-field` and `icon-image`. Use `PropertyKeys::for_layers` to combine selected layers, or query a document by source, source layer and a half-open range of style zooms.

```rust
use ml_style_vm::{analysis::PropertyKeys, style::Style};
use serde_json::json;

let doc = Style::parse(json!({"version": 8,
    "sources": {"map": {"type": "vector", "url": "local://tilejson"}},
    "layers": [{
    "id": "places", "type": "symbol", "source": "map", "source-layer": "place",
    "filter": ["==", "class", "city"], "layout": {"text-field": "{name}"}
}]})).unwrap();
let keys = doc.property_keys("map", Some("place"), 8.0..12.0);
assert_eq!(keys, PropertyKeys::Known(["class".into(), "name".into()].into()));
```

`Known` includes all possible branches and may be empty. A dynamic key, a whole-object `["properties"]` read or an uncompiled layer declaration yields `All`. A key looked up in an explicit object only counts if evaluating the key or object itself reads feature properties. `keys.contains(name)` is always true for `All`.

These queries cover compiled layer evaluation. Before dropping attributes, check `CompiledLayers::compile` for skipped layers and retain any inputs needed for source processing such as `promoteId`, GeoJSON filters, clustering and application-specific lookups. Use the entire range of display zooms where the tile may be reused, including overzoom.

### Check when a filter can match

Use `Expression::filter_constraints` with the half-open range of zooms passed to the filter. `Layer::filter_constraints` also intersects the range with the layer's `min_zoom` and `max_zoom`. Use the layer method when both zooms are the same.

```rust
use ml_style_vm::{Value, compile_filter};
use serde_json::json;

let roads = compile_filter(&json!(["all",
    [">=", ["zoom"], 12],
    ["in", ["get", "class"], ["literal", ["primary", "motorway"]]]
]), None).unwrap();
assert!(roads.filter_constraints(0.0..12.0).is_impossible());
let bounds = roads.filter_constraints(10.0..16.0);
assert_eq!(bounds.zoom_ranges().first(), Some(&(12.0..16.0)));
let classes = bounds.property_values("class").unwrap();
assert!(classes.iter().any(|v| v.strict_eq(&Value::from("primary"))));
assert!(!bounds.property_allows("class", None));
assert!(!bounds.property_allows("class", Some(&Value::from("path"))));
```

The analysis handles direct zoom comparisons, zoom steps, property equality, numeric bounds, presence and array membership, including legacy filters. It combines necessary conditions through `all`, `any`, negation, `case` and `match`. It follows `let` bindings and leaves runtime global state unconstrained. Dynamic keys, collators and unsupported conditions leave the affected input unrestricted. Large sets can widen to unknown. Keep evaluating candidate features because the analysis can lose correlations between properties and zooms.

`property_number_range` gives inclusive numeric bounds. `property_allows` also checks exclusions and distinguishes an absent key (`None`) from a present null (`Some(&Value::Null)`). Use `bounds.may_match(zoom, &feature.properties)` with complete properties to reject impossible candidates before evaluation.

`Style::property_keys` considers display zoom only. To exclude entire layers whose filters cannot pass, use `doc.filtered_property_keys("map", Some("roads"), 8.0..12.0, None)` when the filter uses the display zoom. If the renderer evaluates filters at a separate tile zoom, pass that range as the last argument, for example `Some(14.0..15.0)` for tiles evaluated at zoom 14. Both ranges are half-open. All potential reads of surviving layers are retained.

## Evaluate multiple filters at a known zoom

Use `FilterPlan` when many features share the same set of filters. Select layers for one source layer first. The plan shares ownership of the expressions via `Arc` and can outlive the document. Reuse the plan and the output buffer across features and tiles.

```rust
use ml_style_vm::{Environment, Feature, Object, plan::FilterPlan, Value, compile_filter};
use serde_json::json;
use std::sync::Arc;

let zoom = 12.0;
let filters = ["primary", "path"].map(|class| {
    Arc::new(compile_filter(&json!(["==", ["get", "class"], class]), None).unwrap())
});
let features = ["path", "primary"].map(|class| {
    Feature::from_properties(Object::from_iter([("class".into(), Value::from(class))]))
});
let plan = FilterPlan::new(&filters);
let env = Environment::at_zoom(zoom);

// Allocate a separate scan and output buffer per worker.
let mut scan = plan.scan(&env);
let mut results = vec![false; filters.len()];
for feature in &features {
    let stats = scan.evaluate(feature, &mut results);
    assert!(stats.decided_without_evaluation <= filters.len());
    assert_eq!(results.iter().filter(|&&hit| hit).count(), 1);
}

// Or evaluate all features with the same context, one row per feature.
let mut rows = vec![false; features.len() * filters.len()];
let stats = scan.evaluate_many(&features, &mut rows);
assert_eq!(stats.copied_rows, 0); // These features use object properties.
assert_eq!(rows, [false, true, true, false]);
```

If you maintain your own feature index or cache, use the analysis method that matches the decision you need to make.

- **Can I skip this feature?** `filter_equality()` identifies a required comparison. Treat a missing property as null and use `Value::strict_eq`. Signed zeros compare equal and NaN never matches. If the comparison succeeds, check the full filter unless `exact` is true.
- **Can I reuse a previous result?** `filter_inputs()` lists the properties and any geometry type needed for the same filter at fixed globals and filter zoom. Preserve the original inputs. For example, `has` can distinguish a missing property from null, and dividing by positive and negative zero can produce opposite infinities.

If either method returns `None`, evaluate the filter normally for that decision.

For a hash index, convert each required literal with `PropertyRef::from(equality.value).equality_key()`. Fall back to evaluation for literals without a key. Look up features with `properties.get(equality.key).unwrap_or(PropertyRef::Null).equality_key()`. Only compare keys when both are present. Keep the original property values for result caches.

For MVT input, `Expression::scan()`, `PropertyValue::scan()`, and `FilterPlan::scan(&env)` keep dictionary mappings local to the caller. Create one scan per worker and reuse it across features. A change of dictionary rebuilds the mapping. For a single evaluation, call `evaluate` directly. `FilterPlan::evaluate_many` already uses local mappings.

The plan skips impossible filters and can select a group of candidates by
property value. `scan.dispatch_key()` reports the first such property. Large
groups can narrow the candidates again using a second property.

Read matches from the output buffer. The returned `FilterStats` describes
work saved during the call.

- `evaluate` and `evaluate_with_state` report `decided_without_evaluation`,
  the number of filter decisions made without individual evaluation.
- `evaluate_many` evaluates without feature state and reports `copied_rows`.
  It can reuse earlier rows in the same call when MVT features share a
  dictionary and have identical filter inputs.

For chunked input, reuse a `FilterScan` and call `scan.evaluate_many` with
a buffer of `chunk.len() * plan.filter_count()` booleans. Dictionary bindings
can be reused across chunks. Each call fills its own rows independently.

Use `scan.evaluate_with_state(feature, state, &mut results)` for changing feature state.
The batch method evaluates rows individually for object properties, dynamic keys and filters that need feature IDs or coordinates. It also stops indexing when the first rows have little reuse.

Reuse the plan across zooms while the filter list is unchanged. Each scan binds the filter zoom from its environment. `scan.zoom_range()` reports the interval shared by the underlying program. A plan caches up to four intervals. Direct `step` expressions on zoom select an interval. Other zoom reads use the scan's runtime value, including comparisons and interpolation inside the selected arm. Create a new scan for a changed zoom. Filter results can change even within the same interval. Eviction leaves existing scans usable. A nonfinite zoom or missing feature triggers individual evaluation.

## Evaluate selected properties

`Layer::property_plan` accepts paint keys, layout keys, or a mixture using
`Property::Paint` and `Property::Layout`, substituting `Value::Null` for any
unavailable key so callers do not need a separate scalar fallback path. Use
`Layer::try_property_plan` when an unavailable key should return a `LayerPlanError`, or
`PropertyPlan::new` with borrowed property values to select outputs from
different layers without applying their filters. The plan owns the selection
and shares the compiled expressions. It can be stored alongside the document
or retained after the document is dropped.

```rust
use ml_style_vm::{Feature, FeatureParts, GeometryType, Properties, PropertyRef, Value, style::{Style, Paint}};
use serde_json::json;

let doc = Style::parse(json!({"version": 8,
    "sources": {"map": {"type": "vector", "url": "local://tilejson"}},
    "layers":[{"id":"points","type":"circle","source":"map","source-layer":"points","paint":{
    "circle-radius":["number",["get","size"],2], "circle-opacity":0.8
}}]})).unwrap();
let plan = doc.layers()[0].property_plan([Paint::CircleRadius, Paint::CircleOpacity]);
let env = ml_style_vm::Environment::at_zoom(12.);
let mut scan = plan.scan(&env);
let feature = Feature::new(Properties::Object(
    [("size".into(), Value::Number(6.))].into_iter().collect::<ml_style_vm::Object>().into()
));
let row = scan.evaluate(&feature);
assert_eq!(row[0].as_f64(), Some(6.));
assert_eq!(row[1].as_f64(), Some(0.8));

let parts = FeatureParts::new(&feature.properties)
    .with_geometry_type(GeometryType::Point)
    .with_id(PropertyRef::Number(17.));
assert_eq!(scan.evaluate_parts(parts)[0].as_f64(), Some(6.));
```

For a compact tile row, borrow the same `Properties` passed to `FilterGroup::evaluate_many`
and supply its geometry type and optional ID with `FeatureParts::new(..)`,
`with_geometry_type` and `with_id`. A string ID can borrow a `&str` via
`PropertyRef::from(name)`. Use
`scan.evaluate_parts_with_state(parts, &state)` for per-feature state.
Use the same input with `EvalContext::with_feature_parts` or
`set_feature_parts` for individual expressions and properties. Switching
inputs clears feature state. Attach it after selecting the new row.
Coordinates still require a full `Feature`.

Output order follows the request, including duplicate keys. Consume the returned
slice before the next call. Keep one scan per worker. It shares identical scalar
program results within a row and caches zoom-only results at the prepared zoom.
For MVT features it can reuse single-attribute results and entire rows when
the same combination of attributes recurs. Each scan keeps a bounded cache
and clears it when the tag dictionary changes. Expressions that read
feature state, geometry, image availability or script support prevent whole-row reuse.
Create a new scan for a different
zoom, global state or host callbacks. Use `scan.evaluate_with_state(&feature, &state)`
for per-feature state and `scan.set_tile(tile)` for unbound geometry. Set sample
inputs such as `scan.line_progress` or `scan.distance_from_camera` before evaluating.

## Evaluate a group of layers

Group layers by source and source-layer, then select visible layers for the
display zoom. Pass the layers and requested keys to `LayerPlan::new`. The plan visits matches in input order.
It shares repeated filters except those that can invoke host callbacks.
The callback receives the index in the input group and a temporary row of
values. Skipped layers retain their positions. The plan can outlive the layers,
so a renderer can keep its own array of drawing commands in the same order.

```rust
use ml_style_vm::{Environment, Feature, plan::LayerPlan, style::{Paint, CompiledLayers}};
use serde_json::json;

let input = json!({"layers":[
    {"id":"base","type":"line","filter":["<",["zoom"],12.25],
     "paint":{"line-width":["interpolate",["linear"],["zoom"],12,4,13,8]}},
    {"id":"inner","type":"line","filter":["has","name"],"paint":{"line-width":3}}
]});
let layers = CompiledLayers::compile(&input).0;
let plan = LayerPlan::new(&layers, [Paint::LineWidth]).unwrap();
let env = Environment::at_zoom(12.5).with_filter_zoom(12.);
let mut scan = plan.scan(&env);
let feature = Feature::default();

let mut ids = Vec::new();
scan.evaluate(&feature, |index, row| {
    ids.push(layers[index].id().to_owned());
    assert_eq!(row[0].as_f64(), Some(6.));
}).unwrap();
assert_eq!(ids, ["base"]);

let features = [Feature::default(), Feature::default()];
let mut hits = Vec::new();
scan.evaluate_many(&features, |feature, layer, row| {
    hits.push((feature, layer, row[0].as_f64()));
}).unwrap();
assert_eq!(hits, [(0, 0, Some(6.)), (1, 0, Some(6.))]);

// Visit matches without evaluating paint.
let filters = LayerPlan::filters_only(&layers);
let mut by_layer = vec![Vec::new(); filters.layer_count()];
filters.scan(&env).evaluate_many(&features, |feature, layer, _| {
    by_layer[layer].push(feature);
}).unwrap();
assert_eq!(by_layer[0], [0, 1]);

// Retain feature indices for each layer after the scan ends.
use ml_style_vm::GeometryType;
let groups = layers.filter_groups();
let (base, inner) = (groups[0].as_ref().unwrap(), groups[1].as_ref().unwrap());
assert_eq!(base.index(), inner.index());
let matches = base.evaluate_many(&env, &features, |f| (&f.properties, GeometryType::LineString));
assert_eq!(matches.features_for(base), [0, 1]);
assert!(matches.features_for(inner).is_empty());
assert_eq!(matches.union(), [0, 1]);
```

The base layer passes the filter at tile zoom 12. Its width is 6 at display zoom 12.5. Without `with_filter_zoom(12.)`, the filter would run at 12.5 and exclude the layer.

### Retain matches by layer

Use filter groups when the caller needs to revisit each layer's matches in
feature order. Call `CompiledLayers::filter_groups()`
once before transferring the layers to a renderer. This returns one optional group
handle per layer. For each tile, evaluate one handle per distinct `group.index()`
with `group.evaluate_many(&env, &features, parts)`, supplying only the features
of that source and source layer. Read each member with `hits.features_for(&group)`.
Slots remain stable across zooms and hidden members have empty results.
Use the normal unfiltered or full-feature path for layers without a handle.
The input slice can contain your own records. Return their properties and
geometry type from the accessor, which may run more than once per record.
The result owns its index lists.

Display zoom selects visible layers. Set `env.with_filter_zoom(tile_zoom)` for
predicates that use tile zoom. The group reuses its last selection within the
same zoom interval when visibility is input independent. Dynamic visibility
is checked again on every call.

Grouped filters can read properties, geometry type and zoom. Layers whose
filters read anything else have no handle. For IDs, coordinates or other
inputs, use `LayerPlan::filters_only` with full features and the appropriate
evaluation context. Use `LayerScan::evaluate_with_state` for feature state.

A group can retain one 256 KiB tile cache between scans. Concurrent scans
can evaluate independently when that cache is busy. Reuse requires matching
display and filter zooms. Results do not borrow the cache or the input.

### Configure a layer scan

The [MapLibre Style Spec](https://maplibre.org/maplibre-style-spec/layers/#filter) evaluates layer filters at integer zooms. For GL JS vector tiles, pass the tile's `overscaledZ` to `with_filter_zoom`. The display zoom alone cannot determine this value. Setting the geometry tile with `scan.set_tile` does not change the filter zoom.

The layer plan selects a filter program when you create the scan. It uses
the same [zoom intervals as `FilterPlan`](#evaluate-multiple-filters-at-a-known-zoom).
Direct zoom steps determine the intervals. Other zoom reads use the scan's
filter zoom at runtime. Cycling through five distinct intervals can evict
programs from the four-entry cache. Existing scans remain valid.

On native targets with `std`, workers can wait briefly for a cache lookup. Compilation happens outside the lock, so concurrent first scans can still build the same program. WebAssembly and `no_std` builds use nonblocking lookups.

A scan owns a snapshot of its environment, including global state and image resources. Create a new scan when the display zoom or state changes. Image lookups and script support checks still run in evaluation order on every check.

Every layer must support every requested key. Construction returns a
`LayerPlanError` identifying the layer and key for unavailable properties
and expressions requiring sample inputs such as `line-progress`. Evaluate
these individually with `EvalContext`.

Bulk calls visit features in slice order and matching layers in plan order.
Plans reading feature state reject bulk calls. Use
`scan.evaluate_with_state(&feature, &state, visit)` for individual states.
`scan.evaluate(&feature, visit)` evaluates with no feature state.
For spatial expressions, use `scan.set_tile(tile)` when the feature does
not carry its own tile ID. Pass `None` to clear the fallback. The scan
checks these inputs before emitting any rows.

For filter-only plans and selected line paint properties, `LayerScan::evaluate_many` can reuse matching layers and any requested values across tile dictionaries when the relevant attributes and geometry type agree. Changing the display or filter zoom invalidates these entries. The default budget is 256 KiB per scan, allocated on demand. It covers retained keys, results and the lookup table. Temporary buffers and allocator overhead are extra.

Use `plan.scan(&env).with_cache_budget(512 * 1024)` for a larger budget or `.with_cache_budget(0)` to disable cross-tile reuse. Reuse within a single batch remains enabled.
When a filter or selected property can call an installed image lookup or script support callback, the scan preserves single-feature evaluation order. Other plans can still batch features when the callback is present.

The plan accepts one set of keys common to every selected layer. Build separate groups
for different property selections. Property values are evaluated before any
renderer-specific token substitution.

## Apply a batch of layer edits

Use `style::LayerEditor` to add, remove, move or edit layers, change simple
state defaults and register or unregister simple GeoJSON sources. For other
source or root changes, [compile the next revision](#compile-successive-revisions).
Source data, including inline GeoJSON, stays with the host.

The editor resolves legacy `ref` inheritance once at initialization. Editing
a parent's filter leaves the child's inherited filter unchanged. To keep them
in sync, edit both in the same batch or recompile the document.

When loading both the document and an editor, use
`Style::parse_lenient_with_editor(json)`. They share the initial compiled
programs. If the declarations cannot be edited, the document is still
available and the editor is `None`. Later edits affect the editor's
revision. Look up a layer with `editor.layer(id)` or `editor.layer_index(id)`.

For one edit, call `add_layer`, `remove_layer`, `move_layer`, `set_paint_property`, `set_layout_property`,
`set_filter` or `set_layer_zoom_range`. The property setters and `LayerEdit` constructors take
a typed key or its JSON name. Pass literals directly and use `json!` for expressions.
Each call returns the same `LayerChanges` as a one-item batch. Use `apply_edits`
to validate and commit several changes together.

```rust
use ml_style_vm::style::{LayerEdit, LayerEditor, Layout, Paint};
use serde_json::json;

let style = json!({"layers": [
    {"id":"roads", "type":"line", "source":"s"},
    {"id":"labels", "type":"symbol", "source":"s"}
]});
let mut editor = LayerEditor::new(&style)?;
let paint = editor.set_paint_property("roads", Paint::LineWidth, 3)?;
assert!(paint.is_paint_only(0));

let changes = editor.apply_edits([
    LayerEdit::filter("roads", json!(["==", "class", "primary"])),
    LayerEdit::zoom_range("roads", Some(8.), None),
    LayerEdit::layout("labels", Layout::Visibility, "none"),
])?;
assert_eq!(changes.edited, [0, 1]);
assert_eq!(editor.layers()[0].min_zoom(), 8.);

let moved = editor.move_layer("labels", Some("roads"))?;
assert_eq!(moved.previous_indices, [1, 0]);
assert_eq!(editor.layer_index("labels"), Some(0));
assert!(moved.edited.is_empty());

let defaults = editor.apply_edits([
    LayerEdit::set_state_default("width", 5),
    LayerEdit::paint("roads", Paint::LineWidth, json!(["global-state", "width"])),
])?;
assert_eq!(defaults.changed_defaults, ["width"]);
assert_eq!(defaults.paint_edited, [1]);
editor.remove_state_declaration("width")?;
# Ok::<(), ml_style_vm::Errors<ml_style_vm::style::Diagnostic>>(())
```

Operations run in input order. The last assignment to a field wins. Use JSON
null to clear a filter, layout or paint declaration and `None` to clear a zoom bound
(unlike MapLibre GL JS `setLayerZoomRange`, where `null` leaves the bound unchanged).
Check that floating-point inputs are finite, since `serde_json` converts non-finite numbers to null.
The editor checks targets and bounds while staging edits, then validates only the
touched layout properties, paint properties and filter of each existing layer.
Inserted layers receive full declaration checks. A rejected batch leaves
the previous revision usable. A batch with no changes returns empty lists.

Use `editor.set_state_default(key, value)` for one declaration. A null
value keeps the declaration. Use `remove_state_declaration` to delete it.
The editor binds expressions to the final defaults of the batch. Runtime
overrides stay in the evaluation environment and a null override reveals
the current default. Refresh each root section with
`section.rebind_state_defaults(editor.state_defaults())` if
`changed_defaults` is nonempty. Keep the old section when this returns
`None`. The original parsed document is unchanged.

`edited` lists layers recompiled for changed declarations or bindings.
`affected` also includes
peers whose layout or zoom group may have changed (paint-only edits leave layout
groups unchanged). The lists `filter_edited`, `layout_edited`, `paint_edited`
and `zoom_edited` identify the fields that changed in the final revision.
These lists use final drawing order. Move a layer before an anchor ID or pass
`None` to move it to the top. A move can change group leaders without
recompiling any layers. For each valid final index `i`, use
`changes.previous_index(i)` to locate the layer's previous resources.
`previous_indices` is empty when the final order is unchanged. A layout
group's first index can move even when the group's contents stay the same.
Keep its cache identity separate from that index.

Insert a complete declaration before an existing ID or pass `None` to append
it. The host can stage a validated inline GeoJSON payload and send its source
metadata in the same batch. The editor checks the final set of sources even
when the layer appears first. A source cannot be removed while a layer uses
it. For new inherited layers, source options and other source types use a
retained `StyleCompiler`.

```rust
use ml_style_vm::style::{LayerEditor, LayerEdit};
use serde_json::json;

let mut editor = LayerEditor::new(&json!({"sources": {}, "layers": []}))?;
let dot = json!({"id":"dot", "source":"tool", "type":"circle"});
let mounted = editor.apply_edits([
    LayerEdit::add_layer(dot, None),
    LayerEdit::AddGeoJsonSource { id: "tool", line_metrics: false },
])?;
assert_eq!(mounted.inserted, [0]);
assert_eq!(mounted.previous_index(0), None);
let unmounted = editor.apply_edits([
    LayerEdit::RemoveGeoJsonSource { id: "tool" },
    LayerEdit::remove_layer("dot"),
])?;
assert_eq!(unmounted.removed, [0]);
# Ok::<(), ml_style_vm::Errors<ml_style_vm::style::Diagnostic>>(())
```

`removed` uses previous positions and `inserted` uses final positions.
A removed and re-added name appears in both lists and has no predecessor.
The corresponding source lists are `removed_sources` and `added_sources`.
Release retired resources even when the final layer list is empty.

Include inserted layers and surviving filter peers of removed layers when
refreshing shared batches. Pass the edited indices for which `changes.is_paint_only(i)` is false to
`editor.layers().filter_groups_for_layers(&indices)`. Replace every returned
handle, including peers and entries that are now `None`. A paint-only edit
can keep its filter but still require new feature attributes, coordinates or
mesh data. A new property read may require decoding a tile again if the host
previously discarded that attribute.

## Compile successive revisions

Compiled styles and layers are read-only. Use `doc.layers()` to borrow layers in compilation order and `doc.global_state()` to inspect the declared defaults. Consume the style with `doc.into_parts()` to move resources such as inline GeoJSON into a renderer. The resulting `CompiledLayers` preserves the order of `doc.layers()`. When moving layers into another collection, keep this order if you use `layout_group_index()` or `layout_zoom_group_index()` as indices.

Keep the editable JSON in your application. A `StyleCompiler` borrows each
revision for the call and shares unchanged layer programs with the previous
style. The compiler checks layer IDs, exact JSON syntax, inherited declarations
and the defaults of referenced state keys. It rebuilds sharing indices in document order and validates
source references on every edit. Changed layers can reuse unchanged expressions.

```rust
use ml_style_vm::style::StyleCompiler;
use serde_json::json;

let mut compiler = StyleCompiler::new();
let mut json = json!({"version":8,"sources":{},"layers":[{
    "id":"bg","type":"background","paint":{"background-opacity":0.5}
}]});
let first = compiler.compile(&json).into_result().unwrap();
json["layers"][0]["id"] = json!("renamed");
let result = compiler.compile(&json);
assert!(result.diagnostics().is_empty());
let second = result.into_result().unwrap();
assert_eq!(first.layers()[0].id(), "bg");
assert_eq!(second.layers()[0].id(), "renamed");
```

`Compilation::style()` borrows the fallback style even when errors are present.
Use `into_parts()` to keep the findings and the style together or `into_result()`
to reject errors. Earlier styles remain usable.
After selecting the new revision's visible layers for the same source, call
`plan.is_compatible_with(layers)` on a `LayerPlan` to reuse it for the same
output keys. The check compares layer IDs in order, filters and selected values.
Editing an unrelated paint property can leave the plan usable. Create a new
scan when the environment changes. For a single load,
`Style::parse(json)` (or `Style::parse(&json)`) avoids retaining the revision cache.

### Error handling

Expression compilation returns `ParseErrors`. Strict document compilation
returns `Errors<Diagnostic>` on failure. Both support indexing, iteration and
conversion to a vector. They implement `std::error::Error`, as do `ParseError`
and `RuntimeError`, so callers can propagate failures with `?`.

## Evaluate line properties

For features that have already passed a line layer's filter, use
`layer.try_property_plan([Paint::LineWidth, Paint::LineColor])` to select
the properties to evaluate. Create a scan with `plan.scan(&env)` and read
`scan.evaluate(feature)` in the requested order. Consume the returned slice
before the next call. Use `evaluate_with_state` for per-feature state.
For filters and paint across several layers, see
[Evaluate a group of layers](#evaluate-a-group-of-layers).

## Evaluate a numeric property

For text size or a sort key, create one `let mut scan = property.scan();`
per worker. Set the feature and zoom on the context before each call to
`scan.evaluate(&ctx).as_f64()`. The scan uses the property's defaults and
adjusts to zoom changes, so you can sample multiple zooms for one feature.

## Sample a color ramp

When all stops of a color interpolation are constant, the compiler converts them to Lab, HCL, OKLab or OKLCH once. Each converted stop uses 32 additional bytes. RGB uses the original colors. Ordinary evaluation benefits automatically, including nested expressions.

For a single color, call `expr.evaluate_color(&ctx)` or
`property.evaluate_color(&ctx)`. Both evaluate the input expression and
apply the same defaults as `evaluate`. The result is `Some(Color)` for a
color and `None` for any other effective value. A top-level ramp with
literal color stops returns the interpolated color by value without
allocating an `Arc` for the result. Input expressions can still allocate.
Use `try_evaluate` when you need the original error.

For a top-level interpolation with fixed colors, `Expression::color_ramp()` also exposes an iterator over samples. Supply the numeric input of the interpolation directly. For example, a ramp driven by `["*", 2, ["zoom"]]` takes a position of 6 at zoom 3. Positions may be unordered. The iterator reuses the current interval and reports errors per sample.

```rust
use ml_style_vm::compile_expression;
use serde_json::json;

let input = json!(["interpolate-lab", ["linear"], ["elevation"], 0, "blue", 800, "red"]);
let expr = compile_expression(&input, &json!({"type":"color"}), None).unwrap();
let ramp = expr.color_ramp().unwrap();
let colors = ramp.samples([0., 400., 800.]).collect::<Result<Vec<_>, _>>().unwrap();
```

## Read style metadata and initial camera settings

After parsing, `Style::name()` and `Style::metadata()` borrow the declared
name and JSON metadata. Use `center()`, `center_altitude()`, `zoom()`,
`bearing()`, `pitch()` and `roll()` to initialize the camera. Each returns
`None` when the style omits that setting.

`transition()` returns `None` for an absent section. An empty transition
object gives a 300 ms duration and a 0 ms delay. `font_faces()` lists
families in document order. A URL string becomes one face with an empty
Unicode range list. Use `Style::into_parts()` to take ownership of these
fields.

## Cache compiled styles and expressions

Enable the experimental `archive` feature to save a compiled style or expression
across runs. Only load archives from trusted sources. Limit the input size
before decoding. Combine
[`archive::format_key()`](../src/archive/mod.rs) with a digest of the input
and compilation options to identify a cache entry. The key includes the
format version, schema, math backend and crate release. Keep the original
JSON and recompile if the key changes or restoration fails.

```rust
# #[cfg(feature = "archive")]
# {
use ml_style_vm::{archive::Archive, style::Style};

let json = r#"{"version":8,"sources":{},"layers":[{"id":"sky","type":"background"}]}"#;
let style = Style::parse_str(json).unwrap();
let bytes = style.to_archive().unwrap().to_bytes().unwrap();

let archive = Archive::from_bytes(&bytes).unwrap();
let restored = Style::from_archive(archive).unwrap();
assert_eq!(restored.layers()[0].id(), "sky");
# }
```

For a standalone expression, use `Expression::to_archive` and
`Expression::from_archive`. To store filter plans or property keys alongside
a style, use `ArchiveBuilder` and keep the returned IDs. A restored filter
plan [specializes on its first scan for each zoom interval](../tests/archive.rs).

## Evaluate map-wide properties

`Style::parse` exposes `light`, `sky`, `terrain` and `projection` as optional sections. A missing section stays `None`. Within a declared section, omitted properties use the reference defaults. Both `get` and `evaluate` accept a JSON name or a key from the corresponding enum (`Light`, `Sky`, `Terrain` or `Projection`).

```rust
use ml_style_vm::{Environment, style::{Style, Light}};
use serde_json::json;

let doc = Style::parse(json!({
    "version": 8, "sources": {}, "layers": [],
    "light": {"intensity": ["interpolate", ["linear"], ["zoom"], 0, 0, 10, 1]}
})).unwrap();
let light = doc.light().unwrap();
let env = Environment::at_zoom(2.5);
assert_eq!(light.evaluate(Light::Intensity, &env).unwrap().as_f64(), Some(0.25));
assert_eq!(light.evaluate("anchor", &env).unwrap().as_str(), Some("viewport"));
```

Light, sky and projection properties accept zoom expressions, legacy zoom functions and `global-state` expressions. Pass the same `Environment` to `evaluate(key, &env)` and layer scans to share display zoom and global state. To migrate from `evaluate(key, zoom)`, use `evaluate(key, &Environment::at_zoom(zoom))` for document defaults.

If ambient color is missing or evaluates to null, it follows the light color. Missing or non-finite ambient intensity falls back to one minus the light intensity. Both fallbacks use the same environment. An explicit intensity of zero is preserved.

Terrain takes a raster DEM source name and a constant exaggeration. The evaluator computes target values. It does not animate transitions, transform coordinates or render terrain.

## Reuse compiled expressions

An omitted paint or layout property and an explicit `null` both evaluate to the property's default. Use `layer.paint_properties().declared(key)` or `layer.layout_properties().declared(key)` to distinguish omission (`None`) from explicit `null` (`Some(Declared::Null)`). The `is_set` method returns false for both and true for an explicit value, even when that value equals the default.

`StyleCompiler::compile` borrows the style JSON. Compiled layers own their data and can outlive the style. Legacy `ref` layers read inherited fields directly from their immediate parent and keep their own paint declarations.

A single call to `StyleCompiler::compile` shares repeated filters and property expressions across layers. Property declarations must also match, since they control type checks, allowed inputs and fallback values. The compiler retains the previous revision for reuse. Keep the returned layers to reuse them across features and zoom levels.

For MVT input, `TagTable::from_tags` accepts compact `TagValue` entries and flat key/value index pairs.
`TagTable::new` also accepts a pre-existing `Vec<Value>` and converts it once.
`Properties::get` returns an `Option<PropertyRef<'_>>` for both kinds of storage.
Use `as_str()` or `as_f64()` for a borrowed lookup and `to_value()` when the value must outlive the input.
A missing key returns `None`, while an explicit null returns `Some(PropertyRef::Null)`.

When several filters and property plans use the same wide MVT dictionary,
call `table.with_key_index()` before putting the table in an `Arc`. This
optional index maps names to every matching dictionary position. Each
program still assigns its own slot numbers and caches its own values.
The current implementation indexes 64–1,024 keys and uses the index for
sparse requests of at most one eighth of the dictionary. It uses 4–6
additional bytes per indexed key. Reuse scans when possible to avoid
binding altogether. [Binding measurements](measurements/zoom-bind/README.md)
cover initial construction and reuse.

For raw dictionary access, `keys()` and `values()` iterate in dictionary order.
`Properties::tags(table, start..end)` counts individual indices. For raw access, `TagRange::pairs()` preserves repeated keys and unchecked indices. Use `Properties::get` for the last valid value of a key.

```rust
use ml_style_vm::{PropertyRef, TagRange, TagTable, TagValue};

let table = TagTable::from_tags(vec!["road".into()], vec![TagValue::Bool(true)], vec![0, 0]);
let tags = TagRange::new(table.into(), 0..2);
let table = tags.table();
let mut pairs = tags.pairs();
let (key, value) = pairs.next().unwrap();
assert_eq!(table.key(key), Some("road"));
assert!(matches!(table.value(value), Some(PropertyRef::Bool(true))));
```

`PropertyRef::from(text)` borrows a `&str` without allocating. Its `to_value()` copies
the text. For a string from an object or tile dictionary, `to_value()` retains the
existing shared string. The dictionary itself owns its entries.

Both `Properties::Object` and `Properties::Tags` can use the same bytecode evaluator. The compiler keeps the expression tree for unsupported expressions and for inputs that fail runtime checks. No VM-specific setup is required.

Legacy filters that order a property against a string literal, such as `[">=", "code", "40201"]`, also compile. Strings compare in UTF-16 code-unit order, as in JavaScript, and values of other types do not match. In expression syntax, such as `["<", ["get", "code"], "b"]`, a value of another type is an error. These comparisons compile only where a `FilterPlan` turns that error into a rejected feature, which currently means zoom-dependent filters at a fixed zoom. Elsewhere they keep the expression tree.

For zoom-dependent color interpolation, the VM can select a branch once when the nonconstant stops use the same `match` input and labels with literal colors. At a fixed zoom, a scan can precompute the interpolated color for each branch.

The VM can also select literal arrays and fixed image names. An explicit `image` checks `Environment::image_lookup` on each evaluation, falling back to `Environment::available_images` when no callback is set. Use `let lookup = |name: &str| sprites.contains_key(name);` and `ctx.with_image_lookup(&lookup)` before calling `property.evaluate(&ctx)` to query a sprite dictionary directly. An implicit conversion from a string leaves the image marked unavailable. Image fallbacks using `coalesce` retain the tree evaluator's handling of unavailable names.

Style expressions read global state at evaluation time. For each key, the context takes precedence over the declared default. A key set to null in the context reads the declared default, as after GL JS `setGlobalStateProperty(name, null)`. A key without a value in either source yields null.

Use `GlobalState::from_object` for an existing `Object` or `Arc<Object>`.
`with_value` and `without_key` update one key and reuse the map when possible.
Clone the snapshot first to retain the previous values for `GlobalState::changed_keys`.
`ctx.set_global_state(None)` clears all overrides and preserves zoom and feature inputs.

For a `LayerPlan`, create a fresh scan when overrides change. Individual expression and property scans read the current context on each call.

```rust
use ml_style_vm::{EvalContext, GlobalState, style::{Paint, CompiledLayers}};
use serde_json::json;

let style = json!({
    "state": {"width": {"default": 3}},
    "layers": [{"id":"road", "type":"line", "paint":{
        "line-width": ["number", ["global-state", "width"]]
    }}]
});
let layers = CompiledLayers::compile(&style).0;
let width = layers[0].paint(Paint::LineWidth);
let overrides = GlobalState::default().with_value("width", 6.);
let mut ctx = EvalContext::at_zoom(12.);
assert_eq!(width.evaluate(&ctx).as_f64(), Some(3.));
let mut property = width.scan();
ctx.set_global_state(overrides.clone());
assert_eq!(property.evaluate(&ctx).as_f64(), Some(6.));
ctx.set_global_state(overrides.without_key("width"));
assert_eq!(property.evaluate(&ctx).as_f64(), Some(3.));
```

Standalone compilers bind a snapshot with `Some(&state)` and read the context at evaluation time with `None`. Choose `GlobalState::from_declarations(&style["state"])` for style defaults or `GlobalState::from_values(&values)` for a flat map. The latter preserves object values, including any field named `default`. Use `layer.is_hidden(&ctx)` to check visibility with the same inputs as the layer properties. If a filter reads global state, reuse its `FilterPlan` and create a new scan when the environment changes.

### Zoom curves and legacy functions

`PropertyValue::curve()` returns an `analysis::ZoomCurve`. For legacy composite functions, it reports linear interpolation between zoom stops to match how GL JS blends sampled symbol sizes. This applies regardless of how the function selects a value within each zoom table. Use `PropertyValue::evaluate()` for the property value at a particular zoom. It uses the function's declared `base`.

`convert_function` returns `Result<serde_json::Value, ParseErrors>`. Numeric labels such as `1` and `1.0` refer to the same stop. Conversion merges repeated labels with identical outputs and reports conflicting outputs at the repeated label. Use `Style::parse` to evaluate the original numeric curve when a repeated stop represents a discontinuity.

`compile_expression` and `compile_property_expression` follow MapLibre's legacy conversion rules. They keep the first output for repeated thresholds. For an interval function the first row sets the default and the second row supplies the first threshold. For composite functions, `convert_function` uses linear zoom interpolation for interpolated properties and steps otherwise. As in GL JS, this can change the value when `base` differs from one. `style::migrate` skips composite functions.

For example, suppose a feature has size 1 at zoom 0 and size 10 at zoom 2. With `base: 2`, the two calculations at zoom 1 give different results.

| Calculation | Weight of the upper stop | Size |
|---|---:|---:|
| Linear blending with `curve().interpolation` | 1/2 | 5.5 |
| Direct evaluation with `evaluate()` | 1/3 | 4 |

Lenient loading represents an empty camera function by its constant fallback.

## Validate a style document

Validation checks legacy function stops, output types and property limits. GeoJSON source filters use expression syntax such as `["==", ["get", "class"], "road"]`. Diagnostics include the source ID and expression path. The compiler checks `clusterProperties` only when clustering is enabled. Neither the reducer at index `[0]` nor the mapper at index `[1]` may read `zoom` or `feature-state`. Lenient loading skips invalid filters and retains successfully compiled cluster properties.

Use `Style::parse(style)` to reject styles with validation errors. Pass `&style` to keep the JSON for later edits, or pass an owned `style` to move `sources` and `metadata` into the compiled style without copying large inline GeoJSON documents (moved collections keep their spare capacity). A successful result accepts warnings. Use `StyleCompiler::new().compile(&style).into_parts()` to inspect warnings or recover a document with fallback values. Both reuse the compiled layers and root properties.

Call `style::validate(&style)` for diagnostics alone. Use `severity` to decide whether to reject the style and `code` to categorize findings. A path such as `layers[3].paint["line-width"][2]` identifies an argument in the original document, even when an earlier layer failed to compile.

```rust
use ml_style_vm::style::{StyleCompiler, Severity};
let style = serde_json::json!({"version":8, "sources":{}, "layers":[]});
let (document, diagnostics) = StyleCompiler::new().compile(&style).into_parts();
assert!(document.layers().is_empty());
assert!(!diagnostics.iter().any(|d| d.severity == Severity::Error));
```

Checks cover required structure, duplicate IDs, layer references, source compatibility, zoom ranges, literal property types and ranges, and errors from the expression compiler. Legacy layer functions and unmet property requirements produce warnings. Paint transitions are checked against the reference for the layer type, including nonnegative `duration` and `delay` values. Validation uses known defaults and skips conditions that depend on runtime values.

Use `lint` to flag empty zoom intervals, missing tile templates and [source combinations that GL JS accepts](style-tools.md#validation-and-linting) even when they cannot produce visible output.

For source types outside the bundled reference, the host is responsible for source validation and layer compatibility. These sources are represented as `Source::Unsupported`.

This is a subset of v8 validation. It does not fetch resources, verify external source layers, validate all root options or prove that expression results stay in range. `Style::parse_lenient` skips validation. Invalid filters leave layers unfiltered and invalid property expressions fall back to defaults.

## Diagnose layer expressions

For source references, document structure, property ranges and lint warnings, see [style tools](style-tools.md).

`CompiledLayers::compile` returns the compiled layers together with what the compiler had to drop on the way: layers skipped for lack of a `type`, filters and property expressions that do not compile, values that do not convert to the property type, and properties absent from the layer's active property table. Each dropped filter compiles to no filter and each dropped property to its default, so the diagnostics describe exactly the layers you get. Each finding is a `Diagnostic` with code `Compilation`, a path from the document root such as `layers[0].filter`, and the error message. These are the same entries that `validate` reports for layer compilation.

```rust
use ml_style_vm::style::CompiledLayers;
use serde_json::json;

let style = json!({"version": 8, "layers": [
    {"id": "roads", "type": "line", "paint": {"line-width": ["+", 1, "bad"]}}
]});
let (layers, diagnostics) = CompiledLayers::compile(&style);
assert_eq!(layers.len(), 1);
assert_eq!(diagnostics[0].path, r#"layers[0].paint["line-width"][2]"#);
```

Properties of layer types missing from the selected property table are not compiled, so they are not reported either. The diagnostics do not validate sources, resource URLs, layer IDs or the document as a whole.

## Optimize a style document

`style::optimize(&mut style)` simplifies paint expressions and returns the
number of changed paint declarations. Serialize the updated `serde_json::Value`
to save or distribute the style. See [optional rewrites and CLI flags](style-tools.md#optional-paint-rewrites)
for more options, including [when to prune by filter](style-tools.md#when-to-prune-by-filter).

```rust
use ml_style_vm::style::optimize;
use serde_json::json;

let mut style = json!({"version": 8, "layers": [
    {"id": "roads", "type": "line", "source": "roads", "paint": {"line-width": ["+", 2, 3]}}
]});
assert_eq!(optimize(&mut style), 1);
assert_eq!(style["layers"][0]["paint"]["line-width"], json!(["literal", 5.0]));
```

The export pass folds numeric and boolean paint expressions that compile to finite scalar constants. It also combines adjacent arms with identical outputs in paint `match` expressions whose outputs are all scalar literals. The input, label order and fallback are preserved. Invalid expressions, layout and filters are kept as written. Explicit properties such as `icon-offset: [0, 0]` stay in the document even when their value equals the default. When you compile a document in memory, constant expressions already fold during parsing. Compiled properties and filters also share a single copy of scalar global state for that document.

## Locale-sensitive comparisons

Enable the optional `intl-collator` Cargo feature to use ICU4X for `collator`
and expand the languages recognized by `resolved-locale`. For example,
`["==", "I", "i", ["collator", {"locale": "tr"}]]` returns false with the
feature and true with the default comparison. The default build omits ICU4X
and its [locale data](measurements/intl-collator.md). Both builds support
`no_std` with an allocator. With `std`, each thread caches its last comparison
settings and prepared collator.

ICU4X ships sorting data. GL JS requests search collation, which can differ
in both ordering and equality. The VM approximates German search with
phonebook collation and distinguishes Japanese hiragana and katakana when
both sensitivity flags are set. The existing English, German and Swedish
locale names are preserved. For other languages the VM uses ICU4X likely
subtags to shorten locale names such as `ja-JP` to `ja`. Unrecognized languages
fall back to `en-US`. This can differ from browser locale negotiation.
Changing the feature requires rebuilding cached archives. The feature leaves
`number-format` unchanged.

## Compatibility and limits

- The built-in property table covers every layer kind in the [bundled v8 reference](../reference/v8.json), including `fill-extrusion`.
- `Style::parse` rejects validation errors and accepts warnings. `StyleCompiler::compile` returns a document and the findings. `Style::parse_lenient` skips validation. In both fallback modes, an invalid filter can leave a layer unfiltered and an invalid property expression can use its default. Validation covers a subset of v8 and does not fetch resources or inspect tile schemas.
- GeoJSON source filters require expression syntax. For example, use `["==", ["get", "class"], "road"]` instead of the legacy layer filter `["==", "class", "road"]`. A background layer ignores string source references but still checks their types.
- Compiled expressions and filter plans can be shared across threads. Each worker needs its own evaluation context and output buffer. Callers supply feature geometry, tile coordinates and resources when an expression requires them.
- String comparison approximates search collation, with specific rules for German umlauts and Swedish letter order. Results can differ from the full locale data used by `Intl.Collator`.
- For a property that may be absent, use `layer.paint_properties().get(name)`. Calling `layer.paint(name)` with an unknown key panics.
- Internal hash tables use a fixed seed for reproducibility. They do not resist inputs crafted to cause hash collisions.
- With `std`, expressions such as `sin` and `cos` use Rust's `f64` methods. With `no_std`, they use [`libm`](../src/math.rs). Results can differ in the last bits between builds and from JavaScript's `Math` functions.
- With an empty delimiter, `split` returns one string per Unicode scalar value. For example, `["split", "😀", ""]` yields `["😀"]`. JavaScript splits the same input into two UTF-16 surrogate halves, which Rust strings cannot represent separately.
- Number formatting uses US grouping and decimal separators for all locales. The `number-format` expression checks three-letter currency codes, simple and compound unit identifiers, and the basic structure of locale tags. It does not canonicalize locales or fully validate Unicode extension contents. Invalid constant options fail compilation. Invalid dynamic options produce evaluation errors.

### Expression nesting

The compiler accepts up to 128 nested JSON arrays or objects per expression, including containers inside `literal`. It checks filters before syntax detection and checks legacy functions before conversion. The resulting expression must also fit the limit, including any `literal` wrapper added by the style compiler. Excessive nesting produces a parse error or a layer diagnostic.

The [JSON text APIs](#choose-a-json-entry-point) also check the entire input
before calling `serde_json`. This iterative check allows up to 127 nested
containers, matching the default deserializer limit. In a complete style,
the outer document, layer list and layer objects count toward those 127 levels.

```rust
use ml_style_vm::style::Style;

let deep = format!("{}{}", "[".repeat(10_000), "]".repeat(10_000));
assert!(Style::parse_str(&deep).is_err());
```

When deserializing into `serde_json::Value` directly, keep `serde_json`'s default recursion limit. For programmatically constructed values, bound the depth at construction time. Processing a style can recurse before the compiler checks its expressions, and dropping a deeply nested value can overflow the stack independently. Stack requirements depend on the expression, target and build profile. Debug builds can require larger stacks even within the nesting limit.

### Expression evaluation limits

The tree evaluator computes a `let` binding on first use. A binding read by several `var` expressions shares the result until that scope ends. A binding read by a single `var` is computed where it is read and is not held. Unused bindings are skipped. Each evaluation starts with fresh bindings.

| Limit | Default | Applies to |
| --- | ---: | --- |
| `MAX_BUILT_STRING` | 64 KiB | UTF-8 bytes built by `concat`, `join` (including separators) and `to-string`. Passing an existing string through `to-string` preserves it. |
| `MAX_SPLIT_PARTS` | 65,536 | Parts returned by a single `split`. |
| `MAX_BOUND_BYTES` | 16 MiB | Estimated size of the shared values held by all active `let` scopes. Arrays use a per-element estimate. |

Exceeding a limit during constant folding produces a compile error. At runtime, `try_evaluate` reports the error and `evaluate` returns the property default. These limits cover the operations above. Total memory use, evaluation time and recursion depth still depend on the input.

## Using no_std with alloc

For `no_std` with `alloc`, disable the default features of both dependencies.

```toml
[dependencies]
ml-style-vm = { version = "0.1", default-features = false }
serde_json = { version = "1", default-features = false, features = ["alloc"] }
```

The application supplies a global allocator. The target must support pointer-width atomics for `Arc`. The optional `archive` feature also works without `std`. The internal test features require `std`.

Lazy initialization uses spin locks. Avoid calling the evaluator from an interrupt that can preempt initialization.
