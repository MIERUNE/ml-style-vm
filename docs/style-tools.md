# Style tools

The Rust functions `validate`, `lint`, `migrate` and `optimize` take parsed JSON.
To validate and compile a style from JSON text, use
[`Style::parse_str`](usage.md#choose-a-json-entry-point).
The separate `ml-style` CLI reads a file or standard input (`-`) and prints
JSON. All checks run offline.

- [Inspect a working style](#inspect-the-example-style) or [check a command's exit status](#check-the-exit-status).
- [Validate and lint](#validation-and-linting) before [migrating legacy declarations](#migrate-legacy-declarations) or [optimizing paint](#optional-paint-rewrites).
- [Read the execution plan](#evaluation-plans-and-tile-inputs), [choose tile inputs](#choose-which-tile-inputs-to-keep) and [account for overzoom](#account-for-overzoom).

## Inspect the example style

From the repository root, run these commands on the
[road style](examples/roads.json) from the [illustrated walkthrough](how-it-works.md).
Cargo builds the CLI locally. The commands read only the style file.

```sh
cargo run --locked -q -p ml-style -- validate docs/examples/roads.json
cargo run --locked -q -p ml-style -- explain docs/examples/roads.json --layer roads
cargo run --locked -q -p ml-style -- requirements docs/examples/roads.json --zoom 12
```

| Command | What to look for |
| --- | --- |
| `validate` | The empty array `[]` means there are no diagnostics. |
| `explain` | The filter reads `class`. The width reads `class` and `width`. The color is constant. |
| `requirements` | The `road` source layer of `map` needs both properties at zoom 12. `needs_geometry` is false because evaluation uses only attributes. Drawing the lines still requires geometry. |

To see which features pass the filter, [evaluate the five roads in Rust](usage.md#evaluate-five-roads).

## Run the CLI on your own style

Install the CLI from the repository root, then replace `style.json` with
your file and `roads` with a layer ID from that file.

```sh
cargo install --path cli --locked
ml-style validate style.json
ml-style lint style.json
ml-style inspect style.json
ml-style explain style.json --layer roads
ml-style explain style.json --summary
ml-style eval style.json --zoom 14 --feature '{"class":"primary","width":4}'
ml-style requirements style.json --zoom 14
ml-style requirements style.json --zoom 16 --filter-zoom 14
ml-style migrate style.json -o modern.json
ml-style optimize style.json --reorder-labels --simplify-cases -o compact.json
ml-style optimize style.json --prune-by-filter -o filtered.json
```

Omit `-o` to print the migrated or optimized style. With `-o`, the CLI creates
a new file and refuses to overwrite an existing one. Conversion counts,
skipped locations and optimization counts go to standard error.

### Limit CLI input

Every command accepts optional, inclusive limits after the file name. For example, to check a submission on standard input with the [example policy](usage.md#limit-style-input), run the following.

```sh
ml-style validate - --max-bytes 2097152 --max-values 250000 --max-layers 512 < style.json
```

Use `--max-bytes` to bound reading from a file or standard input. The CLI reads at most one extra byte to detect overflow. The other limits alone do not bound the bytes read. A limit violation returns status 2 before the command processes the style or writes an output file. Omitting all three options retains the original streaming JSON reader.

### Check the exit status

Run `validate` or `lint` before relying on `inspect`, `explain` or
`requirements`. Both checks print a JSON array of diagnostics with
`severity`, `code`, `path` and `message`.

| Status | Meaning |
| --- | --- |
| 0 | The command completed. Warnings alone pass `validate` and `lint`. |
| 1 | `validate` or `lint` found at least one error. Read the diagnostics on standard output. |
| 2 | The command failed. Check standard error for invalid arguments, malformed JSON, I/O errors or a missing requested layer. |

The analysis commands use [lenient loading](usage.md#validate-a-style-document).
For example, copy the [road style](examples/roads.json) to `broken.json`
and replace the filter with `["==", ["get", "class"]]`. The comparison
lacks a second operand.

| Command | Status | Result for the broken filter |
| --- | --- | --- |
| `ml-style validate broken.json` | 1 | A `Compilation` error at `layers[0].filter`. |
| `ml-style explain broken.json --layer roads` | 0 | `"incomplete": true` and `"filter": null`. The layer no longer excludes paths. |
| `ml-style requirements broken.json --zoom 12` | 0 | `"properties": "*"`. Keep all feature properties. |

Even `"incomplete": false` can accompany a [document error such as a null
paint value](compatibility.md#document-validation). If the style lacks a
`layers` array or compilation skips a layer with no type, `requirements`
exits with status 2.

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

[`style::validate`](usage.md#what-validation-covers) checks the document
against the [bundled v8 reference](../reference/v8.json), including the
property tables for all layer types such as `fill-extrusion`. It checks
camera fields, sprite IDs and URLs, glyph templates, font faces, Unicode
ranges, transitions, source options, state and the `light`, `sky`, `terrain`
and `projection` declarations. It cannot verify remote TileJSON, GeoJSON
contents, actual tile schemas or every resource field.

`validate` and `Style::parse` accept the inputs below. Use `lint` to report
them as warnings.

| Input | Effect when loading a style |
|---|---|
| A number, boolean or `null` for `promoteId` | The source has no ID override. Values inside a layer-to-property map must still be strings. Reported as `PropertyType`. |
| Source `minzoom` above `maxzoom` | Both bounds are preserved. |
| Layer `minzoom` at or above `maxzoom` | The layer is never visible. Each bound must still be in the range 0 to 24. |
| A vector, raster or raster DEM source with neither `url` nor `tiles`, or with `tiles: []` | The style supplies no tile templates. |
| Missing, undeclared or non-DEM `terrain.source` | The terrain section has no usable DEM reference. A supplied source name must still be a string. |
| A string `source-layer` on a non-vector source | The named layer has no meaning for this source. |
| A raster layer using GeoJSON | The source cannot supply raster tiles. |
| A non-object entry inside `state` | Its default is `null`. Other entries keep their defaults. Reported as `PropertyType`. |
| Unknown fields at the document root, inside `transition`, or on `geojson`, `image` and `video` sources | Ignored during parsing. Reported as `UnknownProperty` (root fields use the bare key name; nested fields start with `transition.` or `sources[`). Tiled sources (`vector`, `raster`, `raster-dem`) allow TileJSON extensions and unknown source types stay host-defined. |

The top-level `state` must be an object. Direct calls to
`GlobalState::from_declarations` also require each entry to be an object.

`style::lint` also warns about unused sources, filters that fold to true
and filters that cannot match at any zoom. For example, this filter requires
`class` to equal `"road"` and to be absent on the same feature.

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

Lint also warns when a layer expression, including a `literal`, folds to an
unknown enum value, an out-of-range number or a non-finite number. Warnings
describe the supplied input. Applications can change filters, source usage
and global state later.

## Evaluation plans and tile inputs

`Expression::explain()` reports the result type, conservative dependencies, attribute keys, zoom stops and static execution plan. The CLI's `execution` field identifies a literal or folded result (`"constant"`), a specialized program (`"compiled"`) or tree evaluation (`"interpreted"`). The plan precedes zoom specialization and batching. A compiled expression can still fall back to the interpreter for individual inputs. Pass `--summary` to `ml-style explain` to count execution paths by section and list every `"interpreted"` site across the style or a single `--layer`.

To inspect evaluated outputs for one feature or camera zoom without writing Rust, run `ml-style eval FILE --zoom Z`. Pass `--feature JSON` (or `@PATH`) as either a GeoJSON `Feature` or a plain property object, and optionally `--filter-zoom Z`, `--layer ID`, `--feature-state JSON` and `--global-state JSON`. Without `--layer`, the command prints only visible layers that match the feature; with `--layer ID`, it always reports `"visible"`, `"matched"`, `"needs_geometry"`, `"paint"` and `"layout"` for that layer.

### Choose which tile inputs to keep

[Validate the style](#check-the-exit-status) before trimming tile data.
Choose a query based on whether you need the property used for feature IDs.

| Query on `Style` | Scope | Includes the applicable `promoteId` key automatically? |
| --- | --- | --- |
| [`property_keys`](usage.md#find-the-feature-properties-a-style-reads) | One source and source layer, across all branches of layers in the display range | No |
| `filtered_property_keys` | Same scope, skipping impossible filters. Pass `None` for matching zooms or `Some(range)` for independent filter zooms. | No |
| `requirements` | All source and source-layer groups, using one zoom range for visibility and filtering | Yes |
| `requirements_with_filter_zooms` | Same groups with independent display and filter zoom ranges | Yes |

In the [road style](examples/roads.json), adding `promoteId` makes the tile
decoder responsible for retaining `fid` even though the layer only reads
`class` and `width`.

```rust
use ml_style_vm::style::Style;
use serde_json::{Value, json};

let text = std::fs::read_to_string("docs/examples/roads.json").unwrap();
let mut input: Value = serde_json::from_str(&text).unwrap();
input["sources"]["map"]["promoteId"] = json!("fid");
let doc = Style::parse(input).unwrap();
let keys = doc.property_keys("map", Some("road"), 12.0..15.0);
assert!(!keys.contains("fid"));

let groups = doc.requirements(12.0..15.0);
let roads = &groups[&("map".into(), Some("road".into()))];
assert!(roads.properties.contains("fid"));
assert!(roads.properties.contains("class"));
assert!(roads.properties.contains("width"));
assert!(!roads.needs_geometry);
```

Keep inputs to GeoJSON filters, clustering and application code separately.
Dynamic property names or incomplete compilation can yield
`PropertyKeys::All`, printed as `"*"`. The geometry flag covers evaluation.
Renderers may also need geometry for drawing.

### Account for overzoom

Include every display zoom that can reuse the tile. Rust ranges exclude
the upper bound. For example, if a renderer filters at z14 and displays the
tile from z16 up to z19 exclusive, use
`doc.requirements_with_filter_zooms(16.0..19.0, 14.0..14.0_f64.next_up())`.
The query considers every pair of zooms in the two ranges.

For one display zoom, run `ml-style requirements style.json --zoom 16 --filter-zoom 14`.
Omit `--zoom` to cover all display zooms. The returned `zoom_ranges` refer
to filter zooms, with `null` for an unbounded end.

Each group admits any feature that might pass at least one layer's filter.
Finite value sets widen across alternatives. Missing constraints mean an
unrestricted or unknown input. [Run each layer's filter](usage.md#configure-a-layer-scan)
on the remaining candidates at the same filter zoom used for the query.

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
