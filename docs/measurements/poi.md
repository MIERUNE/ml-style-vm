---
type: Measurement
title: "Americana POI filter experiment, 2026-12-20"
status: stable
---

# Americana POI filter experiment, 2026-12-20

Native macOS arm64, Rust 1.100.1, release LTO, 7b893b4 plus this benchmark. A and B are [the renderer fixtures](https://github.com/MIERUNE/ml-style-vm/blob/833b0280710a728a5d7ed1e4e47be3052ca1dd3f/docs/render/integration/renderer.md) at 14/8803/5377 and 14/14554/6452. The trial is confined to the benchmark.

## Decision

Prototype a general shared tag scan for small filter sets with one or two
known attribute keys. Keep the existing scalar path on unsupported inputs.
Check high-cardinality dictionaries, duplicate keys, invalid indices,
cache collisions, zoom changes and Wasm performance before adoption.
The POI-specific control clears the provisional 30% POI and 15% overall
filter thresholds on both tiles. It assumes three fixed filters, a validated
single dictionary with fewer than 65535 values and a fixed zoom. General
dispatch and result mapping could consume some of those savings.

## Isolated work

| Tile | Features | Unique class/subclass pairs | Pairs containing ; in subclass | Build pair keys μs | Read both attributes μs | Evaluate poi predicate μs |
|---|---:|---:|---:|---:|---:|---:|
| A | 2350 | 124 | 1 | 13.90 | 1.31 | 11.41 |
| B | 882 | 97 | 0 | 6.54 | 1.21 | 8.89 |

Key extraction scans every feature with prebound key slots. Lookup and
predicate probes each visit one representative per distinct pair. The
interpreted predicate includes its own property reads. These overlapping
microbenchmarks do not add up to a breakdown of elapsed time.

The existing at/split path already returns undelimited text directly.
The [trial patch](poi-first.patch) keeps the part limit check and avoids
materializing trailing parts for index zero and a nonempty delimiter.
An exploratory three-process run before adding equality guards measured
11.68 / 8.80 μs for the predicate on A / B and 12.84 / 10.09 μs with
the patch. Other probes slowed too. This provides no evidence of a win
and cannot establish a regression. The patch stays out of the library.

## Shared dictionary scan

The baseline keeps a FilterGroup and uses the existing separate equality
dispatch and residual two-key cache. The combined control reads class and
subclass together once, caching a three-bit result per pair in a 1024-entry
direct-mapped table. Collisions replace the entry after full key comparison.
The guarded control additionally checks required string equalities against
dictionary values on a miss. An exact hit suffices. A non-exact hit still
runs the full filter. Both controls build their key mapping and cache each
call, skip empty masks and produce three ordered feature lists. Each
list is checked against scalar evaluation, as are the regular group results.

| Tile | Group μs | Combined μs | Guarded μs | POI reduction | All groups μs | With guarded POI μs | Total reduction |
|---|---:|---:|---:|---:|---:|---:|---:|
| A | 41.05 | 31.74 | 23.86 | 41.9% | 62.95 | 46.38 | 26.3% |
| B | 26.50 | 22.21 | 15.76 | 40.5% | 55.18 | 43.68 | 20.8% |

Medians of three independent processes. Each process takes the median
of five rotations of the five variants, each with 20 warmups then 61
samples of 16 passes. Guarded times ranged from 23.76 to 24.26 μs on A
and 15.55 to 15.78 μs on B. The all-group controls time all other visible
filter groups once followed by POI, including destruction of results.
Use the POI lines (all and trial) for this comparison. Each isolated
control repeats one decoded tile with warm plans. The separate sum line
still reports [alternating A/B](filter-profile.md). Neither includes
MVT decoding, paint, layout or drawing.

## Reproduction

Set `STYLES` and `TILES` as in the [renderer measurements](https://github.com/MIERUNE/ml-style-vm/blob/833b0280710a728a5d7ed1e4e47be3052ca1dd3f/docs/render/integration/renderer.md#reproduction). The [current filter benchmark](filter-profile.md#reproduction) and the [matcher property tests](../../tests/matcher_properties.rs) require `internal-testing`.

```sh
for pass in 1 2 3; do
    cargo bench --locked --bench filters --features internal-testing -- --pair-poi 14 openmaptiles \
        "$TILES/14-8803-5377.mvt" "$TILES/14-14554-6452.mvt" "$STYLES/americana.json"
done
cargo test --locked --features internal-testing --test limits --test matcher_properties
```

For the original split trial, use a disposable checkout of `6a1eeeb`,
apply the [split patch](poi-first.patch) with
`git apply docs/measurements/poi-first.patch` and repeat the commands.
The generated matcher checks cover exact and necessary equality implications
and conservative pruning on objects and two dictionary orderings. The
split tests exercise Unicode and the maximum parts boundary.
