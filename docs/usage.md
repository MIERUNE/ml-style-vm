# Evaluating styles

Start with [five roads and one layer](#evaluate-five-roads) to see filtering
and paint evaluation together. For an overview of the VM, see the
[illustrated walkthrough](how-it-works.md).

| Task | Sections |
| --- | --- |
| Load and check JSON | [Entry points](#choose-a-json-entry-point), [validation](#validate-a-style-document), [layer diagnostics](#diagnose-layer-expressions) |
| Evaluate features | [Filter syntax](#compile-a-filter), [a single expression](#evaluate-expressions-at-a-fixed-zoom), [choosing a batch plan](#choose-a-plan) |
| Prepare a tile | [Source metadata](#read-source-metadata), [required properties](#find-the-feature-properties-a-style-reads), [MVT attributes](#read-vector-tile-attributes), [coordinates](#supply-tile-coordinates) |
| Render a tile | [Select visible layers](#evaluate-a-group-of-layers), [keep matches](#retain-matches-by-layer), [set display and filter zooms](#configure-a-layer-scan) |
| Respond to input changes | [Evaluation inputs](#inspect-evaluation-inputs), [global state](#select-updates-by-global-state-key), [feature state](#select-updates-by-feature-state-key) |
| Update or reuse a style | [Choose an update path](#choose-an-update-path), [layer edits](#apply-a-batch-of-layer-edits), [whole-document revisions](#compile-successive-revisions), [persistent caches](#cache-compiled-styles-and-expressions) |
| Investigate unexpected results | [Plan and scan errors](#diagnose-a-plan-or-scan-error), [runtime fallbacks](#error-handling), [compatibility and limits](#compatibility-and-limits) |

## Evaluate five roads

The [example style](examples/roads.json) has one visible line layer.
It hides paths, draws primary roads at half their recorded width and
gives every other road a width of 1. The five features come from the
[tile diagram](how-it-works.md#run). The example supplies them in memory,
so the VM never needs to fetch the source URL.

Run `cargo test --locked -p ml-style-vm --doc UsageExamples` from the
repository root to check this example and the others in this guide.
If you copy the code into your own project, adjust the path to the style.

The `LayerPlan` requests width and color in that order. Its callback
receives the original feature index for each match.

```rust
use ml_style_vm::{Environment, Feature, Object, Value, color::Color, plan::LayerPlan};
use ml_style_vm::style::{Paint, Style};

let json = std::fs::read_to_string("docs/examples/roads.json").unwrap();
let style = Style::parse_str(&json).unwrap();
let plan = LayerPlan::new(style.layers(), [Paint::LineWidth, Paint::LineColor]).unwrap();

let roads = [
    ("A", "primary", 12.0),
    ("B", "path",     2.0),
    ("C", "primary",  8.0),
    ("D", "minor",    5.0),
    ("E", "path",     1.0),
];
let features = roads.map(|(_, class, width)| {
    Feature::from_properties(Object::from_iter([
        ("class".into(), Value::from(class)),
        ("width".into(), Value::Number(width)),
    ]))
});

let env = Environment::at_zoom(12.0);
let mut scan = plan.scan(&env);
let orange = Color::parse("orange").unwrap();
let mut drawn = Vec::new();
scan.evaluate_many(&features, |index, _, row| {
    assert_eq!(row[1].as_color(), Some(&orange));
    drawn.push((roads[index].0, row[0].as_f64().unwrap()));
}).unwrap();
assert_eq!(drawn, [("A", 6.0), ("C", 4.0), ("D", 1.0)]);
```

Roads B and E never reach the callback. To see which inputs the filter
and paint read, [inspect this style with the CLI](style-tools.md#inspect-the-example-style).
To see what happens when a width is a string, [check for runtime errors](#error-handling).
For decoded vector tiles, [read the same attributes from a dictionary](#read-vector-tile-attributes).
For tiles with several layers, [group them by source and source layer](#evaluate-a-group-of-layers).

## Choose a JSON entry point

If you have JSON text, pass it directly to the string API. These functions
check [nesting](#expression-nesting) before deserialization. If you already
have a `serde_json::Value`, use the corresponding value API.

| Task | JSON text | Parsed value |
| --- | --- | --- |
| [Validate and compile a style](#validate-a-style-document) | `Style::parse_str` | `Style::parse` |
| Validate and compile with an optional [editor](#apply-a-batch-of-layer-edits) | `Style::parse_with_editor_str` | `Style::parse_with_editor` |
| Load a style without validation | `Style::parse_lenient_str` | `Style::parse_lenient` |
| Load leniently with an optional [editor](#apply-a-batch-of-layer-edits) | `Style::parse_lenient_with_editor_str` | `Style::parse_lenient_with_editor` |
| [Detect legacy layer filter syntax](#compile-a-filter) | `compile_filter_str` | `compile_filter` |
| Require expression filter syntax | `compile_filter_expression_str` | `compile_filter_expression` |
| Compile against a result type | `compile_expression_str` | `compile_expression` |
| Apply property-specific camera restrictions | `compile_property_expression_str` | `compile_property_expression` |

Even the lenient text loaders return an error for malformed or excessively
nested JSON. The expression compilers take a parsed property specification
in both forms.

## Limit style input

For style text from an external source, first bound the bytes read and decompressed by the host. Then apply inclusive limits before compiling. These example values are an application policy. The defaults leave all three limits unset and keep the existing 127-container depth limit.

```rust
use ml_style_vm::style::{Style, StyleLimits};

let limits = StyleLimits::default()
    .with_max_bytes(2 * 1024 * 1024)
    .with_max_values(250_000)
    .with_max_layers(512);
let json = r#"{"version":8,"sources":{},"layers":[]}"#;
let style = Style::parse_str_with_limits(json, limits).unwrap();
assert!(style.layers().is_empty());
```

The byte count includes whitespace. The pre-scan counts each JSON value, including the root, containers and inline GeoJSON, before constructing the JSON tree. Each object member contributes its value even if another member repeats its key. The layer check runs on the decoded root array before validation. To use the same limits with the linter or editor, call `limits.parse_json(text)` and pass the resulting value to the appropriate API. This step checks JSON and limits only.

These limits do not bound total CPU time, memory, the number of times a program runs or the size of runtime data. Apply separate limits to each update, feature batch and external resource. Keep authorization independent of style filters.

## Validate a style document

Choose how to handle invalid input before you evaluate a style. A filter
that fails to compile leaves a layer unfiltered in a lenient preview.
A failed property expression falls back to its default.

| Goal | API for parsed JSON | What you get |
| --- | --- | --- |
| Load a style once | `Style::parse(input)` | A style if there are no errors. Warnings are accepted. |
| Report diagnostics only | `style::validate(&input)` or [`style::lint(&input)`](style-tools.md#validation-and-linting) | Findings for the original document. Lint adds warnings such as unused sources and empty zoom intervals. |
| Preview a revision and inspect findings | [`StyleCompiler::compile`](#compile-successive-revisions) | A `Compilation` with both the fallback style and all diagnostics. |
| Skip document checks | `Style::parse_lenient(input)` | A style with fallbacks. Use [layer diagnostics](#diagnose-layer-expressions) to see which expressions failed. |

Call `Style::parse(&input)` (or `Style::parse_lenient(&input)`) to keep the
JSON for later edits. Passing an owned value moves `sources` and `metadata`
into the style, avoiding a copy of large inline GeoJSON. Moved collections
keep their spare capacity.

Replacing the [road style's](examples/roads.json) width expression with a
legacy function produces a warning. Removing one operand from the filter
adds an error. The example keeps the last accepted style while inspecting
the broken revision.

```rust
use ml_style_vm::style::{Severity, StyleCompiler};
use serde_json::{Value, json};

let text = std::fs::read_to_string("docs/examples/roads.json").unwrap();
let mut input: Value = serde_json::from_str(&text).unwrap();
let mut compiler = StyleCompiler::new();

input["layers"][0]["paint"]["line-width"] = json!({"stops": [[0, 1], [10, 5]]});
let first = compiler.compile(&input);
assert!(first.diagnostics().iter().any(|d| d.severity == Severity::Warning));
let active = first.into_result().unwrap();

input["layers"][0]["filter"] = json!(["==", ["get", "class"]]);
let candidate = compiler.compile(&input);
assert!(candidate.style().layers()[0].filter().is_none());
let findings = candidate.into_result().unwrap_err();
assert!(findings.iter().any(|d| d.severity == Severity::Error && d.path == "layers[0].filter"));
assert!(findings.iter().any(|d| d.severity == Severity::Warning));
assert!(active.layers()[0].filter().is_some());
```

Use `severity` to decide whether to accept the revision and `code` to
categorize a finding. A path such as `layers[3].paint["line-width"][2]`
points into the original JSON even if an earlier layer was skipped.
The [CLI reports the same filter error](style-tools.md#check-the-exit-status).

### What validation covers

- Document checks include required structure, duplicate IDs, layer
  references, source compatibility and zoom bounds. Hosts validate
  `Source::Unsupported` sources and their compatibility with layers.
- Property checks cover literal types and ranges, legacy function stops,
  expression compilation and output types. Paint transitions must be
  supported by the layer type and have nonnegative `duration` and `delay`.
  Legacy layer functions and unmet property requirements produce warnings.
  The validator uses known defaults and skips conditions that depend on
  runtime values.
- [GeoJSON filters](compatibility.md#geojson-source-filters) use expression
  syntax such as `["==", ["get", "class"], "road"]`. Diagnostics include the
  source ID and expression path. The compiler checks `clusterProperties` only
  when clustering is enabled. Both the reducer at index `[0]` and the mapper
  at `[1]` must be independent of `zoom` and `feature-state`. Lenient loading
  skips invalid filters and keeps successfully compiled cluster properties.

These checks cover a subset of v8. They do not fetch resources, verify
external source layers, validate every root option or guarantee that
[runtime results](#error-handling) stay in range.

## Diagnose layer expressions

Use `CompiledLayers::compile` to inspect the layers a preview can use.
It returns the layers and `Compilation` diagnostics for skipped layers
without a type, failed filters and invalid property expressions or values.
The paths and messages match the layer compilation findings from
`style::validate`.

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

The compiler reports unknown properties when it has a property table for
that layer type. If the table is missing, it skips the properties without
reporting each one. Use [document validation](#validate-a-style-document)
to check sources, resource URLs, layer IDs and [explicit null paint
values](compatibility.md#document-validation).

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
`EvalContext::at_zoom(z).with_feature_and_state(&feature, &state)`.
In a loop, call `ctx.set_feature_and_state(&feature, &state)` for each pair.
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

Expression and property scans share compiled code and keep dictionary
mappings local to each worker. They read the current context on each call,
so you can reuse them across tiles and zooms. A [plan's scan](#configure-a-layer-scan)
binds its environment at creation.

## Inspect evaluation inputs

Use `PropertyValue::from` to wrap a `Value` or `Expression`. Passing an
`Arc<Expression>` shares the compiled program. The accessors `as_literal()`
and `as_expression()` borrow the underlying value when available. Both can
return `None` for a legacy function. Use `evaluate()` for all three forms.
Use `is_constant()` to check zoom and feature dependence even when the
property is an expression. Use `PropertyMap::declared` to distinguish
[omitted properties from explicit nulls](compatibility.md#document-validation).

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

## Prepare a tile

Start with the [source metadata](#read-source-metadata). Before decoding,
[identify the required properties](#find-the-feature-properties-a-style-reads)
and [check which filters can match](#check-when-a-filter-can-match).
The host decodes the tile and supplies [attributes](#read-vector-tile-attributes)
and, for spatial predicates, [coordinates](#supply-tile-coordinates).

### Read source metadata

Use `Source::parse(id, input)` to validate an owned declaration and compile GeoJSON expressions in one pass. The source ID appears in diagnostics. Warnings alone are accepted. Valid video and custom declarations produce `Source::Unsupported`. The caller validates feature geometry and loads remote resources. Use `Source::from_json(input)` when you already trust the declaration and do not need diagnostics.

When a style supplies both a TileJSON URL and tile templates, fetch the URL
and apply the templates as overrides. See [source URLs](compatibility.md#source-urls).

For a vector source, `TiledSource::promote_id` preserves either a shared property name or a map of names by source layer. Use the vector tile layer name for the lookup. The caller supplies the resulting feature ID to the evaluator. Retain the original ID when the source layer has no override.

```rust
use ml_style_vm::source::Source;
use serde_json::json;

let source = Source::parse("transport", json!({
    "type": "vector", "url": "tiles.json",
    "promoteId": {"roads": "road_id"}
})).unwrap();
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

Compare the original source declarations in the host when deciding which resources to refresh. Track changes to GeoJSON `data` separately from changes to source options. Parsed sources do not retain every declaration field.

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

Before dropping attributes, [validate the style](#validate-a-style-document)
and include every display zoom that can reuse the tile. The layer queries
above leave `promoteId` to the caller. To include it automatically and
account for a separate filter zoom, use
[source requirements](style-tools.md#choose-which-tile-inputs-to-keep).
Keep inputs to GeoJSON filters, clustering and application code separately.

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

### Read vector tile attributes

A Mapbox Vector Tile (MVT) layer has a shared key dictionary, a value
dictionary and a sequence of key and value indices for each feature.
Pass the decoded dictionaries and the concatenated indices to
`TagTable::from_tags`. Use `TagTable::new` if you already have a
`Vec<Value>`. The evaluator accepts both tagged features and
[features built from objects](#evaluate-five-roads).

Here are roads A and B from the [example](examples/roads.json). Each row
has two attributes, so its range spans **four indices** in the flat array.
The pair `(1, 2)` on road A selects key 1 (`width`) and value 2 (`12`).

```rust
use ml_style_vm::{Environment, Feature, Properties, TagTable, TagValue};
use ml_style_vm::{plan::LayerPlan, style::{Paint, Style}};
use std::sync::Arc;

let table = Arc::new(TagTable::from_tags(
    vec!["class".into(), "width".into()],
    vec![
        TagValue::String("primary".into()), TagValue::String("path".into()),
        TagValue::Number(12.), TagValue::Number(2.),
    ],
    vec![
        0, 0, 1, 2,  // A: class = primary, width = 12
        0, 1, 1, 3,  // B: class = path, width = 2
    ],
));
let features = [0..4, 4..8].map(|range| {
    Feature::new(Properties::tags(table.clone(), range))
});
assert_eq!(features[0].properties.get("width").unwrap().as_f64(), Some(12.));
assert_eq!(features[1].properties.get("class").unwrap().as_str(), Some("path"));

let text = std::fs::read_to_string("docs/examples/roads.json").unwrap();
let style = Style::parse_str(&text).unwrap();
let plan = LayerPlan::new(style.layers(), [Paint::LineWidth]).unwrap();
let mut scan = plan.scan(&Environment::at_zoom(12.));
let mut widths = Vec::new();
scan.evaluate_many(&features, |i, _, row| widths.push((i, row[0].as_f64().unwrap()))).unwrap();
assert_eq!(widths, [(0, 6.)]);
```

`Properties::get` returns a borrowed `PropertyRef` for the last valid pair
with that key. A missing key returns `None` and an explicit null returns
`Some(PropertyRef::Null)`. See [how filters treat missing values](compatibility.md#missing-values-and-explicit-nulls).
Call `to_value()` to keep a result. It shares strings from an object or tile
dictionary and copies text borrowed with `PropertyRef::from(text)`.

For raw access, `TagRange::new(table.clone(), start..end).pairs()` preserves
repeated keys and unchecked dictionary indices. Resolve each pair with
`table.key(k)` and `table.value(v)`. The `keys()` and `values()` iterators
follow dictionary order.

Reuse scans to avoid binding the same dictionary repeatedly. When several
programs read a small subset of a wide dictionary, call
`table.with_key_index()` before sharing the table in an `Arc`. The optional
index includes all positions of duplicate names. Each program keeps its
own slots and cached values. The current implementation indexes 64–1,024
keys and uses the index for requests of at most one eighth of the dictionary.
It costs 4–6 bytes per indexed key. See the [binding measurements](measurements/zoom-bind/README.md#dictionary-index).

### Supply tile coordinates

Keep the feature's geometry type on `Feature`. Only `within` and `distance` need a spatial host. The host pairs a caller-defined row index with the coordinates used for rendering. It can borrow tile data, project coordinates on demand or reuse prepared results. Use the original row index after filtering or sorting, even when several rows have the same feature ID or dictionary tags.

The bundled helpers accept paths in canonical tile coordinates at extent 8192. For another extent, scale by `8192.0 / extent` before calling them. Follow the renderer's rounding, clipping and winding rules. See [GeoJSON preprocessing](compatibility.md#geojson-geometry).

```rust
use ml_style_vm::{CanonicalTileId, EvalContext, Feature, GeometryType, compile_expression};
use ml_style_vm::spatial::{DistanceTarget, SpatialRow, SpatialError, SpatialEvaluator, WithinTarget};
use serde_json::json;

struct Points<'a> {
    tile: CanonicalTileId,
    positions: &'a [[f64; 2]],
}

impl SpatialEvaluator for Points<'_> {
    fn within(&self, i: usize, target: &WithinTarget) -> Result<bool, SpatialError> {
        let Some(&p) = self.positions.get(i) else { return Ok(false) };
        Ok(target.test(Some(GeometryType::Point), self.tile, || [[p].into_iter()].into_iter()))
    }
    fn distance(&self, i: usize, target: &DistanceTarget) -> Result<f64, SpatialError> {
        let Some(&p) = self.positions.get(i) else { return Ok(f64::NAN) };
        target.measure(Some(GeometryType::Point), self.tile, [[p].into_iter()].into_iter())
    }
}

let host = Points { tile: CanonicalTileId { z: 0, x: 0, y: 0 }, positions: &[[4096., 4096.]] };
let feature = Feature::default().with_geometry_type(GeometryType::Point);
let row = SpatialRow::new(0, &host);
let distance = compile_expression(
    &json!(["distance", {"type": "Point", "coordinates": [0, 0]}]),
    &json!({"type": "number"}),
    None,
).unwrap();
assert_eq!(distance.try_evaluate_spatial(&EvalContext::new(&feature), &row).unwrap().as_f64(), Some(0.));
```

For a single row, filter, property and layer scans all take `evaluate_spatial(feature, state, &row, …)`. The filter output buffer or layer visitor comes last. Pass `Some(&state)` when the plan reads feature state, including an empty object for a feature with no entries. Omitting required state returns `ScanError::FeatureStateRequired`. Context-based calls take `&ctx, &row` and read the state from the context. For a state-dependent `FilterPlan`, use `ctx.with_feature_and_state(&feature, &state)` before calling `plan.evaluate_spatial(&ctx, &row, &mut results)?`.

Ordinary filter, property and layer scan methods and direct filter plan calls report a missing spatial host with `ScanError::MissingEvaluator` before writing output or visiting a feature. Batch methods check for feature state first, so a plan that needs both inputs reports `ScanError::FeatureStateRequired`. This includes empty batches and branches that may be skipped. With a provider, target preparation failures surface only if evaluation reaches that target. Host caches can inspect polygon rings without copying via `WithinTarget::polygons()` and `GeometryRef::Polygon(p)` followed by `p.rings()`.

A reached spatial operator without a host returns a runtime error in `try_evaluate`. Ordinary `evaluate` can hide this error by applying the property default. Missing coordinates for an individual row are different. Return `Ok(false)` for containment and `Ok(f64::NAN)` for distance. Report preparation failures only for targets the expression actually visits.

Use `LayerScan::evaluate_many_spatial(&host, &[(index, &feature)], visit)` for a batch. The visitor receives the original index. Use `LayerScan::evaluate_spatial` for stateful paint. A scan never retains the host. Its answers must be stable for each row and target during the call.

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
    scan.evaluate(feature, &mut results).unwrap();
    assert_eq!(results.iter().filter(|&&hit| hit).count(), 1);
}

// Or evaluate all features with the same context, one row per feature.
let mut rows = vec![false; features.len() * filters.len()];
scan.evaluate_many(&features, &mut rows).unwrap();
assert_eq!(rows, [false, true, true, false]);
```

If you maintain your own feature index or cache, use the analysis method that matches the decision you need to make.

- **Can I skip this feature?** `filter_equality()` identifies a required comparison. Treat a missing property as null and use `Value::strict_eq`. Signed zeros compare equal and NaN never matches. If the comparison succeeds, check the full filter unless `exact` is true.
- **Can I reuse a previous result?** `filter_inputs()` lists the properties and any geometry type needed for the same filter at fixed globals and filter zoom. Preserve the original inputs. For example, `has` can distinguish a missing property from null, and dividing by positive and negative zero can produce opposite infinities.

If either method returns `None`, evaluate the filter normally for that decision.

For a hash index, convert each required literal with `PropertyRef::from(equality.value).equality_key()`. Fall back to evaluation for literals without a key. Look up features with `properties.get(equality.key).unwrap_or(PropertyRef::Null).equality_key()`. Only compare keys when both are present. Keep the original property values for result caches.

For MVT input, `Expression::scan()`, `PropertyValue::scan()`, and `FilterPlan::scan(&env)` keep dictionary mappings local to the caller. Create one scan per worker and reuse it across features. A change of dictionary rebuilds the mapping. For a single evaluation, call `evaluate` directly. `FilterPlan::evaluate_many` already uses local mappings.

Read matches from the output buffer. The plan skips impossible filters and can select candidates by property value. `evaluate_many` can reuse earlier rows in the same call when MVT features share a dictionary and have identical filter inputs.

For chunked input, reuse a `FilterScan` and call `scan.evaluate_many` with
a buffer of `chunk.len() * plan.filter_count()` booleans. Dictionary bindings
can be reused across chunks. Each call fills its own rows independently.

Check `plan.dependencies().contains(Dependencies::FEATURE_STATE)` before choosing a batch method. If any filter reads feature state, both `FilterPlan::evaluate_many` and `FilterScan::evaluate_many` return `ScanError::FeatureStateRequired` without writing a row, even for an empty batch. State in the context belongs to one feature and cannot be applied across the batch. Use `scan.evaluate_with_state(feature, state, &mut results)` per feature, or `scan.evaluate_spatial(feature, Some(state), &row, &mut results)` when geometry is also required. For non-spatial single rows, `scan.evaluate(feature, &mut results)` still evaluates with no state.

The batch method evaluates rows individually for object properties, dynamic keys and filters that need feature IDs. It also stops indexing when the first rows have little reuse.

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
use ml_style_vm::{Feature, Properties, Value, style::{Style, Paint}};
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
let row = scan.evaluate(&feature).unwrap();
assert_eq!(row[0].as_f64(), Some(6.));
assert_eq!(row[1].as_f64(), Some(0.8));
```

Output order follows the request, including duplicate keys. Consume the returned
slice before the next call. Keep one scan per worker. It shares identical scalar
program results within a row and caches zoom-only results at the prepared zoom.
For MVT features it can reuse single-attribute results and entire rows when
the same combination of attributes recurs. Each scan keeps a bounded cache
and clears it when the tag dictionary changes. Expressions that read
feature state, geometry, image availability or script support prevent whole-row reuse.
Create a new scan for a different
zoom, global state or host callbacks. Use `scan.evaluate_with_state(&feature, &state).unwrap()`
for per-feature state or `scan.evaluate_spatial(&feature, state, &row)` for spatial expressions. Set sample
inputs such as `scan.line_progress` or `scan.distance_from_camera` before evaluating.

### Reuse a classification across palette edits

For a `match`, numeric `step`, `case`, `let`, or nested combination of these rules whose selectors and conditions depend only on feature properties, feature ID, or geometry type and whose leaf colors are literal or depend only on `global-state`, `PropertyValue::color_classification()` can separate the branch indices from the colors. Keep the indices with the features. After an edit, use `same_classes` to check whether the new palette can use those indices. Reclassify rows whose input changed. A changed threshold, label mapping, predicate, nesting, or input requires fresh indices for all rows. When a rule can fall back to the property default (such as invalid `step` inputs or runtime errors in `case` tests), the last palette entry holds that default color; a property with a null fallback such as `fill-outline-color` returns no classifier for fallible rules. Use ordinary evaluation in that case. Two branches can have equal colors today and different colors tomorrow. The classifier shares the compiled expression and any bound state. After comparing the two classifications, keep the current one and release the previous one unless you need it for history.

For a theme switch, call `prop.color_classification_with_state(&overrides)` with the same `GlobalState` as the scan. Missing or null overrides use the style defaults. A snapshot bound at compilation takes precedence. Use `prop.color_classification()` when there are no runtime overrides. Resolve the palette again after a theme change and check `same_classes` before using the new colors with retained indices. The [theme example](../examples/theme.rs) compares both paths on one million features.

Use ordinary evaluation when extraction returns `None`, including for `interpolate`. Opacity is an independent property. A new opacity can require recompositing previously evaluated colors even if their classification stays the same. See the [recoloring example](../examples/recolor.rs) for a complete edit and a comparison with ordinary evaluation.

### Write numeric and color columns

Use `plan::PaintScan` when consuming a selection as contiguous columns. Supply one column per property in plan order and one row per selected feature. Choose one endpoint for the current zoom or two for the current zoom and the next zoom. Preserve `f64` if later calculations need it. Colors are premultiplied sRGB and alpha. The caller owns the columns, including across subsequent writes.

```rust
use ml_style_vm::{Environment, Feature, Value, plan::{PaintColumn, PaintScan}, style::{LayerEditor, Paint}};
use serde_json::json;

let mut editor = LayerEditor::new(&json!({"version":8,"layers":[
    {"id":"plots","type":"fill","source":"s","paint":{
        "fill-color":["match",["id"],1,"red","blue"],"fill-opacity":0.5
    }}
]})).unwrap();
let layer = &editor.layers()[0];
let features = [Feature::default().with_id(Value::Number(1.))];
let classes = layer.paint(Paint::FillColor).color_classification().unwrap();
let index = classes.classify(&features[0]);
let plan = layer.property_plan([Paint::FillOpacity, Paint::FillColor]);
let env = Environment::at_zoom(10.);
let mut opacity = [[0f64; 1]];
let mut color = [[[0.; 4]; 1]];
PaintScan::<1>::new(&plan, &env).unwrap().write(
    features.iter().map(|f| (f, None)),
    &mut [PaintColumn::Number(&mut opacity), PaintColumn::Color(&mut color)],
).unwrap();
assert_eq!(opacity[0][0], 0.5);
assert_eq!(color[0][0], classes.palette()[index].premultiplied_rgba());

editor.set_paint_property("plots", Paint::FillColor, json!(["match",["id"],1,"lime","blue"])).unwrap();
let next = editor.layers()[0].paint(Paint::FillColor).color_classification().unwrap();
assert!(classes.same_classes(&next));
assert_eq!(next.palette()[index].premultiplied_rgba(), [0., 1., 0., 1.]);
```

Pass each feature with its state or `None`. For spatial expressions, use `write_spatial` and include a `SpatialRow` with each input. A shape mismatch or missing evaluator fails before writing. Discard partially written columns after a type mismatch, for example when a property returns null.

## Evaluate a group of layers

Select the layers for one feature stream before building a `LayerPlan`.
The caller chooses which layers are visible. The plan runs their filters
and evaluates the requested properties on matches.

1. Match the source ID and, for vector tiles, the source-layer name.
2. Exclude layers where `layer.is_hidden(&env.context())` is true. This
   checks `minzoom <= display zoom < maxzoom` and evaluates `visibility`
   with the current global state.
3. Keep layers in drawing order and group them by the outputs you need.
   For example, request `Paint::LineWidth` only from line layers.

The base line below becomes visible at display zoom 12.5. Its filter
requires a zoom below 12.25, so it passes at tile zoom 12. Its width
still interpolates at 12.5. The inner line requires a `name` attribute
that neither feature has.

```rust
use ml_style_vm::{Environment, Feature, plan::LayerPlan, style::{LayerType, Paint, Style}};
use serde_json::json;

let style = Style::parse(json!({
    "version": 8,
    "sources": {"map": {"type": "vector", "url": "local://tilejson"}},
    "layers": [
        {"id": "paper", "type": "background"},
        {"id": "base", "type": "line", "source": "map", "source-layer": "road",
         "minzoom": 12.5, "filter": ["<", ["zoom"], 12.25],
         "paint": {"line-width": ["interpolate", ["linear"], ["zoom"], 12, 4, 13, 8]}},
        {"id": "inner", "type": "line", "source": "map", "source-layer": "road",
         "filter": ["has", "name"], "paint": {"line-width": 3}},
        {"id": "detail", "type": "line", "source": "map", "source-layer": "road",
         "minzoom": 13}
    ]
})).unwrap();

let env = Environment::at_zoom(12.5).with_filter_zoom(12.);
let ctx = env.context();
let roads: Vec<_> = style.layers().iter().filter(|layer| {
    layer.source() == Some("map") && layer.source_layer() == Some("road")
        && layer.layer_type() == &LayerType::Line && !layer.is_hidden(&ctx)
}).collect();
assert_eq!(roads.iter().map(|l| l.id()).collect::<Vec<_>>(), ["base", "inner"]);

let plan = LayerPlan::new(roads.iter().copied(), [Paint::LineWidth]).unwrap();
let mut scan = plan.scan(&env);
let features = [Feature::default(), Feature::default()];
let mut hits = Vec::new();
scan.evaluate_many(&features, |feature, layer, row| {
    hits.push((feature, roads[layer].id(), row[0].as_f64().unwrap()));
}).unwrap();
assert_eq!(hits, [(0, "base", 6.0), (1, "base", 6.0)]);
```

The callback's layer index refers to `roads`. Index 0 means `base` even
though the first layer in the document is `paper`. Features arrive in
slice order, then matching layers in plan order. Keep the matching IDs or
drawing commands alongside the plan, which can outlive the original layers.
Copy any values you need after the callback returns. The values precede
any renderer-specific substitution of placeholders in text and icon names.

Use `LayerPlan::filters_only(roads.iter().copied())` to visit the same
matches with empty value slices. The plan shares repeated filters except
those that can invoke host callbacks.

### Retain matches by layer

Use filter groups to revisit each layer's matches in feature order.
`CompiledLayers::filter_groups()` returns one optional handle per layer.
Each group selects its visible layers for the supplied environment.

This example adds a paths layer to the [road style](examples/roads.json).
The two layers share one group. Evaluate it once and look up each layer's
feature indices after the call.

```rust
use ml_style_vm::{Environment, Feature, GeometryType, Object, Value, style::Style};
use serde_json::json;

let text = std::fs::read_to_string("docs/examples/roads.json").unwrap();
let mut input: serde_json::Value = serde_json::from_str(&text).unwrap();
input["layers"].as_array_mut().unwrap().push(json!({
    "id": "paths", "type": "line", "source": "map", "source-layer": "road",
    "filter": ["==", ["get", "class"], "path"]
}));
let layers = Style::parse(input).unwrap().into_parts().layers;
let groups = layers.filter_groups();
let roads = groups[0].as_ref().unwrap();
let paths = groups[1].as_ref().unwrap();
assert_eq!(roads.index(), paths.index());

let features = ["primary", "path", "minor"].map(|class| {
    Feature::from_properties(Object::from_iter([("class".into(), Value::from(class))]))
});
let env = Environment::at_zoom(12.);
let hits = roads.evaluate_many(&env, &features, |f| (&f.properties, GeometryType::LineString));
assert_eq!(hits.features_for(roads), [0, 2]);
assert_eq!(hits.features_for(paths), [1]);
assert_eq!(hits.union(), [0, 1, 2]);
```

Create handles once before transferring the layers to a renderer. For each
tile, evaluate one handle per distinct `group.index()` using only features
of that source and source layer. The input slice can contain your own records.
The accessor can run more than once per record. The result owns its lists.
Use `features_for` with a handle from the same group and compilation. Reuse the handles across zoom changes. Hidden layers have empty results.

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

A renderer can use three different inputs for the same tile. Keep them
separate when [choosing tile attributes](style-tools.md#account-for-overzoom)
and when evaluating the features.

| Input | How to supply it | What uses it |
| --- | --- | --- |
| Display zoom | `Environment::at_zoom(12.5)` | `Layer::is_hidden` and paint or layout expressions |
| Filter zoom | `.with_filter_zoom(12.)` on the environment | Filters in `FilterPlan`, `LayerPlan` and `FilterGroup`. Defaults to display zoom. |
| Canonical tile ID | Keep it with the [spatial host](#supply-tile-coordinates). | The bundled containment and distance helpers use it to project coordinates. |

The [Style Spec](https://maplibre.org/maplibre-style-spec/layers/#filter)
uses integer zooms for layer filters. For GL JS vector tiles use the tile's
`overscaledZ`. The display zoom alone cannot determine it. A filter evaluated
directly as an `Expression` uses the context zoom, even if the environment
has a separate filter zoom. To compare it with a plan, set the context
zoom to the plan's filter zoom first.

A scan takes a snapshot of the environment. Create a new scan when display
zoom, filter zoom, global state or image resources change. Image lookup and
script support callbacks still run in evaluation order. For a
[feature-state change](#select-updates-by-feature-state-key), pass the new
state to the existing scan.

### Diagnose a plan or scan error

A `LayerPlanError` identifies the first unsupported request by layer index,
layer ID and property. A `ScanError` occurs before any rows reach the
callback. After correcting the inputs, you can retry the whole batch.

| Error | How to handle it |
| --- | --- |
| `LayerPlanErrorKind::Unavailable` | Check that every selected layer supports every output. Split line and fill layers before requesting line widths. |
| `LayerPlanErrorKind::SampleInput` | Evaluate the property separately with an `EvalContext` or [property scan](#evaluate-selected-properties) supplying inputs such as `line_progress`. |
| `ScanError::FeatureStateRequired` | Supply [each feature’s state](#select-updates-by-feature-state-key) to `evaluate_with_state` or `evaluate_spatial`, using an empty object for a missing entry. |
| `ScanError::MissingEvaluator` | Supply a [spatial host](#supply-tile-coordinates) with the single-row or batch spatial method. |

### Reuse a layer scan across tiles

At scan creation the plan selects a filter program using the
[same zoom intervals as `FilterPlan`](#evaluate-multiple-filters-at-a-known-zoom).
Direct zoom steps determine the intervals. Other zoom reads use the scan's
filter zoom at runtime. Cycling through five distinct intervals can evict
programs from the four-entry cache. Existing scans remain valid.

On native targets with `std`, workers can wait briefly for a cache lookup.
Compilation happens outside the lock, so concurrent first scans can build
the same program. WebAssembly and `no_std` builds use nonblocking lookups.

For filter-only plans and selected line paint properties,
`LayerScan::evaluate_many` can reuse matches and values across tile
dictionaries when relevant attributes and geometry type agree. The default
budget is 256 KiB per scan, allocated on demand. It covers retained keys,
results and the lookup table. Temporary buffers and allocator overhead
are extra.

Use `plan.scan(&env).with_cache_budget(512 * 1024)` for a larger budget.
`.with_cache_budget(0)` disables cross-tile reuse and keeps reuse within
one batch. If a filter or selected property can invoke a host callback,
the scan preserves single-feature evaluation order. Other plans can
still batch features when the callback is present.

## Choose an update path

| What changed? | What to do |
| --- | --- |
| Display zoom or filter zoom | [Select visible layers](#evaluate-a-group-of-layers) for the display zoom. Reuse a compatible plan and [bind a fresh scan](#configure-a-layer-scan). |
| Global state overrides | [Check which keys changed](#select-updates-by-global-state-key). Recheck visibility when needed and create new scans for the affected plans. |
| One feature's state | [Find its affected paint properties](#select-updates-by-feature-state-key) and pass the new state to the existing scan. |
| Paint, layout, filters or zoom bounds on the same layers | [Apply a batch with `LayerEditor`](#apply-a-batch-of-layer-edits). A rejected batch leaves the editor unchanged. |
| Layer IDs, types, order or membership, sources or declared state defaults | Edit your JSON and [compile the next revision](#compile-successive-revisions) with a retained `StyleCompiler`. Keep the active style until you accept the new one. |

### Select updates by global state key

A style declares defaults in `state`. At evaluation time a non-null
override takes precedence. An absent or null override restores the
declared default. A key with neither value reads as null.

Call `Layer::global_state_keys()` once per layer revision. Compare
`GlobalState::changed_keys(previous, next)` with each of the four sets
below. A key can belong to several sets.

| Set | What to reconsider |
| --- | --- |
| `visibility` | Which layers belong in the plan. Call `layer.is_hidden(&env.context())` again. |
| `filter` | Which features match. Refresh any retained matches. |
| `layout` | Layout values other than visibility, including labels. |
| `paint` | Paint values for matching features. |

Skip layers with empty key sets. For an incomplete layer the method
returns `None`, so keep it eligible for a full update. For individual
expressions and properties, use `Expression::global_state_keys()` or
`PropertyValue::global_state_keys()`. These include all branches and
bindings, even keys fixed at compile time.

Here the width override changes only paint. The old scan still returns
the default width of 3. A new scan on the same plan returns 6. Hiding
the layer changes the selection itself.

```rust
use ml_style_vm::{Environment, GlobalState, style::{Paint, Style}};
use serde_json::json;

let style = Style::parse(json!({
    "version": 8,
    "state": {"show": {"default": "visible"}, "width": {"default": 3}},
    "sources": {"map": {"type": "vector", "url": "local://tilejson"}},
    "layers": [{
        "id": "roads", "type": "line", "source": "map", "source-layer": "road",
        "layout": {"visibility": ["global-state", "show"]},
        "paint": {"line-width": ["number", ["global-state", "width"]]}
    }]
})).unwrap();
let layer = &style.layers()[0];
let keys = layer.global_state_keys().unwrap();
assert!(keys.visibility.contains("show"));
assert!(!keys.layout.contains("show"));

let env = Environment::at_zoom(12.);
let plan = layer.property_plan([Paint::LineWidth]);
let mut original = plan.scan(&env);
let overrides = GlobalState::default().with_value("width", 6.);
let changed: Vec<_> = GlobalState::changed_keys(None, Some(&overrides)).collect();
assert_eq!(changed, ["width"]);
assert!(keys.paint.contains(changed[0]));

let wider = env.clone().with_global_state(overrides.clone());
assert_eq!(original.evaluate(None).unwrap()[0].as_f64(), Some(3.));
assert_eq!(plan.scan(&wider).evaluate(None).unwrap()[0].as_f64(), Some(6.));

let reset = env.clone().with_global_state(overrides.clone().without_key("width"));
assert_eq!(plan.scan(&reset).evaluate(None).unwrap()[0].as_f64(), Some(3.));
let hidden = env.with_global_state(overrides.with_value("show", "none"));
assert!(!layer.is_hidden(&wider.context()));
assert!(layer.is_hidden(&hidden.context()));
```

Use `GlobalState::from_declarations(&input["state"])` for style defaults
and `GlobalState::from_values(&values)` for a flat map of overrides.
The latter preserves object values, including a field named `default`.
`GlobalState::from_object` accepts an existing `Object` or `Arc<Object>`.
Clone a snapshot before `with_value` or `without_key` to compare it with
the result. A null override and a missing override compare alike.

Individual expression and property scans read the current `EvalContext`
on each call. Use `ctx.set_global_state(None)` to clear overrides while
preserving zoom, feature and feature state. For standalone compilers,
pass `None` to read the context at evaluation time or `Some(&state)` to
bind a snapshot at compile time.

### Select updates by feature state key

For a hover change, look up the affected feature in every tile where it
appears. The renderer owns this mapping, including any
[ID override](#read-source-metadata). Use `Layer::feature_state_keys()`
to select layers and `PropertyValue::feature_state_keys()` to narrow the
change to individual paint properties. A computed key or an uncompiled
layer declaration yields `PropertyKeys::All`, which contains every key.

This variation of the [road style](examples/roads.json) highlights a road
by raising its opacity from 0.5 to 1. Only the opacity plan needs state.
The next call without state returns to 0.5.

```rust
use ml_style_vm::{Environment, Feature, Object, Value, analysis::Dependencies};
use ml_style_vm::plan::{LayerPlan, ScanError};
use ml_style_vm::style::{Paint, Style};
use serde_json::json;

let text = std::fs::read_to_string("docs/examples/roads.json").unwrap();
let mut input: serde_json::Value = serde_json::from_str(&text).unwrap();
input["layers"][0]["paint"]["line-opacity"] =
    json!(["case", ["boolean", ["feature-state", "hover"], false], 1, 0.5]);
let style = Style::parse(input).unwrap();
let layer = &style.layers()[0];
assert!(layer.feature_state_keys().contains("hover"));
assert!(!layer.paint(Paint::LineWidth).feature_state_keys().contains("hover"));

let widths = LayerPlan::new([layer], [Paint::LineWidth]).unwrap();
let opacity = LayerPlan::new([layer], [Paint::LineOpacity]).unwrap();
assert!(!widths.dependencies().contains(Dependencies::FEATURE_STATE));
assert!(opacity.dependencies().contains(Dependencies::FEATURE_STATE));

let road = Feature::from_properties(Object::from_iter([("class".into(), Value::from("primary"))]));
let hover = Object::from_iter([("hover".into(), Value::Bool(true))]);
let mut scan = opacity.scan(&Environment::at_zoom(12.));
let batch = scan.evaluate_many(std::slice::from_ref(&road), |_, _, _| unreachable!());
assert_eq!(batch, Err(ScanError::FeatureStateRequired));

let mut values = Vec::new();
let mut record = |_: usize, row: &[Value]| values.push(row[0].as_f64().unwrap());
scan.evaluate(&road, &mut record).unwrap();
scan.evaluate_with_state(&road, &hover, &mut record).unwrap();
scan.evaluate(&road, &mut record).unwrap();
assert_eq!(values, [0.5, 1.0, 0.5]);
```

Check `plan.dependencies()` before choosing the batch path. For a
`LayerPlan`, this covers its filters and selected outputs. For a
`PropertyPlan`, it covers only the selected outputs. If the renderer
already knows which features matched, [evaluate just their paint](#evaluate-selected-properties).
For a standalone expression, inspect `Expression::feature_state_keys()`.

### Apply a batch of layer edits

Use `style::LayerEditor` to add, remove, move or edit layers, change simple
state defaults and register or unregister simple GeoJSON sources. For other
source or root changes, [compile the next revision](#compile-successive-revisions).

`LayerEditor::new` needs a `layers` array, unique string IDs and a type
or valid direct reference for each layer. It uses the same fallbacks as
[`CompiledLayers::compile`](#diagnose-layer-expressions). To check the entire
input, [validate the document](#validate-a-style-document) first.

Source data, including inline GeoJSON, stays with the host.

The editor resolves legacy `ref` inheritance once at initialization. Editing
a parent's filter leaves the child's inherited filter unchanged. To keep them
in sync, edit both in the same batch or recompile the document.

When loading both the document and an editor, use `Style::parse_with_editor(json)` to validate and compile in one pass or `Style::parse_lenient_with_editor(json)` to skip validation. They share the initial compiled programs without compiling expressions twice. If the declarations cannot be edited, the document is still available and the editor is `None`. Later edits affect the editor's revision. Look up a layer with `editor.layer(id)` or `editor.layer_index(id)`.

For one edit, call `add_layer`, `remove_layer`, `move_layer`, `set_paint_property`, `set_layout_property`,
`set_filter` or `set_zoom_range`. The property setters and `LayerEdit` constructors take
a typed key or its JSON name. Pass literals directly and use `json!` for expressions.
Each call returns the same `LayerChanges` as a one-item batch.

The first batch sets the minimum zoom to 8. The next batch tries to raise
it to 12, but the new width expression is invalid. Both the zoom and the
width keep their previous values.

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
assert_eq!(changes.edited(), [0, 1]);
assert_eq!(editor.layers()[0].min_zoom(), 8.);

let rejected = editor.apply_edits([
    LayerEdit::zoom_range("roads", Some(12.), None),
    LayerEdit::paint("roads", Paint::LineWidth, json!(["+", 1, "bad"])),
]);
assert!(rejected.is_err());
assert_eq!(editor.layers()[0].min_zoom(), 8.);
let ctx = ml_style_vm::EvalContext::default();
assert_eq!(editor.layers()[0].paint(Paint::LineWidth).evaluate(&ctx).as_f64(), Some(3.));

editor.set_paint_property("roads", Paint::LineWidth, json!(null))?;
assert!(editor.layers()[0].paint_properties().declared(Paint::LineWidth).is_none());
assert_eq!(editor.layers()[0].paint(Paint::LineWidth).evaluate(&ctx).as_f64(), Some(1.));

let moved = editor.move_layer("labels", Some("roads"))?;
assert!(moved.order_changed());
assert_eq!(moved.previous_index(0), Some(1));
assert_eq!(moved.previous_index(1), Some(0));
assert_eq!(editor.layer_index("labels"), Some(0));
assert!(moved.edited().is_empty());

let defaults = editor.apply_edits([
    LayerEdit::set_state_default("width", 5),
    LayerEdit::paint("roads", Paint::LineWidth, json!(["global-state", "width"])),
])?;
assert_eq!(defaults.changed_defaults(), ["width"]);
assert_eq!(defaults.paint_edited(), [1]);
assert!(defaults.changed_paint_properties(1).eq(["line-width"]));
editor.remove_state_declaration("width")?;
# Ok::<(), ml_style_vm::Errors<ml_style_vm::style::Diagnostic>>(())
```

The editor checks targets and zoom bounds in input order. The last
assignment to each field wins. It validates the final values of touched
filters, layout and paint properties. An unrelated invalid declaration
can keep its fallback while other edits succeed. Inserted layers receive
full declaration checks. A rejected batch leaves the previous revision usable.

Pass [JSON `null`](compatibility.md#document-validation) to clear a filter,
layout or paint declaration. Check floating-point inputs first because
`serde_json` converts non-finite numbers to `null`. Use `None` to clear a
zoom bound. In GL JS `setLayerZoomRange`, `null` keeps the existing bound.

Use `editor.set_state_default(key, value)` for one declaration. A null
value keeps the declaration. Use `remove_state_declaration` to delete it.
The editor binds expressions to the final defaults of the batch. Runtime
overrides stay in the evaluation environment and a null override reveals
the current default. Refresh each root section with
`section.rebind_state_defaults(editor.state_defaults())` if
`changed_defaults()` is nonempty. Keep the old section when this returns `None`. The original parsed document is unchanged.

`LayerChanges` exposes read-only slices. A batch with no net changes returns empty lists. Call `.to_vec()` on a slice if you need an independently mutable copy.

| Method | Which layers it includes |
| --- | --- |
| `edited()` | Layers whose declarations or bindings changed. Each is recompiled once per batch. |
| `affected()` | Edited layers and peers whose layout or zoom group may have changed. A paint-only edit adds no peers on its own. |
| `changed_paint_properties(index)` | Sorted paint names on a surviving layer at its final index. Includes removed properties, explicit `-transition` keys and reads of changed state defaults. |
| `filter_edited()`, `layout_edited()`, `paint_edited()`, `zoom_edited()` | Layers with changes to that part of the final revision. |

These lists use final drawing order. Move a layer before an anchor ID or pass `None` to move it to the top. A move can change group leaders without recompiling any layers. Use `changes.order_changed()` to detect a change to layer identities or their order, including removal of the last layer. For each valid final index `i`, `changes.previous_index(i)` locates the previous resources. A layout group's first index can move even when its contents stay the same. Keep its cache identity separate from that index.

Insert a complete declaration before an existing ID or pass `None` to append it. Stage the source in the host and use `LayerEdit::add_source` to register just its type and line metrics flag. The edit borrows the ID only. It returns `None` for unsupported source types. Publish the staged source after the batch succeeds. The editor checks the final set of sources even when the layer appears first. A source cannot be removed while a layer uses it. For new inherited layers or changes to existing source options use a retained `StyleCompiler`.

```rust
use ml_style_vm::{source::Source, style::{LayerEditor, LayerEdit}};
use serde_json::json;

let mut editor = LayerEditor::new(&json!({"sources": {}, "layers": []}))?;
let source = Source::parse("tool", json!({
    "type": "geojson", "data": {"type": "FeatureCollection", "features": []}
}))?;
let register = LayerEdit::add_source("tool", &source).expect("supported source type");
let dot = json!({"id":"dot", "source":"tool", "type":"circle"});
let mounted = editor.apply_edits([
    LayerEdit::add_layer(dot, None),
    register,
])?;
assert_eq!(mounted.inserted(), [0]);
assert_eq!(mounted.previous_index(0), None);
let unmounted = editor.apply_edits([
    LayerEdit::remove_source("tool"),
    LayerEdit::remove_layer("dot"),
])?;
assert!(unmounted.order_changed());
assert_eq!(unmounted.removed(), [0]);
# Ok::<(), ml_style_vm::Errors<ml_style_vm::style::Diagnostic>>(())
```

`LayerEdit::remove_source` accepts any source type. If an operation must target GeoJSON, check the source type in the host before staging removal.

`removed()` uses previous positions and `inserted()` uses final positions. A removed and re-added name appears in both lists and has no predecessor. The corresponding source lists are `removed_sources()` and `added_sources()`. Release retired resources even when the final layer list is empty.

Include inserted layers and surviving filter peers of removed layers when
refreshing shared batches. Pass the edited indices for which `changes.is_paint_only(i)` is false to
`editor.layers().filter_groups_for_layers(&indices)`. Replace every returned
handle, including peers and entries that are now `None`. A paint-only edit
can keep its filter but still require new feature attributes, coordinates or
mesh data. A new property read may require decoding a tile again if the host
previously discarded that attribute.

### Compile successive revisions

Keep the editable JSON in your application. A `StyleCompiler` borrows each
revision for the call and reuses unchanged layer programs. Even a changed
layer can reuse individual expressions. The compiler checks layer IDs,
exact JSON syntax, inherited declarations and the defaults of referenced
state keys. It rebuilds sharing indices in document order and validates
source references on every revision.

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

`Compilation::style()` borrows the preview even when errors are present.
Use `Compilation::into_parts()` to keep the findings and the style together.
As in the [validation example](#validate-a-style-document), `into_result()`
accepts warnings. If any error occurs, it returns all findings, including
warnings. Earlier styles remain usable.

Compiled styles and layers are read-only. Use `doc.layers()` to borrow layers
in compilation order and `doc.global_state()` to inspect declared defaults.
`Style::into_parts` moves resources such as inline GeoJSON into the caller
and preserves layer order in `CompiledLayers`. Preserve this order in other
collections if you use `layout_group_index()` or `layout_zoom_group_index()`
as indices.

After selecting the new revision's visible layers for the same source, call
`plan.is_compatible_with(layers)` on a `LayerPlan` to reuse it for the same
output keys. The check compares layer IDs in order, filters and selected values.
Editing an unrelated paint property can leave the plan usable. Create a new
scan when the environment changes. For a single load,
`Style::parse(json)` (or `Style::parse(&json)`) avoids retaining the revision cache.

## Error handling

Expression compilation returns `ParseErrors`. Strict document compilation
returns `Errors<Diagnostic>` on failure. Both support indexing, iteration and
conversion to a vector. They implement `std::error::Error`, as do `ParseError`
and `RuntimeError`, so callers can propagate failures with `?`.

In the [road style](examples/roads.json), a primary road needs a numeric
width. With `"wide"` as input, division fails and `evaluate` returns the
default width of 1. A minor road takes the other branch, which returns
1 without reading the width. Use `try_evaluate` to tell the cases apart.

```rust
use ml_style_vm::{EvalContext, Feature, Object, Value, style::{Paint, Style}};

let json = std::fs::read_to_string("docs/examples/roads.json").unwrap();
let style = Style::parse_str(&json).unwrap();
let width = style.layers()[0].paint(Paint::LineWidth);
let road = |class: &str| {
    Feature::from_properties(Object::from_iter([
        ("class".into(), Value::from(class)),
        ("width".into(), Value::from("wide")),
    ]))
};
let primary = road("primary");
let minor = road("minor");
let mut ctx = EvalContext::at_zoom(12.0).with_feature(&primary);
assert_eq!(width.evaluate(&ctx).as_f64(), Some(1.0));
assert!(width.try_evaluate(&ctx).is_err());

ctx.set_feature(&minor);
assert_eq!(width.try_evaluate(&ctx).unwrap().as_f64(), Some(1.0));
```

## Evaluate line properties

For features that have already passed a line layer's filter, use
`layer.try_property_plan([Paint::LineWidth, Paint::LineColor])` to select
the properties to evaluate. Create a scan with `plan.scan(&env)` and read
`scan.evaluate(feature).unwrap()` in the requested order. Consume the returned slice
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
object gives a 300 ms duration and a 0 ms delay. Per-property paint overrides
such as `fill-color-transition` are exposed via `Layer::paint_transition` and
`Layer::paint_transitions`, returning a `PaintTransition` whose omitted fields
resolve against the style's root transition via `PaintTransition::resolve`.
`font_faces()` lists families in document order. A URL string becomes one face
with an empty Unicode range list. Use `Style::into_parts()` to take ownership of
these fields.

## Cache compiled styles and expressions

Enable the experimental `archive` feature to save a compiled style or expression
across runs. Only load archives from trusted sources. Limit the input size
before decoding. Combine
[`archive::format_key()`](../src/archive/mod.rs) with a digest of the input
and compilation options to identify a cache entry. The key includes the
format version, schema, math and locale backends, and crate release. Keep the original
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

A single call to `StyleCompiler::compile` shares repeated filters and
property expressions across layers. Property declarations must also match
because they control type checks, allowed inputs and fallback values.
Compiled layers own their data and can outlive the style. Legacy `ref`
layers inherit fields from their immediate parent and keep their own
paint declarations.

Keep the layers to reuse their programs across features and zoom levels.
Keep the [compiler across revisions](#compile-successive-revisions) to
reuse unchanged programs after an edit. Object properties and
[vector tile attributes](#read-vector-tile-attributes) use the same
evaluator. Unsupported expressions and inputs that fail runtime checks
use the original expression tree.

Legacy filters that order a property against a string literal, such as `[">=", "code", "40201"]`, also compile. Strings compare in UTF-16 code-unit order, as in JavaScript, and values of other types do not match. In expression syntax, such as `["<", ["get", "code"], "b"]`, a value of another type is an error. These comparisons compile only where a `FilterPlan` turns that error into a rejected feature, which currently means zoom-dependent filters at a fixed zoom. Elsewhere they keep the expression tree.

For zoom-dependent color interpolation, the VM can select a branch once when the nonconstant stops use the same `match` input and labels with literal colors. At a fixed zoom, a scan can precompute the interpolated color for each branch.

The VM can also select literal arrays and fixed image names. An explicit `image` checks `Environment::image_lookup` on each evaluation, falling back to `Environment::available_images` when no callback is set. Use `let lookup = |name: &str| sprites.contains_key(name);` and `ctx.with_image_lookup(&lookup)` before calling `property.evaluate(&ctx)` to query a sprite dictionary directly. An implicit conversion from a string leaves the image marked unavailable. Image fallbacks using `coalesce` retain the tree evaluator's handling of unavailable names.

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

## Locale-sensitive numbers

Enable `intl-number` to use the locale in a `number-format` expression. Enable `intl` to include both number formatting and [string comparisons](#locale-sensitive-comparisons). Both features work with `no_std` and an allocator. The default build excludes the [ICU4X data](measurements/intl-number.md).

```json
["number-format", 12345.6, {"locale": "de-DE", "currency": "EUR"}]
```

With `intl-number` this produces `12.345,60 €`. A locale can also come from a property such as `["get", "locale"]`. Omitting the locale, specifying `en-US`, or selecting an unrecognized language uses the built-in US formatter. No system locale is consulted. Non-finite values retain the built-in formatting.

For finite values the feature localizes digits, grouping, decimal separators, currency placement and common unit names. Style precision options override currency defaults. Units preserve the supplied magnitude, so a percent label for 12 represents 12%. Localized units include `meter`, `liter`, `gram`, `kilogram`, `percent` and durations from `nanosecond` through `year`. For other units, including compound units, the VM appends the built-in US unit suffix to the localized number. Currency symbols, spacing and unit names can [differ from JavaScript](issues/intl.md).

With `std`, each thread retains up to two formatters for repeated locale, currency and unit settings. With `no_std`, the VM prepares the formatter on each call. Changing either locale feature invalidates cached archives because constant expressions can contain formatted strings. Rebuild your cache when updating ICU data independently of the VM.

## Compatibility and limits

- The built-in property table covers every layer kind in the [bundled v8 reference](../reference/v8.json), including `fill-extrusion`.
- `Style::parse` rejects validation errors and accepts warnings. `StyleCompiler::compile` returns a document and the findings. `Style::parse_lenient` skips validation. In both fallback modes, an invalid filter can leave a layer unfiltered and an invalid property expression can use its default. Validation covers a subset of v8 and does not fetch resources or inspect tile schemas.
- GeoJSON source filters require expression syntax. For example, use `["==", ["get", "class"], "road"]` instead of the legacy layer filter `["==", "class", "road"]`. A background layer ignores string source references but still checks their types.
- Compiled expressions and filter plans can be shared across threads. Each worker needs its own evaluation context and output buffer. Callers supply feature geometry, tile coordinates and resources when an expression requires them.
- String comparison approximates search collation, with specific rules for German umlauts and Swedish letter order. Results can differ from the full locale data used by `Intl.Collator`.
- For a property that may be absent, use `layer.paint_properties().get(name)`. Calling `layer.paint(name)` with an unknown key panics.
- By default internal hash tables use a fixed seed for reproducibility and do not resist deliberately colliding inputs. The optional `randomized-hash` feature enables `std` and uses a process-wide `RandomState` so that precomputed property keys agree across threads. Hashes and iteration order may change between runs. Randomization depends on the platform. In particular, [Rust does not randomize hashes on wasm32-unknown-unknown](https://doc.rust-lang.org/rustc/platform-support/wasm32-unknown-unknown.html).
- With `std`, expressions such as `sin` and `cos` use Rust's `f64` methods. With `no_std`, they use [`libm`](../src/math.rs). Results can differ in the last bits between builds and from JavaScript's `Math` functions.
- With an empty delimiter, `split` returns one string per Unicode scalar value. For example, `["split", "😀", ""]` yields `["😀"]`. JavaScript splits the same input into two UTF-16 surrogate halves, which Rust strings cannot represent separately.
- Without [`intl-number`](#locale-sensitive-numbers), number formatting uses US grouping and decimal separators for all locales. The `number-format` expression checks three-letter currency codes, simple and compound unit identifiers, and the basic structure of locale tags. It does not canonicalize locales or fully validate Unicode extension contents. Invalid constant options fail compilation. Invalid dynamic options produce evaluation errors.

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
ml-style-vm = { version = "0.2", default-features = false }
serde_json = { version = "1", default-features = false, features = ["alloc"] }
```

The application supplies a global allocator. The target must support pointer-width atomics for `Arc`. The optional `archive` feature also works without `std`. The internal test features require `std`.

Lazy initialization uses spin locks. Avoid calling the evaluator from an interrupt that can preempt initialization.
