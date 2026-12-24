# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

### Changed

- **Breaking** [Filter evaluation](docs/usage.md#evaluate-multiple-filters-at-a-known-zoom) returns `Result<(), ScanError>`. Read matches from the output buffer. Batch evaluation rejects filters that read feature state before writing results. Use per-feature calls for these filters.
- **Breaking** [Spatial evaluation](docs/usage.md#supply-tile-coordinates) uses a host evaluator and row index. Replace `LayerScanError` with `ScanError` and handle errors from property scans.
- **Breaking** With `archive`, use `ArchiveBuilder::style` and `Restored::style` in place of `document`. See the [0.2 migration guide](docs/measurements/api-0.2.md#migrating-from-010) for more changes.

- With [`intl-number`](https://github.com/MIERUNE/ml-style-vm/blob/v0.2.0/docs/usage.md#locale-sensitive-numbers), `number-format` uses the requested locale for numbers, currencies and common units. Enable `intl` to include locale-sensitive string comparisons too. The default build keeps US formatting.

### Added

- [Layer edits](docs/usage.md#apply-a-batch-of-layer-edits) report changes through borrowed slices on `LayerChanges`. For example, `changes.inserted()` returns new layer positions in drawing order.

## [0.1.0](https://github.com/MIERUNE/ml-style-vm/releases/tag/ml-style-vm-v0.1.0) - 2026-12-19

### Added

- *(style)* [**breaking**] evaluate root properties with Environment and align style behavior
- offer optional ICU4X collation for style expressions
- *(expr)* let the host answer is-supported-script
- *(analysis)* classify dependencies by the scope that determines a result
- *(spec)* support MapLibre Style Spec 27.6.0

### Fixed

- align formatting, camera inputs and spatial edge cases with Style Spec 27.6.0
- *(global-state)* read the declared default for a key overridden with null
- *(source)* [**breaking**] keep the TileJSON url beside inline tiles and allow image sources without a url

### Other

- Merge branch 'main' into fix/isolated-validation
- Seed fuzzing from MapLibre styles and compare filter results with JavaScript
- Reject explicit null paint declarations during style validation
- Validate legacy filters and raster declarations against isolated Style Spec cases
- Align validation, enum diagnostics and unit formatting with MapLibre Style Spec
- Preserve index-of offsets on archive restore and check folded paint limits
- Check match ordering, cached input slots and range probes before use
- Exercise the verifier through emission and archive restoration
- Verify emitted and restored bytecode before execution
- keep benchmark samples local and report summaries on PRs
- *(perf)* guard warmed allocations, compare paired WASM timings and inspect style execution paths
- verify commit provenance and independently check generated bot updates
- merge trusted PRs only after successful CI and performance checks
- check for Style Spec updates daily
- propose MapLibre Style Spec updates from published npm releases
- Merge pull request #29 from MIERUNE/test/style-coverage
- generate perfect hashes for property names and match special forms directly
- *(color)* reduce CSS keyword lookup size with a perfect hash
- Check palette reuse, conservative filter pruning and public archive round trips
- Cover MapLibre color keywords, typed plan edits and evaluation boundaries
- Check matcher and incremental style equivalence with shrinkable inputs
- add CI and Codecov badges to the README
- Integrate #25 and retain its empty-source and zoom regression tests
- Lint empty zoom intervals and source configurations accepted by MapLibre GL JS
- Allow empty tile sources and lint invisible zoom ranges
- Merge pull request #20 from MIERUNE/fix/gl-js-source-compat
- Merge pull request #18 from MIERUNE/feat/script-support-hook
- Merge pull request #15 from MIERUNE/feat/dependency-scope
- Merge main and retain the source URL handling and tests from #21
- Merge main and keep direct and planned script support coverage using the merged API
- *(matcher)* resume buffered evaluation when tag reuse is low
- *(matcher)* borrow MVT tags for short filter scans
- Group large filter batches by property read sequence before lowering
- Automate crates.io releases with release-plz and share the CLI lockfile
- Merge pull request #19 from MIERUNE/test/supported-script-scans
- Cover tagged legacy null matching and document GL JS input semantics
- Validate layer and GeoJSON expressions in their style contexts
- Retain TileJSON URLs alongside overrides and represent empty image sources
- Distinguish absent keys from explicit null in legacy filters and label tokens
- Test script support callbacks across expression and layer scans
- Merge pull request #16 from MIERUNE/perf/inline-bindings-fuse-split
- Let hosts evaluate is-supported-script through the scan environment
- describe which let bindings are held
- Evaluate single-use let bindings in place and pass unsplit text through join and at
- Merge pull request #13 from MIERUNE/perf/classify-tagged-inputs
- *(matcher)* group repeated tag values before building features
- Merge pull request #10 from MIERUNE/perf/visible-matcher
- Merge pull request #12 from MIERUNE/fix/currency-format
- Match en-US currency symbols and default precision in number-format
- Compile source filter groups and reuse visible matchers by zoom interval
- Use fixed-seed maps and sets consistently across the style VM
- Collect owned per-layer feature matches with environment-bound scans
- Reuse matching layer rows for filter-only scans
- Keep layer scans batched when image lookup is unused
- Share scalar equality keys between filter dispatch and feature indexes
- compare benchmarks across the scan API migration
- Document short-scan costs and render regression checks
- Reuse bounded property rows within MVT dictionaries and document short-scan costs
- Benchmark filter scan reuse and eviction across zoom intervals
- Document generic scans, archive restoration and final WebAssembly measurements
- Remove the renderer feature and retire dedicated line and number evaluators
- Record native filter zoom and renderer migration comparisons
- Share bounded zoom specialization between FilterPlan and LayerPlan
- Unify style compilation and migrate evaluation to general-purpose scans
- [**breaking**] bind evaluation environments to filter, property and layer scans
- collect Rust test coverage and upload LCOV to Codecov
- *(style)* fuse tag filter lookups with layer scans and skip empty rows
- rename ml-style-eval to ml-style-vm
- *(style)* reuse line paint across tiles with a per-scan cache budget
- *(style)* reuse matching line layers and paint rows within a tile
- *(vm)* use program-local string IDs for match and array lookups
- clarify experimental status and credit MapLibre upstream projects
- *(style)* cache expression and layout key hashes during compilation
- initial commit
- Document geometry type inputs for expressions and legacy filters
- Finalize style evaluation APIs and document MapLibre compatibility
- Prepare the public API and package for ml-style-eval 0.1.0
- Initial import of ml-style-eval
