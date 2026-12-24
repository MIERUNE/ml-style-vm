---
type: Measurement
title: "Compiling a batch of layer edits"
status: stable
---

# Compiling a batch of layer edits

Pass the changes for one user action to a single
[`LayerEditor::apply_edits` call](../../usage.md#apply-a-batch-of-layer-edits).
The editor compiles each changed layer once, assigns both sharing indices in
drawing order and reports which layers may need new buckets. Hosts can retain
programs on unchanged peers. The timings below cover three edits per layer
(`layout.visibility`, filter and zoom range). The editor also supports paint
changes, which this probe does not measure. Changes to sources, layer order
or state defaults still require a whole-document compile.

## Native VM results

Median wall times in microseconds on macOS arm64, Rust 1.100.1, release mode.
The original run used `6eb3137` with the layer editor changes on 2026-12-21.
JSON parsing and construction of the edits take place before timing.

| Style | Layers | Operations | Fresh layers | Cached document | Individual edits | One batch |
|---|---:|---:|---:|---:|---:|---:|
| Liberty | 1 | 3 | 288.1 | 166.9 | 31.9 | 12.7 |
| Liberty | 8 | 24 | 276.5 | 197.3 | 322.7 | 83.0 |
| Americana | 1 | 3 | 6,655.6 | 3,333.2 | 226.6 | 67.4 |
| Americana | 8 | 24 | 7,865.9 | 3,915.1 | 3,148.8 | 746.0 |

For Liberty, 24 individual edits cost more than compiling the final document
once. Batching the same edits reduced that cost to 83 µs. See the
[first run](native.csv) and [repeat](native-repeat.csv) for variation.

The first two columns of timings cover `CompiledLayers::compile` and a retained
`StyleCompiler::compile` on the final document, respectively. The latter includes
document validation. The last two columns use the same layer editor API and
differ only in whether the operations are submitted individually or together.
These measurements exclude rendering and resource requests.

The [probe](layer_edit_probe.rs) starts with Liberty's `road_path_pedestrian`
or Americana's `road_label`. For eight layers, it adds the first seven other
`road_` lines active at z14. It alternates between `visibility: "none"`
with a false filter and zooms 15–24, and `visibility: "visible"` with the
original filters and zoom ranges. It rotates method order over 12 warm-ups
and 40 measured updates, and checks both sharing indices against a fresh
compile in both states.

## Reproduction

Set `ASSETS` to the absolute path of a directory with the two local style JSON
files identified by [their SHA-256 hashes](styles.sha256). The table predates
the merge of #85. To run the probe against the merged API, use `51da3e4`
from the repository root. Substitute `HEAD` to measure the latest commit.

```sh
set -eu
D="$PWD/docs/measurements/layer-edits"
(cd "$ASSETS" && shasum -a 256 -c "$D/styles.sha256")
work=$(mktemp -d)
git archive 51da3e4 | tar -xf - -C "$work"
cp "$D/layer_edit_probe.rs" "$work/examples/"
(cd "$work" && cargo run --locked --release --target-dir target -p ml-style-vm \
  --example layer_edit_probe -- "$ASSETS")
```
