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
  [state profile](state-update.md#where-the-remaining-time-goes) puts that
  overhead at roughly a third of per-evaluation time, so the expected saving
  is on the order of 10% of property time, around 1% of a whole tile
  evaluation where filtering dominates. Not measured.
- This is the same scale as the P0 numeric result. Bundle P1 with the typed
  output design (one column pair per composite property) rather than as a
  separate API, as already suggested in the P0 discussion.

## Reproduction

```sh
git worktree add --detach /tmp/mlvm-p1 de3cd8d
cp docs/measurements/composite-endpoints.rs /tmp/mlvm-p1/examples/p1zoom.rs
cd /tmp/mlvm-p1
cargo run --release --example p1zoom -- "$STYLES/americana.json" "$TILES/14-14554-6452.mvt"
```

## Typed paint columns and paired endpoints

2026-12-22, macOS arm64, Rust 1.100.1, release build with
`internal-testing` at `3108f8b` on the renderer integration `13ff0a9`.
All three paths include the tag traversal update from #110 (`8ae8791`). See
[paint_columns.rs](../../examples/paint_columns.rs) for the native driver.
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
Keep this interface experimental until measurements cover a renderer's
packing format, Wasm, transfer costs and end-to-end frame time.

### Run the comparison

Use the same style and tile directories as the renderer benchmark.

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
