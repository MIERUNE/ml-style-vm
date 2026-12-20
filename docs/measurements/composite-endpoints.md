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

Counts differ slightly from the boundary measurement on
branch `perf/poi-filter-profile` (`boundary.md`: 617 properties,
1,523 / 1,955 pairs), which selects only number, color and formatted types
and counts composite layout too).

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
