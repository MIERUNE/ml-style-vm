# ml-style-vm

[![CI](https://github.com/MIERUNE/ml-style-vm/actions/workflows/ci.yml/badge.svg)](https://github.com/MIERUNE/ml-style-vm/actions/workflows/ci.yml)
[![codecov](https://codecov.io/gh/MIERUNE/ml-style-vm/graph/badge.svg)](https://codecov.io/gh/MIERUNE/ml-style-vm)

**ml-style-vm** is a fast [MapLibre style](https://maplibre.org/maplibre-style-spec/) evaluation engine written in pure Rust. It compiles expressions, filters, and whole styles to bytecode and evaluates them on a virtual machine (VM). It runs both natively and in WebAssembly.

A map renderer may evaluate the same expression for thousands of features across many tiles. With ml-style-vm, you can compile a style once and reuse it as users pan and zoom. The VM can also evaluate layer filters together to rule out non-matching features early.

[![The style hides two paths and assigns an orange line of width 6, 4 or 1 to each remaining road. The renderer draws the result.](docs/images/how-it-works/what-it-does.svg)](docs/how-it-works.md)

See [How it works](docs/how-it-works.md) for an illustrated walkthrough of how the VM calculates each road's line width and avoids repeating work.

You can also use the library to build style editors, validators and optimizers. The included [`ml-style` CLI](docs/style-tools.md) lets you validate, inspect, migrate and optimize style JSON offline.

## Known users

- [ml2drender](https://github.com/MIERUNE/ml2drender) - A 2D software (CPU) renderer for the MapLibre Style Spec.

## Performance

We benchmarked layer filters and selected properties on [129 zoom-14 tiles](docs/measurements/poi-z14.sha256) from OpenMapTiles covering Tokyo and Berlin. Results matched those of the MapLibre GL JS evaluator.

| Style | GL JS evaluator | ml-style-vm (Wasm SIMD) | Speedup |
| --- | ---: | ---: | ---: |
| [Liberty](https://openfreemap.org/) | 184.2 ms | 11.4 ms | 16.1× |
| [Positron](https://github.com/openmaptiles/positron-gl-style) | 38.8 ms | 6.9 ms | 5.7× |
| [Americana](https://github.com/osm-americana/openstreetmap-americana) | 1,550.3 ms | 51.7 ms | 29.9× |

Median times cover all 129 tiles in Node.js (macOS arm64), excluding decoding and rendering. Most of the speedup came from filtering. In these runs, GL JS evaluated properties faster for Positron and Liberty. [Breakdown and methodology](docs/measurements/renderer.md#openmaptiles-traversal).

## Installation

```sh
cargo add ml-style-vm
```

For embedded targets, see [Using no_std with alloc](docs/usage.md#using-no_std-with-alloc).

## Example

To exclude paths from a road layer, compile the filter once and test it against each feature's `class` property.

```rust
use ml_style_vm::{EvalContext, Feature, Object, Value, compile_filter_str};

let filter = compile_filter_str(r#"["!=", ["get", "class"], "path"]"#, None).unwrap();

let matches = |class: &str| {
    let props = Object::from_iter([("class".into(), Value::from(class))]);
    let feature = Feature::from_properties(props);
    let ctx = EvalContext::new(&feature);
    filter.evaluate(&ctx).is_truthy()
};

assert!(matches("primary"));
assert!(matches("minor"));
assert!(!matches("path"));
```

On runtime errors, `evaluate` returns a fallback value. `try_evaluate` returns the error and its location.

From the repository root, [inspect the style from the diagram](docs/style-tools.md#inspect-the-example-style) with the CLI.

```sh
cargo run --locked -q -p ml-style -- explain docs/examples/roads.json --layer roads
```

The filter reads `class` and the `line-width` expression reads both `class` and `width`. The [Rust example with all five roads](docs/usage.md#evaluate-five-roads) evaluates both rules and checks the resulting widths.

## API

### Compiling styles and expressions

For [JSON text](docs/usage.md#choose-a-json-entry-point), use `Style::parse_str` or a compiler such as `compile_filter_str`. These entry points check nesting before parsing. For a `serde_json::Value`, use the functions below.

| Function | Description |
| --- | --- |
| `compile_filter` | Compile a modern or legacy filter. |
| `compile_filter_expression` | Require expression syntax for a filter. |
| `compile_expression` | Compile an expression and check its result type. |
| `compile_property_expression` | Check the property type and restrictions on zoom and feature data. |
| [`Style::parse`](docs/usage.md#validate-a-style-document) | Validate and compile a complete style. |
| [`CompiledLayers::compile`](docs/usage.md#diagnose-layer-expressions) | Compile layers without validating the full document. |
| [`style::validate`](docs/usage.md#validate-a-style-document) | Report errors and warnings with document paths. |

### Updating a style

- For layer edits, simple GeoJSON source declarations and state defaults, use
  [`LayerEditor::apply_edits`](docs/usage.md#apply-a-batch-of-layer-edits).
  It applies a batch atomically and reports which layers changed.
- For changes to other source or root settings, keep a
  [`StyleCompiler`](docs/usage.md#compile-successive-revisions) and call
  `compiler.compile(&json)` for each revision. It reuses unchanged programs
  and returns a `Compilation` with the style and diagnostics.

Use `Compilation::into_result()` to reject errors. If you use the fallback style from `Compilation::style()` or `Style::parse_lenient`, an invalid filter can leave a layer unfiltered and an invalid property expression can use its default.

### Batch evaluation

The compiler folds constants and shares repeated filters across layers. `Expression::explain()` reports the plan before zoom specialization.

Build a `LayerPlan` once for a group of layers. Layer, property and filter plans all use `plan.scan(&env)` to bind an environment per worker. Set `Environment::with_filter_zoom` to the tile's integer zoom when it differs from the display zoom. Paint uses the display zoom.

| Workload | API |
| --- | --- |
| One expression or property across features | [`scan()`](docs/usage.md#evaluate-expressions-at-a-fixed-zoom) |
| Multiple filters across zooms | [`FilterPlan`](docs/usage.md#evaluate-multiple-filters-at-a-known-zoom) |
| Selected paint and layout properties | [`PropertyPlan`](docs/usage.md#evaluate-selected-properties) |
| Visit matching layers and evaluate selected properties | [`LayerPlan`](docs/usage.md#evaluate-a-group-of-layers) |
| Keep matching feature indices per layer for later use | [`FilterGroup` and `Matches`](docs/usage.md#retain-matches-by-layer) |

### Optional features

The optional [`archive` feature](docs/usage.md#cache-compiled-styles-and-expressions) lets you cache compiled styles and expressions across runs. Enable [`intl-number`](docs/usage.md#locale-sensitive-numbers) for localized number labels, [`intl-collator`](docs/usage.md#locale-sensitive-comparisons) for locale-sensitive string comparisons, or `intl` for both. These features bundle ICU4X data and work with `no_std`.

## Compatibility and limits

The [compatibility target](docs/compatibility.md) is MapLibre Style Spec v8. The [compatibility tests](docs/development.md#compatibility-cases) record which Style Spec and GL JS revisions supply the expected behavior.

Validation covers a subset of v8. See [input and evaluation limits](docs/usage.md#compatibility-and-limits) for nesting, generated strings and locale support.

For externally supplied styles, see [style input limits](docs/usage.md#limit-style-input) and the [security policy](https://github.com/MIERUNE/ml-style-vm/blob/main/SECURITY.md). Native services can opt into `randomized-hash` to use the standard library's hash keys.

Compiled documents, expressions, layers and plans implement `Send + Sync`. Each worker owns its evaluation context and scans.

The [internal testing and profiling features](docs/development.md#bytecode-verification-and-testing-features) and their APIs are outside SemVer guarantees.

## Documentation

- [How it works](docs/how-it-works.md), an illustrated introduction for beginners
- [Documentation index](docs/README.md), including design decisions, open questions and measurements
- [Usage and batch evaluation](docs/usage.md)
- [Validation, linting, migration, optimization and the CLI](docs/style-tools.md)
- [Benchmarks](docs/benchmarks.md)
- [Development and testing](docs/development.md)

## License and acknowledgments

ml-style-vm is an experimental project inspired by [ml2drender](https://github.com/Kanahiro/ml2drender). Many parts of the implementation are based on or ported from the [MapLibre Style Spec](https://github.com/maplibre/maplibre-style-spec) and [MapLibre GL JS](https://github.com/maplibre/maplibre-gl-js).

See [LICENSE](LICENSE) for the BSD-3-Clause terms and third-party notices.
