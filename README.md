# ml-style-vm

[![CI](https://github.com/MIERUNE/ml-style-vm/actions/workflows/ci.yml/badge.svg)](https://github.com/MIERUNE/ml-style-vm/actions/workflows/ci.yml)
[![codecov](https://codecov.io/gh/MIERUNE/ml-style-vm/graph/badge.svg)](https://codecov.io/gh/MIERUNE/ml-style-vm)

A bytecode virtual machine for [MapLibre Style Spec](https://maplibre.org/maplibre-style-spec/) expressions, written in Rust.

Supports filters, layer properties, style validation, static analysis, and optimization.

Runs on native targets and WebAssembly.

## Example

```rust
use ml_style_vm::{EvalContext, Feature, Object, Properties, Value, compile_filter};
use serde_json::json;

let filter = compile_filter(&json!(["==", ["get", "class"], "primary"]), None).unwrap();

let matches = |class: &str| {
    let props = Object::from_iter([("class".into(), Value::from(class))]);
    let feature = Feature::new(Properties::Object(props.into()));
    let ctx = EvalContext::new(&feature);
    filter.evaluate(&ctx).is_truthy()
};

assert!(matches("primary"));
assert!(!matches("path"));
```

On runtime errors, `evaluate` returns a fallback value. `try_evaluate` returns the error and its location.

## API

| Function | Description |
| --- | --- |
| `compile_filter` | Compile a modern or legacy filter. |
| `compile_filter_expression` | Require expression syntax for a filter. |
| `compile_expression` | Compile an expression and check its result type. |
| `compile_property_expression` | Check the property type and restrictions on zoom and feature data. |
| [`style::Style::parse`](docs/usage.md#validate-a-style-document) | Validate and compile a complete style. |
| [`style::CompiledLayers::compile`](docs/usage.md#diagnose-layer-expressions) | Compile layers without validating the full document. |
| [`style::validate`](docs/usage.md#validate-a-style-document) | Report errors and warnings with document paths. |

For edits, keep a `StyleCompiler` and call `compiler.compile(&json)` for each revision. It returns a `Compilation` with the style and diagnostics. In this mode and with `parse_lenient`, invalid filters can leave layers unfiltered and invalid property expressions use their defaults.

## Performance

The compiler folds constants and shares repeated filters across layers. `Expression::explain()` reports the plan before zoom specialization.

Build a `LayerPlan` once for a group of layers. Layer, property and filter plans all use `plan.scan(&env)` to bind an environment per worker. Set `Environment::with_filter_zoom` to the tile's integer zoom when it differs from the display zoom. Paint uses the display zoom.

| Workload | API |
| --- | --- |
| One expression or property across features | [`scan()`](docs/usage.md#evaluate-expressions-at-a-fixed-zoom) |
| Multiple filters across zooms | [`FilterPlan`](docs/usage.md#evaluate-multiple-filters-at-a-known-zoom) |
| Selected paint and layout properties | [`PropertyPlan`](docs/usage.md#evaluate-selected-properties) |
| Filtered layers from one source layer | [`LayerPlan`](docs/usage.md#evaluate-a-group-of-layers) |
| Successive style edits with diagnostics | [`StyleCompiler`](docs/usage.md#compile-successive-revisions) |

The optional `archive` feature lets you cache compiled styles and expressions across runs.
Enable [`intl-collator`](docs/usage.md#locale-sensitive-comparisons) for ICU4X string comparisons with bundled locale data.

## Compatibility and limits

The [compatibility target](docs/compatibility.md) is MapLibre Style Spec v8.
The [compatibility tests](docs/development.md#compatibility-cases) record which
Style Spec and GL JS revisions supply the expected behavior.

Validation covers a subset of v8. See [input and evaluation limits](docs/usage.md#compatibility-and-limits) for nesting, generated strings and locale support.

Compiled documents, expressions, layers and plans implement `Send + Sync`. Each worker owns its evaluation context and scans.

The `internal-testing` and `internal-verify-vm` features and their APIs are outside SemVer guarantees.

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
