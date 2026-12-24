---
type: Measurement
title: "Filter zoom intervals and MVT dictionary reuse, 2026-12-20"
status: stable
---

# Filter zoom intervals and MVT dictionary reuse, 2026-12-20

Native arm64, macOS, Rust 1.100.1 release. [Nanoseconds per operation](results.csv)
are the median of three processes in rotated order. Each process uses
32 warmups and the median of nine timed blocks. The original is the
3976a15 baseline. Normal uses runtime zoom and leaves the optional index disabled.
Shared also calls `TagTable::with_key_index`. These are VM measurements.
They exclude JS, renderer bucket creation, drawing and tile decoding.

## Zoom

The [probe](probe.rs) groups compiled filters by source and source-layer
without visibility selection. It constructs a scan for each group at
60 filter zooms from 14 to 14 + 59/60, with a fixed-z14 control. Each
sample includes 120 iterations. Two of Americana's 14 groups previously
used 60 different intervals. All groups now use one each. The nine
Liberty subset groups already used one each. Group scan creation times
sum all groups per zoom, excluding feature evaluation.

| Style | Fixed before / after (ns) | Moving before / after (ns) |
|---|---:|---:|
| Americana, 378 filters | 220 / 235 | 8,650 / 235 |
| Liberty subset, 83 filters | 147 / 147 | 157 / 147 |

The `style-*` control combines every source into one plan. A single
continuous read previously forced recompilation of that entire plan.
This exaggerates the renderer impact. For each of the 60 zooms the probe
also compares the combined plan against scalar evaluation on a synthetic
tag record. The mixed-dispatch regression test exercises matching values,
changed dispatch candidates, fractional boundaries and reverse zoom.

In the synthetic sweep, 24 filters share four keys. The mixed case uses
eight continuous comparisons and 16 zoom steps. Creating a scan and
evaluating 128 rows took 20.55 / 12.69 µs before and after the change. Steps alone took
9.35 / 8.66 µs. Broader intervals can limit pruning and add a runtime
input. A fixed integer filter zoom already reuses its program.

## Dictionary index

The [129-tile census](widths.csv) found 65 of 1,562 source-layer
dictionaries with at least 64 keys. Of those, 46 were POI and 16 place.
Transportation had at most 16 keys. The opt-in index covers 64–1,024
names and stores a bucket head array and links for duplicate names and
collisions. Index storage is 4–6 bytes per key. The optional boxed slice
adds two machine words to every TagTable even when disabled. Slot
numbers and encoded values still belong to each program.

Synthetic records hold four numeric tags. A pair evaluates four
presence filters and four paint properties once. Cold includes building
the table and formatting its key strings. Fresh creates both scans on
an existing table. Warm keeps both scans. Compare normal and shared on
the same code. Small differences in the controls indicate timing noise.

| Dictionary keys | Cold normal / shared (ns) | Fresh normal / shared (ns) | Warm normal / shared (ns) |
|---:|---:|---:|---:|
| 4 | 1,276 / 1,287 | 887 / 818 | 107 / 84 |
| 16 | 2,889 / 2,132 | 1,218 / 1,236 | 97 / 162 |
| 64 | 5,640 / 4,241 | 1,976 / 891 | 107 / 85 |
| 256 | 17,952 / 13,521 | 3,970 / 923 | 124 / 101 |
| 1,024 | 80,403 / 67,522 | 12,596 / 1,221 | 101 / 116 |

Prefer reusing a scan. Index a wide table when multiple scans repeatedly
bind a small subset of the names. The actual benefit for a renderer
depends on how many scans touch each table. No Wasm timings were taken.

## Reproduction

Use the [renderer benchmark assets](https://github.com/MIERUNE/ml-style-vm/blob/833b0280710a728a5d7ed1e4e47be3052ca1dd3f/docs/render/integration/renderer.md#reproduction) for Liberty and Americana. The style files are liberty.json and americana.json. Set ASSETS and TILES to absolute paths. Use two disposable copies of the VM before and after the change, with the same toolchain and dependencies. Set OLD and NEW to those paths. OLD is 3976a15 and NEW is 4007ff0. From this checkout run the following with Bash.

```bash
set -euo pipefail
M="$PWD/docs/measurements/zoom-bind"
D=$(mktemp -d)
for tree in "$OLD" "$NEW"; do
  mkdir -p "$tree/examples"
  cp "$M/probe.rs" "$tree/examples/zoom_bind.rs"
  (cd "$tree" && cargo build --release --offline --example zoom_bind)
done
cp "$OLD/target/release/examples/zoom_bind" "$D/original"
cp "$NEW/target/release/examples/zoom_bind" "$D/normal"
sed 's/collect(), tags)),/collect(), tags).with_key_index()),/' "$M/probe.rs" > "$NEW/examples/shared.rs"
cp "$M/widths.rs" "$NEW/examples/"
(cd "$NEW" && cargo build --release --offline --example shared --example widths)
cp "$NEW/target/release/examples/shared" "$D/shared"
(cd "$D" && python3 "$M/compare.py" "$ASSETS")
(cd "$TILES" && shasum -a 256 -c "$M/../poi-z14.sha256")
(cd "$TILES" && "$NEW/target/release/examples/widths" $(awk '{print $2}' "$M/../poi-z14.sha256")) > "$D/widths.csv"
```
