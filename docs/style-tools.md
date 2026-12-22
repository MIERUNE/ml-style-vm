# Style tools

The Rust functions `validate`, `lint`, `migrate` and `optimize` take parsed JSON.
To validate and compile a style from JSON text, use
[`Style::parse_str`](usage.md#choose-a-json-entry-point).
The separate `ml-style` CLI reads a file or standard input (`-`) and prints
JSON. All checks run offline.

```sh
cargo install --path cli --locked
ml-style validate style.json
ml-style lint style.json
ml-style inspect style.json
ml-style explain style.json --layer roads
ml-style requirements style.json --zoom 14
ml-style requirements style.json --zoom 16 --filter-zoom 14
ml-style migrate style.json -o modern.json
ml-style optimize style.json --reorder-labels --simplify-cases -o compact.json
ml-style optimize style.json --prune-by-filter -o filtered.json
```

Omit `-o` to print the migrated or optimized style. The CLI refuses to overwrite an existing file. It prints conversion counts, skipped locations and optimization counts to standard error. Validation and linting exit with status 1 if any errors were found. Warnings alone exit with status 0. Invalid arguments, malformed JSON and I/O failures exit with status 2.

## Migrate legacy declarations

`style::migrate` edits a parsed v8 style in place. Run it before optimization and validate the result separately.

```rust
use ml_style_vm::style::migrate;
use serde_json::json;

let mut style = json!({"layers":[{"type":"line","filter":["==","class","road"],
    "paint":{"line-width":{"stops":[[8,1],[14,4]]}}}]});
let report = migrate(&mut style);
assert_eq!((report.converted_functions, report.converted_filters), (1, 1));
assert_eq!(style["layers"][0]["filter"], json!(["==",["get","class"],"road"]));
assert!(report.skipped.is_empty());
```

The converter handles camera and property functions, legacy layer filters and brace placeholders in symbol `text-field` and `icon-image`. A filter group counts once. Placeholders within a camera function count toward that function. Existing expressions, sources, metadata and layer references stay in place.

Check `report.skipped` for `MigrationSkipped` warnings. Composite functions, repeated or unordered numeric stops, ambiguous categories and unsupported conversions retain their original JSON. The CLI prints paths and reasons to stderr and still writes the partially migrated style. Expressions use the evaluator's usual string size limits. Changing filter or layout syntax can change layer grouping.

## Validation and linting

`validate` and `Style::parse` accept the following inputs. Use `lint` to report them as warnings.

| Input | Effect when loading a style |
|---|---|
| A number, boolean or `null` for `promoteId` | The source has no ID override. Values inside a layer-to-property map must still be strings. |
| Source `minzoom` above `maxzoom` | Both bounds are preserved. |
| Layer `minzoom` at or above `maxzoom` | The layer is never visible. Each bound must still be in the range 0 to 24. |
| A vector, raster or raster DEM source with neither `url` nor `tiles`, or with `tiles: []` | The style supplies no tile templates. |
| Missing, undeclared or non-DEM `terrain.source` | The terrain section has no usable DEM reference. A supplied source name must still be a string. |
| A string `source-layer` on a non-vector source | The named layer has no meaning for this source. |
| A raster layer using GeoJSON | The source cannot supply raster tiles. |
| A non-object entry inside `state` | Its default is `null`. Other entries keep their defaults. |

The top-level `state` must be an object. Direct calls to `GlobalState::from_declarations` also require each entry to be an object.

```rust
use ml_style_vm::style::{lint, DiagnosticCode, Severity};
use serde_json::json;

let input = json!({
    "version": 8,
    "sources": {"tiles": {"type": "vector", "url": "tiles.json"}},
    "layers": [{
        "id": "roads", "type": "line", "source": "tiles", "source-layer": "ways",
        "filter": ["all", ["==", "class", "road"], ["!has", "class"]]
    }]
});
let diagnostics = lint(&input);
assert_eq!(diagnostics[0].code, DiagnosticCode::ImpossibleFilter);
assert_eq!(diagnostics[0].severity, Severity::Warning);
assert_eq!(diagnostics[0].path, "layers[0].filter");
```

`style::validate` checks a subset of the v8 document structure, source declarations, duplicate layer IDs, direct references, source compatibility, layer zoom limits and layer compilation. It checks directly assigned numeric values against the bundled ranges and warns about legacy functions and conflicting or missing property declarations. The [bundled reference](../reference/v8.json) supplies the property tables and constraints for all layer types, including `fill-extrusion`. The validator checks camera fields, sprite IDs and URLs, glyph templates, font face declarations, Unicode ranges, transition timing, source options and the shape of the state object. It also checks `light`, `sky`, `terrain` and `projection` declarations. Use `lint` to check terrain source references. Dynamic expressions can make a requirement undecidable. The validator does not check all resource fields, remote TileJSON, GeoJSON contents, actual tile schemas or all possible expression results.

`style::lint` adds unused sources, filters folded to true and filters provably impossible at every zoom. It also warns when a layer expression folds to an unknown enum value, an out-of-range number or a non-finite number. This includes expressions written with `literal`. A layer can filter at a tile zoom below its display range. Warnings describe the input as supplied. Applications can change filters, source usage and global state later.

## Evaluation plans and tile inputs

`Expression::explain()` reports the result type, conservative dependencies, attribute keys, zoom stops and static execution plan. The CLI reports the plan in `execution` as `"constant"` for a literal or folded result, `"compiled"` for a specialized program, or `"interpreted"` for tree evaluation. The plan precedes zoom specialization and batching. A compiled expression can still fall back to the interpreter for individual inputs.

`Style::requirements(12.0..15.0)` groups layers by source ID and optional source-layer name. The upper bound is exclusive. The CLI accepts one exact zoom or, without `--zoom`, considers all zooms. A null range endpoint denotes an unbounded end. The group includes any feature that could pass at least one layer's filter. Finite value sets widen across alternatives. Missing constraints indicate an unrestricted or unknown input. Dynamic property names or incomplete compilation can produce `PropertyKeys::All`, printed as `"*"`. The geometry flag covers spatial evaluation. Renderers may also need geometry for drawing.

Use `doc.requirements_with_filter_zooms(16.0..19.0, 14.0..14.0_f64.next_up())` when a z14 tile is filtered at z14 and reused from display zoom 16 up to but excluding 19. Include every display zoom where the tile can be used. The two ranges are independent. The CLI equivalent for a single display zoom is `--zoom 16 --filter-zoom 14`. The returned `zoom_ranges` refer to filter zooms. The caller chooses the filter zoom because renderers can use different overzoom policies.

Validate before extracting requirements. Both requirements queries include the applicable vector or GeoJSON `promoteId` key, even if no layer reads the key directly. Keep attributes needed by GeoJSON filters, clustering and application code separately. Use `Style::filtered_property_keys` with explicit ranges when filter zoom differs from display zoom. Continue evaluating each layer's filter on candidate features.

## Optional paint rewrites

[`style::optimize`](usage.md#optimize-a-style-document) folds constant
numeric and boolean paint expressions and combines adjacent `match` arms
with identical scalar outputs. Use `style::optimize_with_options` or
`ml-style optimize` to select additional rewrites. The three options below
are off by default. Invalid expressions, filters and layout declarations
stay as written.

| CLI option | Builder on `OptimizationOptions::default()` | Effect |
| --- | --- | --- |
| `--reorder-labels` | `.with_reorder_labels(true)` | Combine nonadjacent `match` arms with identical scalar outputs. |
| `--simplify-cases` | `.with_simplify_cases(true)` | Fold a numeric or boolean `case` when literal conditions select a constant result. |
| `--prune-by-filter` | `.with_prune_by_filter(true)` | Remove unreachable labels from paint `match` expressions using the layer filter. |

### When to prune by filter

Only enable pruning when paint runs exclusively on features that pass the
layer's filter. For example, if the filter accepts only primary roads, the
optimizer can reduce a width chosen by road class to a single value.

```rust
use ml_style_vm::style::{OptimizationOptions, optimize_with_options};
use serde_json::json;

let mut style = json!({"layers": [{
    "id": "main", "type": "line",
    "filter": ["==", ["get", "class"], "primary"],
    "paint": {"line-width": ["match", ["get", "class"], "primary", 5, "path", 1, 0]}
}]});
let options = OptimizationOptions::default().with_prune_by_filter(true);
let report = optimize_with_options(&mut style, &options);
assert_eq!(style["layers"][0]["paint"]["line-width"], json!(["literal", 5]));
assert_eq!((report.changed, report.matches_pruned), (1, 1));
```

Keep the original style. If the filter changes to accept paths, optimizing
the original again preserves the width of 1 for paths. Editing only the
filter in the optimized document would leave the width at 5.

Pruning considers direct property reads such as `["get", "class"]` and
scalar outputs of one type. It can also simplify nested matches.
`matches_pruned` counts rewritten nodes and `changed` counts distinct
paint declarations. For runtime filtering and paint evaluation, see
[`LayerPlan`](usage.md#evaluate-a-group-of-layers).
