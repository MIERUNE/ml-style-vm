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

Each run checked 208 rules, skipped 71 and exited with status 100. The five failures against 0.1.0 cover a removed enum, removed methods, newly non-exhaustive structs, removed structs and removed public fields. Against `343c150`, the three failing rules cover removed methods, structs and fields. A rule can cover multiple items. These checks missed some return type changes.

The public API comparison excludes `SourceChanges` and `diff_options`, which are gated by `internal-testing`. The [source option experiment](https://github.com/MIERUNE/ml-style-vm/pull/196) compares compiled expressions by identity, so separately compiled copies of the same GeoJSON filter or cluster properties can report changes. See the [public API criteria](../adr/0006-backend-independent-evaluation.md#review-criteria-for-a-public-api).

## Renderer checks

The ml2drender core at `391b755`, adapted to use the [`LayerChanges` accessors](../usage.md#apply-a-batch-of-layer-edits), passed 518 tests with two ignored.

### Earlier source edit check

On the earlier source edit candidate based on `ce394f3`, the comparison against that development revision with default features and archive passed 202 rules and failed six. The released 0.1.0 baseline predates `LayerEdit` and `LayerChanges`.

The checks reported the addition of `metadata`, removal of `source_type` and `line_metrics`, and the non-exhaustive marker on `LayerEdit::AddSource`. One rule flagged both GeoJSON-only variants. Two rules reported the same private field, `LayerChanges::previous_indices`. An external crate also failed to construct the variant directly (E0639) or read the private field (E0616).

The adapted ml2drender checkout at `64534b0` passed 507 core tests with two ignored. The Wasm crate compiled for wasm32-unknown-unknown.

## Reproduction

Run in the candidate checkout with the release and development baselines available. The 0.1.0 release has no tag, so its baseline is commit `bcfa615`. Without `--release-type minor`, the tool treats 0.1 to 0.2 as a major change and skips the comparison.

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
