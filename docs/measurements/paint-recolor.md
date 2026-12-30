---
type: Measurement
title: Recoloring a layer with a retained classification
status: draft
---

# Recoloring a layer with a retained classification

A host has a column of premultiplied RGBA values for 100,000 features and changes only the palette. A map editor can keep one branch index per feature. It can then fill a fresh color column from the new palette, or keep the palette separate if its consumer supports that layout. A streaming consumer can continue using ordinary property evaluation.

## Reproduction

Run `cargo run --release --locked --example recolor` from the repository root. The [driver](../../examples/recolor.rs) uses an object per feature, 12 string classes for `match` and 12 numeric intervals for `step`. Every edited color changes. Each round writes the same caller-owned f32 RGBA column by four methods and checks all channels for equality. The order rotates across rounds. Discard three warm-ups and report the median of 21 timed rounds.

- The ordinary scan includes scan creation, evaluation, extracting colors from `Value` and conversion to f32.
- Typed output includes creating a single-endpoint `PaintScan` and writing its color column.
- Classification reads the edited rule for each feature and writes both a fresh u8 index and the corresponding color. The driver checks all indices against the original classification.
- Palette lookup expands saved u8 class indices into the same output. The host chose u8 because the palette including fallback fits. The public classifier returns a `usize`.

All four start with an edited, compiled property and preallocated output, including storage for any indices. Timing excludes parsing, committing the edit, preparing the plans and palette, and computing the original indices. Reusing indices requires `same_classes` and unchanged inputs for those rows. Changes to labels, thresholds or the input invalidate this comparison. These numbers cover CPU column generation and exclude transfer, rendering and presentation.

## Native results

On arm64 macOS with rustc 1.100.1 at `ee2c559`, the table shows the median of three process medians in milliseconds for 100,000 features. Each run checked all four output columns and the two sets of indices. All comparisons passed.

| Rule | Ordinary scan | Typed column | Classify and write color | Reuse indices and write color |
| --- | ---: | ---: | ---: | ---: |
| `match` | 4.526 | 3.228 | 2.944 | 0.035 |
| `step` | 4.638 | 3.038 | 1.080 | 0.035 |

Typed output saved 29–35% of the time spent generating this column. Retaining 100,000 bytes of indices eliminated the property reads and branch selection on subsequent palette edits. A changed threshold still requires classification. A changed feature needs an updated index even when the palettes share a rule. This run used direct property inputs and literal color outputs. Other expressions, including `interpolate`, use the regular evaluation paths.

## Palette extraction and state edits

The initial timings start with a prepared palette. To check the cost of preparing it, run `cargo test --locked --test allocations -- --nocapture` and look for `extract palette` and `edit theme`. Use the same [test file](../../tests/allocations.rs) with both revisions. At `ee2c559` the allocation limit in the palette test fails after printing the counts. The allocator counts requests and requested bytes on the test thread after one warm-up. These figures do not measure peak or retained memory.

| Native operation | Requests at `ee2c559` | Requests after sharing | Bytes before | Bytes after |
| --- | ---: | ---: | ---: | ---: |
| Extract two colors from a `match` with 1,024 string labels | 1,026 | 1 | 33,850 | 144 |
| Change one of three state defaults used by 100 fill layers | 4,396 | 3,796 | 508,419 | 422,819 |

The classifier shares the compiled expression, including its labels or thresholds. Keeping an old classifier also keeps that expression and its bound state alive. For a theme edit the editor walks each affected paint expression until it finds a changed key. This avoids building a separate set per property. All 100 layers reported only `fill-opacity`.

To check for a classification slowdown, build the release example in separate target directories and alternate process order over eight pairs. Median times to classify 100,000 features and write both indices and colors went from 3.012 to 2.957 ms for `match` and 1.175 to 1.140 ms for `step`. Palette reuse took about 0.035 ms in both revisions. These small differences do not establish a speedup. All index and channel comparisons passed.

## Cost for an existing Wasm caller

With [ml2drender at 0a07c872](https://github.com/MIERUNE/ml2drender/commit/0a07c872) using the existing layer editor and none of the new methods, switching the VM from `ec161fc` to `ee2c559` increased the module from 5,247,947 to 5,251,835 bytes (+3,888), or 1,915,764 to 1,917,556 bytes (+1,792) with gzip. The editor now records changed property names even if the host only asks for layer indices. Using the standard slice sort for this list gave a larger gzip increase of 3,467 bytes. The final implementation shares the compact heapsort used for transition names.

A second build series used the same renderer and compared all three revisions. The new state check reduced the gzip delta by 488 bytes within that series. The small differences between baseline builds show why the comparison uses one series at a time.

| VM | Wasm bytes | gzip bytes | gzip change from baseline |
| --- | ---: | ---: | ---: |
| `ec161fc` | 5,247,979 | 1,915,852 | 0 |
| `ee2c559` | 5,252,009 | 1,917,651 | +1,799 |
| Shared classifier and direct state check | 5,249,923 | 1,917,163 | +1,311 |

To reproduce the size check, build that same consumer revision with the same toolchain and lockfile, once per VM path. Use `--config "patch.crates-io.ml-style-vm.path='$VM_PATH'"` with `RUSTFLAGS='-C target-feature=+simd128' cargo rustc -p ml2drender-wasm --target wasm32-unknown-unknown --profile wasm` before the rustc arguments `-- -C link-arg=--compress-relocations`. Compare the byte count of each resulting `ml2drender_wasm.wasm` and the output of `gzip -9nc`. This measures the whole module, including changes in code layout.

## Editing opacity alongside a color expression

Run `cargo run --release --locked --example paint_edits` on arm64 macOS with rustc 1.100.1. For the baseline, copy only the [driver](../../examples/paint_edits.rs) into the examples directory of a separate checkout of `8ad0de6`. Alternate which binary starts first over six pairs of processes. Each process edits one fill layer 100 times per round, alternating opacity between 0.5 and 0.75, and checks that the only reported property is `fill-opacity`. Discard three warm-ups and take the median of 21 round averages. The table reports the median across processes in microseconds per edit.

| Unchanged fill color | Opacity edit | Baseline (µs) | Reuse (µs) |
| --- | --- | ---: | ---: |
| Literal | Direct | 2.71 | 2.59 |
| Literal | State default | 2.50 | 2.47 |
| 12 match arms | Direct | 4.72 | 4.07 |
| 12 match arms | State default | 6.27 | 3.07 |
| 256 match arms | Direct | 29.31 | 22.91 |
| 256 match arms | State default | 51.94 | 11.53 |

The editor can skip the program cache lookup for an unrelated color expression. Changing a state default also replaces the cache, so reusing the previous color program avoids a fresh compilation. Both 256-arm cases improved in all six pairs. The literal differences were small. Editing still visits the layer declaration, so even the direct path costs more as the expression grows.

## Resolving a theme for one million features

Run `cargo run --release --locked --example theme` three times on the same machine. The [driver](../../examples/theme.rs) classifies one million object features by a numeric property with twelve values. It alternates declared colors and runtime overrides, reversing the order of the two methods every two rounds. Each process discards two warm-ups and takes the median of twelve timed rounds. The table gives the median across processes. Initial classification is timed once per process and stores a byte per feature.

| Rule | Initial indices (ms) | Full typed scan (ms) | Palette only (µs) | Palette and expansion (ms) |
| --- | ---: | ---: | ---: | ---: |
| `match` | 19.14 | 86.37 | 2.29 | 0.277 |
| `step` | 14.52 | 96.32 | 2.75 | 0.279 |

The full path constructs a `PaintScan` and evaluates each feature. Palette time includes resolving state, checking `same_classes` and converting colors to premultiplied f32 RGBA. Expansion includes that time and fills the entire preallocated column from the retained indices. All channels matched the scan on every round. Palette-only time applies when the consumer can keep indices and colors separate. This measures native CPU work on unchanged features, excluding input construction, drawing, transfer and presentation.

Using the [same consumer size check](#cost-for-an-existing-wasm-caller) for this pair, the module grew from 5,250,901 to 5,250,948 bytes (+47) and from 1,917,341 to 1,917,992 bytes with gzip (+651) relative to `8ad0de6`. This consumer uses the editor and does not call the palette API.
