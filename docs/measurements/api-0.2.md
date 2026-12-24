---
type: Measurement
title: Source compatibility before 0.2
status: stable
---

# Source compatibility before 0.2

We checked the source edit changes on top of `ce394f3` with Rust 1.100.1 and cargo-semver-checks 0.52.0 on macOS arm64. The two baselines separate changes since 0.1.0 from changes to the development API. The forced minor comparison checks compatibility even when Cargo would accept breaking changes at the next 0.x release.

| Baseline | Features | Checks passed | Checks failed |
| --- | --- | ---: | ---: |
| 0.1.0 (`bcfa615`) | default | 205 | 3 |
| 0.1.0 | no defaults | 205 | 3 |
| 0.1.0 | default, archive, intl-collator | 205 | 3 |
| Development (`ce394f3`) | default, archive | 202 | 6 |

Each run checked 208 rules, skipped 71 and exited with status 100. One rule may cover multiple items. The released baseline predates `LayerEdit` and `LayerChanges`.

## Migrating from 0.1.0

- Use `EvalContext::set_feature_and_state` or `with_feature_and_state` for a pair of inputs. Use `set_feature_state` for the selected feature. Replace `Layer::prepare_properties` with `Layer::property_plan`.
- Use `PropertyValue` in place of `PropValue`. The public matcher types `Matcher`, `MatcherScan` and `MatcherError` have left `plan`. See [Choose a plan](../usage.md#choose-a-plan) for `LayerPlan` and `FilterGroup`.
- Construct `ResolvedImage`, `ProjectionDefinition` and `Formatted` with `new`. Start with `Collator::default()` and set the desired fields. These four structs are now non-exhaustive.

## Migrating from the development API

The checks reported the addition of `metadata`, removal of `source_type` and `line_metrics`, and the non-exhaustive marker on `LayerEdit::AddSource`. One rule flagged both GeoJSON-only variants. Two rules reported the same private field, `LayerChanges::previous_indices`. An external crate also failed to construct the variant directly (E0639) or read the private field (E0616).

Use [the edit constructors and order accessors](../usage.md#apply-a-batch-of-layer-edits). The adapted ml2drender checkout at `64534b0` removed the old variant matches, used `LayerEdit::remove_source` and used `order_changed()` for structural updates. Against the local candidate, 507 core tests passed and two were ignored. The Wasm crate compiled for wasm32-unknown-unknown.

## Filter batches and edit results after #193

Two more changes affect callers of the development API. The historical compatibility counts above predate these changes.

- [Filter batches](../usage.md#evaluate-multiple-filters-at-a-known-zoom) now reject plans that read feature state before touching the output. Check `FilterPlan::dependencies()` and evaluate those filters one feature at a time. Use an empty state for features with no entries.
- [Layer edits](../usage.md#apply-a-batch-of-layer-edits) return read-only lists. Replace field access such as `changes.removed` with `changes.removed()`, pass the slice directly instead of borrowing the field, and use `changes.inserted().to_vec()` when a working copy is needed.

## Reproduction

Run in the VM checkout with both baselines available. Check the failure lists as well as the counts.

```sh
cargo semver-checks -p ml-style-vm --release-type minor --baseline-rev bcfa615 --default-features
cargo semver-checks -p ml-style-vm --release-type minor --baseline-rev bcfa615 --only-explicit-features
cargo semver-checks -p ml-style-vm --release-type minor --baseline-rev bcfa615 --default-features --features archive,intl-collator
cargo semver-checks -p ml-style-vm --release-type minor --baseline-rev ce394f3 --default-features --features archive
```

In the adapted renderer checkout, point the `ml2drender-style` dependency at the candidate and run `cargo test -p ml2drender --lib` and `cargo check -p ml2drender-wasm --target wasm32-unknown-unknown`.

## Package contents

The example and benchmark targets share `tests/support/allocations.rs`. The paint column example also loads modules under `examples/paint_columns/`. The packaged crate passed the following checks with those files included. Run from a clean checkout.

```sh
out=$(mktemp -d)
cargo package -p ml-style-vm --locked --no-verify --target-dir "$out"
tar -xzf "$out"/package/ml-style-vm-*.crate -C "$out"
cd "$out"/ml-style-vm-*
cargo check --locked --all-targets --features internal-testing
cargo test --locked --doc
```
