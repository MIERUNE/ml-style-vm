---
type: Issue
title: "VM performance and diagnostics"
status: draft
---

# VM performance and diagnostics

Use [execution paths](../benchmarks.md#inspect-a-styles-execution-paths)
to find candidate expressions, then check [runtime counters](../measurements/vm-profile/README.md#what-the-counters-measure)
on actual features. A camera-only expression can stay on the tree and run
just once per layer. A compiled expression can still fail a runtime guard.

## Open experiments

| Question | What to compare |
| --- | --- |
| Can diagnostics explain a missed optimization within a compiled program? | Count cases such as a failed `Ranges` attempt that still emits ordinary bytecode. Keep these separate from tree fallbacks. |
| Does pre-evaluating a dictionary pay off? | Evaluate single-key predicates or `match` once per distinct `TagTable` value. Compare with per-feature evaluation on dense, sparse and low-cardinality tiles. |
| Would a deterministic instruction count help CI? | Compare a Linux Callgrind run with [VM work counts](../measurements/tile-replay.md#reading-the-results) and paired wall-clock timings for small changes. |
| Where does a second dispatch key help? | Measure [large filter groups](perf-hardening-formalization.md#filter-performance) independently of the shared two-key scan below. |

Require bit-for-bit agreement with current `FilterPlan` and `PropertyPlan`
outputs on both tagged and object inputs. Check repeated runs for variance
and keep diagnostic work out of ordinary builds.

### Thresholds to remeasure

- The [matcher](../../src/style/batch/matcher.rs) and [bulk filter plan](../../src/compiler/fused/plan/many.rs)
  now allow 16 keys. The [grouped layer scan](../../src/style/batch/grouped.rs)
  allows 15. An earlier change from 12 to 16 saved 3–5% on a 197-layer
  style whose transportation filters read 13 keys. Recheck dense tiles,
  Wasm size and stack use with the current paths.
- The grouped prefix skips plans with fewer than eight layers. Compare
  the setup cost with the savings from repeated tags in groups of two to
  seven layers. Include small GeoJSON batches without a `TagTable`. The
  reported 0.1–0.2 ms slowdown on neighboring tiles remains unconfirmed.
- The matcher skips tag dispatch below 32 features and on native builds with exactly two dispatch keys. The [Wasm comparison](../measurements/renderer.md#matcher-dispatch-comparison-2026-12-20) found no consistent speedup across three workloads. Measure how often the path runs on sparse and dense tiles before changing either threshold.

## Results that inform these experiments

### Dictionary-coded filter groups

The [12-tile comparison](../measurements/columnar-filters.md) covers small multi-key groups and numeric ranges in the Matcher. Check first visits to new tiles, size-sensitive builds and high-cardinality datasets before extending this strategy to other scans. The paint grouping threshold remains independent.

The [alternating-zoom experiment](../measurements/columnar-filters.md#changing-display-zoom) reduced scan time on Americana when the same layers remained visible and filter zoom stayed fixed. Frame times varied in both directions. Revisit the cache key if a host spends substantial frame time repeating those scans. Buffer reuse alone showed no consistent timing benefit.

### Two-key scan and normalized cache

The [real-tile profile](../measurements/filter-profile.md) identified POI
as the Americana hotspot with persistent groups. The [two-tile experiment](../measurements/poi.md)
led to a [129-tile trial](../measurements/poi-traversal.md#integrated-results).
With stable slots and visibility included, the shared two-key scan reduced
total filter time by 9.2% on native and 17.8% on Wasm.

The [renderer follow-up](../measurements/vm-profile/README.md#two-key-scan-and-renderer)
used the scan on six of 21 frames. Its 8 KiB temporary table produced no
measurable rendering gain. The [normalized two-input cache](../measurements/vm-profile/README.md#normalized-two-input-cache)
saved 12% of VM calls but only 2.1% of instructions across 129 tiles.
Both remain experimental. Revisit the cache if an expensive fused program
frequently sees the same inputs. For Liberty, investigate transportation.

### Completed work

| Change | Evidence |
| --- | --- |
| Skip redundant label normalization through lazy bindings and constant matches | [Multilingual labels](../measurements/let-split-text-field.md#shared-splits-in-multilingual-labels) reduced Americana property time by 8.6% with no consistent frame time improvement. |
| Count property scans, tree evaluations and row cache rejections | [Scan reuse](../measurements/renderer.md#reusing-property-scans-across-tiles) attributes most of the Liberty and Positron property gap to per-tile scans. No further property work is planned. |
| Report initial and zoom-specific backends and the first recorded reason for tree evaluation | [VM diagnostics](../measurements/vm-profile/README.md) |
| Compile migrated `typeof` membership tests and share multi-label `match` arms | [Fallback census](../measurements/vm-fallback-census.md) identified the cases. Compiled Bright filters rose from 52 to 92 of 92 and compiled Americana paint sites from 651 to 715. |
| Allow a larger budget before factoring shared tests | [Batch budget](../measurements/filter-batch-factor-budget.md) records the reduction from 1,398 to 594 VM calls on Americana transportation. |
| Dispatch equality filters in one tag scan and borrow inputs through the fallback | [Matcher tests](../../tests/matcher.rs) and [allocation and replay checks](../measurements/tile-replay.md#borrowed-matcher-inputs) |
| Replay the JS filter oracle and recover integration seeds | [Filter results](../development.md#filter-results) and [fuzz seeds](../measurements/fuzz-seeds.md) |
