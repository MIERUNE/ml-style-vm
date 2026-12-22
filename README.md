# ml-style-vm

[![CI](https://github.com/MIERUNE/ml-style-vm/actions/workflows/ci.yml/badge.svg)](https://github.com/MIERUNE/ml-style-vm/actions/workflows/ci.yml)
[![codecov](https://codecov.io/gh/MIERUNE/ml-style-vm/graph/badge.svg)](https://codecov.io/gh/MIERUNE/ml-style-vm)

**ml-style-vm** is a Rust library for evaluating [MapLibre style expressions](https://maplibre.org/maplibre-style-spec/).
It uses the same [bytecode VM](docs/how-it-works.md) on native targets and WebAssembly.

Compile a style once and reuse it across tiles and zoom levels. For a road
layer, the VM tells your renderer which roads to draw, in what color and
at what width.

Use the [`ml-style` CLI](docs/style-tools.md) to validate, inspect, migrate
and optimize style JSON offline.

[![The style hides two paths and assigns an orange line of width 6, 4 or 1 to each remaining road. The renderer draws the result.](docs/images/how-it-works/what-it-does.svg)](docs/how-it-works.md)

## Example

The road layer above excludes paths. In Rust, compile that filter once
and test it against each feature's `class` property.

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

If your `style.json` has a layer named `roads`, run
[`ml-style explain`](docs/style-tools.md#evaluation-plans-and-tile-inputs)
from the repository root to see which feature properties it reads.

```sh
cargo run --locked -p ml-style -- explain style.json --layer roads
```

For the rules in the diagram, the filter reads `class` and the `line-width`
expression reads both `class` and `width`.

## API

For [JSON text](docs/usage.md#choose-a-json-entry-point), use `Style::parse_str`
or a compiler such as `compile_filter_str`. These entry points check nesting
before parsing. For a `serde_json::Value`, use the functions below.

| Function | Description |
| --- | --- |
| `compile_filter` | Compile a modern or legacy filter. |
| `compile_filter_expression` | Require expression syntax for a filter. |
| `compile_expression` | Compile an expression and check its result type. |
| `compile_property_expression` | Check the property type and restrictions on zoom and feature data. |
| [`style::Style::parse`](docs/usage.md#validate-a-style-document) | Validate and compile a complete style. |
| [`style::CompiledLayers::compile`](docs/usage.md#diagnose-layer-expressions) | Compile layers without validating the full document. |
| [`style::validate`](docs/usage.md#validate-a-style-document) | Report errors and warnings with document paths. |

## Updating a style

- For changes to properties, filters, zoom bounds, drawing order or simple state defaults, use
  [`LayerEditor::apply_edits`](docs/usage.md#apply-a-batch-of-layer-edits).
  It applies a batch atomically and reports which layers changed.
- For changes to layer membership, sources or other root settings, keep a
  [`StyleCompiler`](docs/usage.md#compile-successive-revisions) and call
  `compiler.compile(&json)` for each revision. It reuses unchanged programs
  and returns a `Compilation` with the style and diagnostics.

Use `Compilation::into_result()` to reject errors. If you use the fallback
style from `Compilation::style()` or `Style::parse_lenient`, an invalid filter
can leave a layer unfiltered and an invalid property expression can use its default.

## Performance

The compiler folds constants and shares repeated filters across layers. `Expression::explain()` reports the plan before zoom specialization.

Build a `LayerPlan` once for a group of layers. Layer, property and filter plans all use `plan.scan(&env)` to bind an environment per worker. Set `Environment::with_filter_zoom` to the tile's integer zoom when it differs from the display zoom. Paint uses the display zoom.

| Workload | API |
| --- | --- |
| One expression or property across features | [`scan()`](docs/usage.md#evaluate-expressions-at-a-fixed-zoom) |
| Multiple filters across zooms | [`FilterPlan`](docs/usage.md#evaluate-multiple-filters-at-a-known-zoom) |
| Selected paint and layout properties | [`PropertyPlan`](docs/usage.md#evaluate-selected-properties) |
| Visit matching layers and evaluate selected properties | [`LayerPlan`](docs/usage.md#evaluate-a-group-of-layers) |
| Keep matching feature indices per layer for later use | [`FilterGroup` and `Matches`](docs/usage.md#retain-matches-by-layer) |

The optional [`archive` feature](docs/usage.md#cache-compiled-styles-and-expressions) lets you cache compiled styles and expressions across runs.
Enable [`intl-collator`](docs/usage.md#locale-sensitive-comparisons) for ICU4X string comparisons with bundled locale data.

## Compatibility and limits

The [compatibility target](docs/compatibility.md) is MapLibre Style Spec v8.
The [compatibility tests](docs/development.md#compatibility-cases) record which
Style Spec and GL JS revisions supply the expected behavior.

Validation covers a subset of v8. See [input and evaluation limits](docs/usage.md#compatibility-and-limits) for nesting, generated strings and locale support.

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

ml-style-vm is an experimental project inspired by [ml2drender](https://github.com/Kanahiro/ml2drender). Many parts of the implementation are based on or ported from [MapLibre GL JS](https://github.com/maplibre/maplibre-gl-js) and the [MapLibre Style Spec](https://github.com/maplibre/maplibre-style-spec).

See [LICENSE](LICENSE) for the BSD-3-Clause terms and third-party notices.
