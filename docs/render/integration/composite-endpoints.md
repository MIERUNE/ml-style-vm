---
type: Measurement
title: "Cost of the z+1 composite endpoint (P1 sizing), 2026-12-20"
status: stable
---

# Cost of the z+1 composite endpoint (P1 sizing), 2026-12-20

Native arm64 (macOS), Rust 1.100 release, `origin/main` `de3cd8d` (the state
prototypes in the same scratch tree do not affect these styles: neither uses
`feature-state`). Fixtures from [renderer.md](renderer.md#reproduction).

GL JS packs both endpoints (bucket zoom z and z + 1) only for **paint**
attributes whose expression is composite (`program_configuration.ts:297`).
Layout is evaluated once at the bucket zoom. The example therefore splits
feature-dependent values into composite paint and everything else
(source paint and all dynamic layout, including `text-field`/`icon-image`).
It matches visible, non-geometry layers per source layer with `Matcher` at
z = 14, then times three `PropertyScan` passes over the matched indices:
other dynamic values at z, composite paint at z, and composite paint at z + 1.
Medians of 100 rounds after 20 warmup rounds, alternating order. µs per tile.

| Style, tile | Composite paint props | Composite outputs per endpoint | Other dynamic outputs | Other at z | Composite at z | Composite at z+1 | z+1 share |
|---|---:|---:|---:|---:|---:|---:|---:|
| Americana 14/14554/6452, run 1 | 613 | 1,838 | 1,511 | 176.4 | 92.4 | 106.5 | 28% |
| Americana 14/14554/6452, run 2 | 613 | 1,838 | 1,511 | 177.1 | 91.5 | 105.4 | 28% |
| Americana 14/8803/5377 | 613 | 1,439 | 1,145 | 107.9 | 69.5 | 78.1 | 31% |
| Liberty subset 14/8803/5377 | 0 | 0 | 170 | 2.8 | 0.0 | 0.0 | — |

Counts differ slightly from [boundary.md](boundary.md) (617 properties,
1,523 / 1,955 pairs), which selects only number, color and formatted types
and counts composite layout too.

## Reading

- The z+1 pass is 28–31% of native property evaluation on Americana, about
  80–105 µs per tile. Liberty has no composite paint.
- A one-pass two-zoom API can only remove work shared between endpoints:
  binding the feature, filling input slots, state lookup and wrappers. The
  [state profile](../../measurements/state-update.md#where-the-remaining-time-goes) puts that
  overhead at roughly a third of per-evaluation time, so the expected saving
  is on the order of 10% of property time, around 1% of a whole tile
  evaluation where filtering dominates. Not measured.
- This is the same scale as the P0 numeric result. Bundle P1 with the typed
  output design (one column pair per composite property) rather than as a
  separate API, as already suggested in the P0 discussion.

## Reproduction

Set `STYLES` and `TILES` to absolute directories containing the
[renderer snapshots](renderer.md#reproduction). Use the Liberty subset
from the [style checksums](../../measurements/layer-edits/styles.sha256). The original
library at `de3cd8d` calls its property type `PropValue`. The driver from
`b7b69e2` uses that spelling, before the rename to `PropertyValue`.
From the repository root, build it in a temporary directory.

```sh
(
    set -eu
    work=$(mktemp -d)
    git archive de3cd8d | tar -xf - -C "$work"
    git show b7b69e2:docs/measurements/composite-endpoints.rs > "$work/examples/p1zoom.rs"
    cd "$work"
    cargo build --locked --release --target-dir target --example p1zoom
    exe=target/release/examples/p1zoom
    "$exe" "$STYLES/americana.json" "$TILES/14-14554-6452.mvt"
    "$exe" "$STYLES/americana.json" "$TILES/14-14554-6452.mvt"
    "$exe" "$STYLES/americana.json" "$TILES/14-8803-5377.mvt"
    "$exe" "$STYLES/liberty.json" "$TILES/14-8803-5377.mvt"
)
```

## Typed paint columns and paired endpoints

2026-12-22, macOS arm64, Rust 1.100.1, release build with
`internal-testing` at `3108f8b` on the renderer integration `13ff0a9`.
All three paths include the tag traversal update from #110 (`8ae8791`). See
[paint_columns.rs](../../../examples/paint_columns.rs) for the native driver.
The fixtures and hashes are listed in [renderer.md](renderer.md#reproduction).

The matcher selects visible layers that do not require geometry at z = 14.
For each layer, the driver uses the same ordered match indices and
`PropertyPlan` for three runs. It selects feature-dependent numeric and color
paint expressions. Source paint runs at z. Composite paint uses the same
selected features at z and z + 1, including features near a zoom boundary.

- **Values** runs the existing scans and passes each borrowed row to
  `black_box`. It omits conversion and provides a timing reference.
- **Packed** writes those scan results to reusable f32 columns, one pass
  per endpoint. Colors use premultiplied RGBA.
- **Typed** writes the same columns in one traversal. Both endpoints share
  feature selection, a state lookup, tag IDs and a bounded index of reusable
  rows. Each zoom has its own prepared expressions and dictionary results.
  A hit copies all endpoints from a previously written row. Scalar evaluation
  still returns a `Value` internally. The prototype avoids staging the entire
  output row and caching copies of that row.

Before timing, the driver packs each plan, saves every f32 bit pattern,
fills the columns with NaNs and checks the typed results bit for bit. All
comparisons passed. Each round creates and drops the scans. Decoding, layer
matching, plan construction, output allocation and rendering are outside
the timer. Neither style reads feature state. The tests separately exercise
state lookups, missing properties and tag-table changes.

Times in µs/tile are medians of five process medians, each with 20 warmup
and 101 timed rounds in rotating order. Change is the median of paired
`typed / packed - 1` ratios, aggregated the same way. A and B are
14/8803/5377 and 14/14554/6452 respectively.

| Style, tile | Paint | Outputs per endpoint | Values | Packed | Typed | Change | Range of five changes |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Americana A | Source | 139 | 9.42 | 9.54 | 8.17 | −14.4% | −14.7% to −14.1% |
| Americana A | Composite | 1,439 | 156.08 | 157.67 | 143.42 | −9.4% | −9.6% to −8.6% |
| Americana B | Source | 204 | 8.92 | 8.96 | 7.46 | −16.7% | −17.4% to −16.3% |
| Americana B | Composite | 1,838 | 209.46 | 210.96 | 190.92 | −9.0% | −10.5% to −8.5% |
| Liberty subset A | Source | 170 | 2.88 | 2.92 | 2.42 | −18.3% | −18.6% to −15.5% |

The Liberty subset has no composite paint. The allocator counts a separate
warmed pass, including allocation and reallocation requests. Values and
Packed had identical counts. The last column gives the size of the final
buffers shared by both packing paths. Requested bytes measure cumulative
allocator traffic. They do not measure peak memory or internal copy traffic.

| Style, tile | Paint | Packed allocations | Typed allocations | Packed bytes requested | Typed bytes requested | Output bytes |
| --- | --- | ---: | ---: | ---: | ---: | ---: |
| Americana A | Source | 103 | 84 | 10,313 | 9,857 | 2,212 |
| Americana A | Composite | 720 | 580 | 98,138 | 81,214 | 19,720 |
| Americana B | Source | 64 | 53 | 6,888 | 6,624 | 2,736 |
| Americana B | Composite | 950 | 771 | 127,888 | 106,544 | 24,424 |
| Liberty subset A | Source | 12 | 11 | 2,192 | 2,144 | 680 |

The composite results save about 14–20 µs per tile on these two samples.
The cost of conversion alone is small compared with running the scans.
The following experiment measures the same work through JS delivery.

### Run the comparison

Run from the repository root with `STYLES` and `TILES` set as in the
[original comparison](#reproduction). These commands use the current checkout.

```sh
cargo test --locked --features internal-testing --test paint_columns --test allocations
cargo build --locked --release --features internal-testing --example paint_columns
exe="${CARGO_TARGET_DIR:-target}/release/examples/paint_columns"
for run in 1 2 3 4 5; do
    "$exe" "$STYLES/americana.json" "$TILES/14-8803-5377.mvt"
    "$exe" "$STYLES/americana.json" "$TILES/14-14554-6452.mvt"
    "$exe" "$STYLES/liberty.json" "$TILES/14-8803-5377.mvt"
done
```

## Wasm SIMD and JS delivery

2026-12-22, `780734d`, macOS arm64, Rust 1.100.1, Node 26.13.0.
[The Wasm driver](../../../examples/paint_columns/wasm.rs) uses the same
matched features, plans and f32 buffers as the native comparison. After
each tile it assembles a pointer and length per column and calls
[the JS receiver](../../../benches/paint-delivery.ts) once. **View** creates
a `Float32Array` per column over Wasm memory for that call only. **Copy**
also takes a JS-owned copy of each column with `slice()`. The receiver
checks every word against a saved reference after stopping the timer and
before returning to Wasm. All output bits matched.

Each process ran 80 warmup and 101 measured rounds, alternating both
producer and delivery order. Times in µs/tile are medians of five process
medians. Packed and Typed include evaluation, packing and delivery.
The delivery column isolates the table construction and JS work for Typed.
Change uses the median of the paired ratios within each run, then the
median across runs. The small Liberty sample is sensitive to timing noise.

| Input | Paint | JS | Columns | Packed | Typed | Typed delivery | Change | Range |
| --- | --- | --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Americana A | Source | View | 19 | 13.46 | 11.62 | 0.79 | −14.2% | −16.8% to −13.4% |
| Americana A | Source | Copy | 19 | 15.29 | 13.58 | 2.54 | −12.7% | −16.1% to −11.3% |
| Americana A | Composite | View | 69 | 202.67 | 186.29 | 2.50 | −9.2% | −9.9% to −9.1% |
| Americana A | Composite | Copy | 69 | 212.33 | 192.08 | 10.71 | −9.2% | −9.7% to −8.7% |
| Americana B | Source | View | 11 | 13.79 | 11.83 | 0.46 | −14.4% | −14.9% to −12.6% |
| Americana B | Source | Copy | 11 | 16.04 | 13.79 | 2.17 | −13.0% | −13.4% to −11.6% |
| Americana B | Composite | View | 93 | 269.67 | 246.92 | 2.71 | −8.7% | −8.9% to −8.6% |
| Americana B | Composite | Copy | 93 | 281.58 | 258.12 | 13.08 | −8.5% | −8.7% to −8.0% |
| Liberty subset A | Source | View | 2 | 5.21 | 5.25 | 0.17 | −3.5% | −21.1% to −3.2% |
| Liberty subset A | Source | Copy | 2 | 5.67 | 5.58 | 0.50 | −2.4% | −20.7% to −2.3% |

Copying 19,720–24,424 bytes to JS adds roughly 8–10 µs to composite
delivery. The paired writer still saves 8.5–9.2% on these two tiles.
This experiment excludes decoding, matching, messaging between workers,
GPU upload and drawing. It cannot predict frame time.

### Reproduce JS delivery

Use the same files as the native comparison and a Node version that runs
TypeScript directly. The script builds the release example for
`wasm32-unknown-unknown` with SIMD enabled.

```sh
for run in 1 2 3 4 5; do
    node benches/paint-delivery.ts "$STYLES/americana.json" "$TILES/14-8803-5377.mvt"
    node benches/paint-delivery.ts "$STYLES/americana.json" "$TILES/14-14554-6452.mvt"
    node benches/paint-delivery.ts "$STYLES/liberty.json" "$TILES/14-8803-5377.mvt"
done
```

### Renderer precision

The experimental `write_paint_rows` accepts borrowed bucket features,
optional state and a fallback canonical tile. A renderer can keep numbers
and premultiplied channels as f64 through width calculations and opacity
multiplication, then round at the existing renderer boundary. The f32
measurements above apply to consumers that already store f32 columns.
The [paint column tests](../../../tests/paint_columns.rs) compare both zoom
endpoints against scans at the original precision and exercise tile-dependent
geometry. Run them with `cargo test --locked --features internal-testing --test paint_columns`.

## Direct VM output

2026-12-22, `4d8f8c8`, same machine, fixtures and toolchain. Both drivers
now also time **Direct**. It takes numbers and premultiplied colors from the
VM for unshared results that need no memoization. This avoids wrapping a
number in `Value` or acquiring a shared color handle. Repeated outputs,
camera values and dictionary hits still use the existing caches. Unsupported
expressions and failed VM guards use tree evaluation and property defaults.
The tests cover invalid and missing values as well as prepared colors.

Run the [native commands](#run-the-comparison) and
[JS commands](#reproduce-js-delivery) at this revision. Both compare the
outputs with Packed bit for bit before timing. Native rotates four paths
and Wasm rotates three producers in each delivery mode. All comparisons
passed. The allocation counts and bytes for Direct matched Typed for
every input. Use the ratios within this run to isolate the effect of
direct writes. The earlier runs used a different binary and fewer paths.

Composite paint time in µs/tile, five process medians with 101 paired
rounds each. Native includes packing. Wasm also includes JS delivery.
Each percentage is the median of five within-process paired changes.

| Tile | Consumer | Packed | Typed | Direct | Direct vs Typed | Range vs Typed | Direct vs Packed |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Americana A | Native | 164.58 | 155.25 | 134.79 | −13.3% | −13.9% to −13.1% | −18.4% |
| Americana B | Native | 216.71 | 203.00 | 174.62 | −14.1% | −14.3% to −13.7% | −19.5% |
| Americana A | JS view | 209.04 | 192.29 | 182.50 | −5.1% | −5.8% to −5.0% | −12.4% |
| Americana B | JS view | 274.63 | 254.04 | 242.13 | −4.9% | −6.0% to −4.8% | −12.2% |
| Americana A | JS copy | 215.83 | 199.58 | 190.38 | −4.9% | −5.4% to −4.8% | −11.9% |
| Americana B | JS copy | 285.46 | 263.54 | 252.42 | −4.6% | −5.9% to −4.6% | −11.7% |

For source paint, Direct saved 6.7–10.7% over Typed on native Americana
and 1.2–2.1% with JS delivery. On the Liberty subset the incremental
change was within 0.1% in all three modes. The Wasm composite savings
over Packed amount to about 25–33 µs on the two Americana tiles.

The [Chicago frame replay](typed-paint-frames/README.md#results) measures
one zoom per draw, including decoding, geometry and CPU drawing. With
f64 columns in both paths, the median change from bypassing `Value`
ranged from −0.16% to +0.06%. The writer remains behind `internal-testing`
pending [measurements with several layers](renderer-cooperation-and-roadmap.md#paint-columns-and-paired-endpoints).

## Reusing a paint scan across buckets

2026-12-22, `f0487a4`, macOS arm64, Rust 1.100.1, native release.
[The multi-tile driver](../../../examples/paint_columns/buckets.rs) groups
nonempty selections by style layer. A bucket here is one layer's matched
rows on one input tile. The driver visits the layers in ID order and each
layer's buckets in the supplied tile order. Both paths include scan setup,
direct evaluation, packing into caller-owned f32 columns, and scan drop.
One creates a `PaintScan` per bucket and the other creates one per layer
within each timed batch. No scan survives between timed batches.

The scan prepares zoom-specific expressions once. It retains scratch space
and dictionary capacity. A change of tag table invalidates dictionary
results. Every write clears the index into previously written rows because
those offsets belong to the previous output buffers. The caller supplies
the selected features, state, fallback tile and destination for each write.
Both paths matched the packed `PropertyScan` reference bit for bit before
timing. Decode, matching, plan construction, grouping, buffer allocation
and drawing are outside the timer.

A is 14/8803/5377 and B is 14/14554/6452. Times in µs per **two-tile batch**
are medians of five process medians, each with 20 warmup and 101 measured
pairs in alternating order. Change uses the median of the paired ratios in
each process followed by the median across processes. Allocations include
reallocations and come from a separate warmed pass.

| Style and order | Paint | Buckets → layers | Per bucket | Per layer | Change | Range | Allocation requests |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Americana A, B | Source | 30 → 20 | 15.67 | 14.67 | −6.12% | −6.20% to −5.93% | 137 → 98 |
| Americana A, B | Composite | 70 → 53 | 299.75 | 295.88 | −2.17% | −2.46% to −0.60% | 1,351 → 1,068 |
| Americana B, A | Source | 30 → 20 | 15.62 | 14.67 | −6.26% | −6.65% to −5.97% | 137 → 96 |
| Americana B, A | Composite | 70 → 53 | 300.79 | 296.62 | −1.84% | −1.88% to −1.65% | 1,351 → 1,113 |
| Liberty subset A, B | Source | 2 → 1 | 7.21 | 6.88 | −5.13% | −5.36% to −4.65% | 25 → 14 |

On Americana, the composite buffers held 44,144 bytes in either order.
Composite allocator traffic fell from 187,758 bytes to 148,688 in A, B
order and 153,806 in B, A order. The allocator test separately checks
that another eight-row write over the same warmed tag table requires
zero allocations. New tables and larger buckets may still grow buffers.

These measurements isolate reuse for a fixed selection. A renderer that
retains features without drawable geometry should pass only the rows it
will consume. Evaluating unused rows can cost more than the setup saved.

### Reproduce scan reuse

Use the [same style and tile directories](#reproduction). The measured
branch commit `f0487a4` is outside the history of `main`. Run from the
current checkout or use `b3faa7b` to check the merged version of #129.
Passing multiple tiles selects the reuse comparison. One tile runs the
packing comparison.

```sh
cargo test --locked --features internal-testing --test paint_columns
cargo test --locked --release --features internal-testing --test allocations warmed_paint_scan -- --nocapture
cargo build --locked --release --features internal-testing --example paint_columns
exe="${CARGO_TARGET_DIR:-target}/release/examples/paint_columns"
a="$TILES/14-8803-5377.mvt"
b="$TILES/14-14554-6452.mvt"
for run in 1 2 3 4 5; do
    "$exe" "$STYLES/americana.json" "$a" "$b"
    "$exe" "$STYLES/americana.json" "$b" "$a"
    "$exe" "$STYLES/liberty.json" "$a" "$b"
done
```
