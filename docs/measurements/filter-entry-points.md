---
type: Measurement
title: "Retained per-layer matches, 2026-12-22"
status: stable
---

# Retained per-layer matches, 2026-12-22

This compares three ways to collect matching feature indices per layer for
the visible members of one filter group. `Matcher` became internal in #128,
and `FilterGroup` builds and caches a `Matcher` for each visible selection.
The [driver](filter-entry-points.rs) checks that all three return the same
number of matches before timing.

- `Matcher`: `Matcher::new(members)` once, then `scan(&env).evaluate_many` per round.
- `FilterGroup`: `CompiledLayers::filter_groups()` once, then one
  `evaluate_many` per round and `Matches::features_for` for each member.
- `filters_only`: `LayerPlan::filters_only(members)` once, then
  `scan(&env).evaluate_many` per round, pushing indices into one `Vec` per layer.

Native arm64 (macOS), Rust 1.100.1 release, branch `refactor/hide-matcher`
at `c7a52cc`. [Americana](filter-batch-factor-budget.md#fixtures-used)
(`sha256 5d465d340be4eee1…`) on [OpenMapTiles tile 14/8803/5374](poi-z14.sha256)
(`sha256 46bb33af4707e964…`). Display zoom 14, no
filter zoom. The table lists source layers with at least one visible grouped layer.
Medians of 101 rounds after 20 warmup rounds, with each method run 20 times
per round in rotating order. Load average was about 50 during the run, so
compare the columns rather than absolute times.

| Source layer | Features | Layers | Matcher | FilterGroup | filters_only |
| --- | ---: | ---: | ---: | ---: | ---: |
| boundary | 2 | 11 | 0.3 µs | 0.3 µs | 0.3 µs |
| landcover | 319 | 2 | 0.9 µs | 0.9 µs | 1.6 µs |
| landuse | 124 | 4 | 0.5 µs | 0.5 µs | 1.1 µs |
| transportation | 476 | 310 | 14.9 µs | 15.0 µs | 85.2 µs |
| water | 2 | 2 | 0.3 µs | 0.3 µs | 0.3 µs |
| waterway | 6 | 2 | 1.3 µs | 1.3 µs | 0.9 µs |
| Total | | | 18.2 µs | 18.4 µs | 89.5 µs |

`FilterGroup` costs the same as a direct `Matcher`. Collecting retained
indices through the `filters_only` visitor costs about 5× more on the
310-layer transportation group. `filters_only` remains the path for filters
that read IDs, coordinates or feature state, which filter groups do not accept.

## Reproduction

Set `TILES` and `STYLES` to the absolute paths of the directories containing
the decoded tile and style identified above. Run from the repository root.

The measured branch commit `c7a52cc` is outside the history of `main`.
The first archive extracts the merged version of #128. The second takes
the two library files affected by #131 from the branch's base, `b902471`.
Together they reproduce the library sources and lockfile used for the table.

```sh
set -eu
work=$(mktemp -d)
git archive ebbd46b | tar -xf - -C "$work"
git archive b902471 src/function.rs src/function_tests.rs | tar -xf - -C "$work"
cp docs/measurements/filter-entry-points.rs "$work/examples/fep.rs"
(cd "$work" && cargo run --locked --release --target-dir target --features internal-testing \
  --example fep -- 14 openmaptiles "$TILES/14-8803-5374.mvt" "$STYLES/americana.json")
```

To measure the current commit, replace both archive commands with
`git archive HEAD | tar -xf - -C "$work"` in a fresh temporary directory.
