---
type: Measurement
title: Source compatibility before 0.2
status: stable
---

# Source compatibility before 0.2

The [#197 candidate](https://github.com/MIERUNE/ml-style-vm/pull/197) at `c5d785a` includes the [#193 spatial API](https://github.com/MIERUNE/ml-style-vm/pull/193) and the [#200 batch and edit changes](https://github.com/MIERUNE/ml-style-vm/pull/200). The comparisons used Rust 1.100.1 and cargo-semver-checks 0.52.0 on macOS arm64. Forcing a minor comparison exposes breaking changes even though the intended release moves from 0.1 to 0.2.

| Baseline | Features | Checks passed | Checks failed |
| --- | --- | ---: | ---: |
| 0.1.0 (`bcfa615`) | default | 203 | 5 |
| 0.1.0 | no defaults | 203 | 5 |
| 0.1.0 | default, archive, intl-collator | 203 | 5 |
| Development (`343c150`) | default, archive | 205 | 3 |

Each run checked 208 rules, skipped 71 and exited with status 100. The five failures against 0.1.0 cover a removed enum, removed methods, newly non-exhaustive structs, removed structs and removed public fields. A rule can cover multiple items. The archive renames add items to existing failures. The migration notes also cover return type changes that these checks did not flag.

## Migrating from 0.1.0

### Evaluating features

- Replace `EvalContext::set_feature_with_state` with `set_feature_and_state`. Use `with_feature_and_state` to build a context with both inputs, or `set_feature_state` to change the state of the selected feature.
- Replace `PropValue` with `PropertyValue` and `Layer::prepare_properties` with `Layer::property_plan`. For `PropertyScan`, handle the error before indexing the returned values, as in `let values = scan.evaluate(&feature)?;`.
- Use [`LayerPlan` or `FilterGroup`](../usage.md#choose-a-plan) in place of the public `plan::Matcher`, `MatcherScan` and `MatcherError` types.
- [`FilterPlan` and `FilterScan`](../usage.md#evaluate-multiple-filters-at-a-known-zoom) now return `Result<(), ScanError>` from evaluation. Handle the result and read matches from the boolean output buffer. The old `usize` tracked skipped work. Work counters and `FilterScan::dispatch_key` are internal.
- Check `plan.dependencies().contains(Dependencies::FEATURE_STATE)` before choosing a batch method. If any filter reads `feature-state`, `evaluate_many` returns `ScanError::FeatureStateRequired` without writing results, even if the context carries state. Supply each feature’s state to `scan.evaluate_with_state` or `scan.evaluate_spatial`. Single-feature `evaluate` still allows absent state for non-spatial filters.
- Replace `plan::LayerScanError` with [`plan::ScanError`](../usage.md#diagnose-a-plan-or-scan-error). Continue to supply state to a state-dependent scan, even if it is an empty object.

### Supplying geometry

Move feature coordinates and tile identity into the host. Remove calls to `Feature::with_geometry`, `with_tile_geometry`, `with_geojson_geometry`, `geometry` and `geometry_tile`. Remove `EvalContext::canonical`, `with_canonical` and scan `set_tile` calls. Keep the geometry kind on the feature for `geometry-type`.

For `within` and `distance`, implement [`SpatialEvaluator`](../usage.md#supply-tile-coordinates), construct `SpatialRow::new(original_index, &host)` and use the spatial evaluation methods. Preserve the original index when filtering a subset. Handle `ScanError::MissingEvaluator` in place of `LayerScanError::MissingTile`. An evaluator can still report a feature with no coordinates.

### Constructing values and restoring archives

Construct `ResolvedImage`, `ProjectionDefinition` and `Formatted` with `new`. Start with `Collator::default()` and set the desired fields. These four structs are now non-exhaustive.

Wrap the contents of `Value::Color` and `Value::Padding` in an `Arc` when constructing them, or read them with `as_color` and `as_padding`. Replace the tuples in `ClusterOptions::properties` with `ClusterProperty`. Callbacks passed to `with_image_lookup` and `with_supported_script` must implement `Sync`.

With `archive`, rename `ArchiveBuilder::document` to `ArchiveBuilder::style` and `Restored::document` to `Restored::style`. Rebuild cached archives from source. The archive version changed from 11 to 27. Include `archive::format_key()` in cache keys.

## Migrating from the development API

Against `343c150`, the three failing rules cover removed methods, structs and fields. In addition to the archive renames and `dispatch_key` change, stop consuming `FilterStats`. Read the output buffer after a successful call. `LayerScan::evaluate_with_state` accepts an optional state and still accepts a borrowed state directly.

When updating from a revision before [#200](https://github.com/MIERUNE/ml-style-vm/pull/200), replace direct field access on [`LayerChanges`](../usage.md#apply-a-batch-of-layer-edits) with methods returning slices. Iterate with `for &i in changes.affected()` and use `changes.inserted().to_vec()` only when a mutable copy is needed. The layer orders and sorted source and state keys are unchanged.

The adapted ml2drender core at `391b755` passed 518 tests with two ignored. To reproduce, change field reads in `crates/core/src/edits.rs` and `crates/core/src/style/mod.rs` as above, point the `ml2drender-style` dependency at this VM checkout and run `cargo test -p ml2drender --lib`.

The option comparisons introduced in [#196](https://github.com/MIERUNE/ml-style-vm/pull/196) are outside the supported 0.2 API. This covers `SourceChanges` and `diff_options` on `Source`, `TiledSource`, `ImageSource` and `GeoJsonOptions`. Separately compiled copies of the same GeoJSON filter or nonempty cluster properties can report changes because the comparison uses object identity. Compare original declarations and track data changes in the host. Keep the experiment under `internal-testing` pending a measured host use case under [ADR 0006](../adr/0006-backend-independent-evaluation.md#review-criteria-for-a-public-api).

### Earlier source edit check

On the earlier source edit candidate based on `ce394f3`, the comparison against that development revision with default features and archive passed 202 rules and failed six. The released 0.1.0 baseline predates `LayerEdit` and `LayerChanges`.

The checks reported the addition of `metadata`, removal of `source_type` and `line_metrics`, and the non-exhaustive marker on `LayerEdit::AddSource`. One rule flagged both GeoJSON-only variants. Two rules reported the same private field, `LayerChanges::previous_indices`. An external crate also failed to construct the variant directly (E0639) or read the private field (E0616).

Use [the edit constructors and order accessors](../usage.md#apply-a-batch-of-layer-edits). The adapted ml2drender checkout at `64534b0` removed the old variant matches, used `LayerEdit::remove_source` and used `order_changed()` for structural updates. Against the local candidate, 507 core tests passed and two were ignored. The Wasm crate compiled for wasm32-unknown-unknown.

## Reproduction

Run in the candidate checkout with the release and development baselines available. Check the failure lists as well as the counts.

```sh
cargo semver-checks -p ml-style-vm --release-type minor --baseline-rev bcfa615 --default-features
cargo semver-checks -p ml-style-vm --release-type minor --baseline-rev bcfa615 --only-explicit-features
cargo semver-checks -p ml-style-vm --release-type minor --baseline-rev bcfa615 --default-features --features archive,intl-collator
cargo semver-checks -p ml-style-vm --release-type minor --baseline-rev 343c150 --default-features --features archive
```

To repeat the earlier source edit check, use the earlier candidate and substitute `ce394f3` for the development baseline. In the adapted renderer checkout, point the `ml2drender-style` dependency at the candidate and run `cargo test -p ml2drender --lib` and `cargo check -p ml2drender-wasm --target wasm32-unknown-unknown`.

## Package contents

The example and benchmark targets share `tests/support/allocations.rs`. The paint column example loads modules under `examples/paint_columns/` and the spatial benchmark imports `tests/support/spatial.rs`. A library-only build of the package can succeed even if a benchmark helper is missing.

The 0.2.0 release candidate ([#45](https://github.com/MIERUNE/ml-style-vm/pull/45) at `e761955`) was checked locally with the [package fix](https://github.com/MIERUNE/ml-style-vm/pull/203) at `ed5eef4`. The unpacked crate passed the all-targets check with all features, 28 consumer tests across two configurations and 60 doctests. The default-feature comparison against `bcfa615` with `--release-type minor` still reported 203 passing and five failing checks.

To reproduce from a clean checkout of the combined candidate with Node 26, use a fresh target directory. The [package script](../../scripts/test-package.ts) checks all targets in the unpacked crate and runs the consumer tests.

```sh
export CARGO_TARGET_DIR=$(mktemp -d)
cargo package -p ml-style-vm --locked
node scripts/test-package.ts
cargo test --locked --doc --manifest-path "$CARGO_TARGET_DIR/package/ml-style-vm-0.2.0/Cargo.toml"
```
