# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [0.2.6](https://github.com/MIERUNE/ml-style-vm/compare/v0.2.5...v0.2.6) - 2027-01-02
## [0.2.5](https://github.com/MIERUNE/ml-style-vm/compare/v0.2.4...v0.2.5) - 2027-01-02
### Changed

- Compiling a style checks the nesting depth of its layers once instead of once per property and again per layer. Large styles take up to about 5% fewer instructions to compile.

## [0.2.4](https://github.com/MIERUNE/ml-style-vm/compare/v0.2.3...v0.2.4) - 2026-12-30
### Changed

- `PaintScan` writes interpolated colors directly for simple feature ID and property inputs when all other selected outputs are literal.

## [0.2.3](https://github.com/MIERUNE/ml-style-vm/compare/v0.2.2...v0.2.3) - 2026-12-30
### Added

- `LayerChanges::changed_paint_properties` reports final paint edits and changed state bindings per layer.
- `PropertyValue::color_classification` separates reusable feature classes from `match` and `step` palettes. Use `color_classification_with_state` to resolve runtime theme overrides.
- `plan::PaintScan` writes numeric and color properties to caller-owned columns at one or two zooms.

### Changed

- `LayerEditor` reuses unaffected built-in paint programs when another paint property or a referenced state default changes.

## [0.2.2](https://github.com/MIERUNE/ml-style-vm/compare/v0.2.1...v0.2.2) - 2026-12-28
## [0.2.1](https://github.com/MIERUNE/ml-style-vm/compare/v0.2.0...v0.2.1) - 2026-12-26
### Added

- `DiagnosticCode::UnknownProperty` for unknown fields reported by `style::lint` at the document root, inside `transition`, or on closed sources (`geojson`, `image`, `video`).

### Changed

- `style::lint` now reports ignored non-string/non-map `promoteId` values and non-object `state` entries with `DiagnosticCode::PropertyType` instead of `DiagnosticCode::Structure`.

## [0.2.0](https://github.com/MIERUNE/ml-style-vm/compare/bcfa61528823a4afbc9ce692c0e20c4676969fa8...v0.2.0) - 2026-12-24
This release moves feature geometry to the host, adds incremental layer edits and tightens the batch evaluation API.

### Changed

- **Breaking:** `within` and `distance` get their answers from a host implementing [`SpatialEvaluator`](https://github.com/MIERUNE/ml-style-vm/blob/v0.2.0/docs/usage.md#supply-tile-coordinates). Features no longer store coordinates, and evaluation contexts no longer store a tile.
- **Breaking:** `FilterPlan`, `FilterScan` and `PropertyScan` return `Result` with [`ScanError`](https://github.com/MIERUNE/ml-style-vm/blob/v0.2.0/docs/usage.md#diagnose-a-plan-or-scan-error). Filter matches are in the output buffer. Batch evaluation rejects filters that read feature state.
- **Breaking:** Evaluating a `FilterPlan` directly uses the environment's filter zoom when one is set, as scans already did.
- **Breaking:** `Value::Color` and `Value::Padding` hold an `Arc`, which makes `Value` smaller. `ClusterOptions::properties` holds `ClusterProperty` structs in place of tuples.
- **Breaking:** Image lookup and script support callbacks must implement `Sync`.
- **Breaking:** The property and feature state APIs now use `PropertyValue`, `Layer::property_plan` and `EvalContext::set_feature_and_state`. The archive format and style accessors have changed.
- **Breaking:** `Formatted`, `ResolvedImage`, `ProjectionDefinition` and `Collator` are non-exhaustive.
- More label, color, image and match expressions compile to bytecode. Filter batches reuse more work across features with the same MVT dictionary.
- With [`intl-number`](https://github.com/MIERUNE/ml-style-vm/blob/v0.2.0/docs/usage.md#locale-sensitive-numbers), `number-format` uses the requested locale for numbers, currencies and common units. Enable `intl` to include locale-sensitive string comparisons too. The default build keeps US formatting.

### Added

- [`LayerEditor`](https://github.com/MIERUNE/ml-style-vm/blob/v0.2.0/docs/usage.md#apply-a-batch-of-layer-edits) applies layer, source and state default edits atomically. `LayerChanges` reports the affected layers.
- `Style::parse_str`, `compile_filter_str` and related functions [check JSON nesting](https://github.com/MIERUNE/ml-style-vm/blob/v0.2.0/docs/usage.md#choose-a-json-entry-point) before parsing text.
- Expressions, properties and layers report the [global state](https://github.com/MIERUNE/ml-style-vm/blob/v0.2.0/docs/usage.md#select-updates-by-global-state-key) and [feature state](https://github.com/MIERUNE/ml-style-vm/blob/v0.2.0/docs/usage.md#select-updates-by-feature-state-key) keys they read. `PropertyPlan` and `LayerPlan` report their dependencies.
- `Style` exposes its name, metadata, default camera, transition and font faces. Sources expose attribution.
- `Value` has typed accessors and structural equality. `Color::display_p3` returns Display P3 channels, preserving colors outside sRGB.

### Removed

- **Breaking:** `plan::Matcher`, `MatcherScan` and `MatcherError`.
- **Breaking:** `EvalContext::with_feature_state`.

### Fixed

- Legacy `$id` filters, identity functions and GeoJSON source expressions match GL JS in more edge cases.
- Comparing deeply nested values no longer risks a stack overflow.
- Restoring an archive limits the expanded size of shared records.

## [0.1.0](https://github.com/MIERUNE/ml-style-vm/tree/bcfa61528823a4afbc9ce692c0e20c4676969fa8) - 2026-12-19

First release on crates.io.

- Compile MapLibre Style Spec 27.6.0 styles and evaluate expressions, filters and properties.
- Evaluate filters, properties and layers in batches with `FilterPlan`, `PropertyPlan` and `LayerPlan`.
- Report which inputs an expression depends on.
- Optionally support locale-sensitive comparison with ICU4X and host-provided script support.
