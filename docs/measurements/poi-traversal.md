---
type: Measurement
title: "Shared filter scan across tiles, 2026-12-20"
status: stable
---

# Shared filter scan across tiles, 2026-12-20

Baseline 6a1eeeb. Follow-up to the [two-tile control](poi.md).
See the [integrated results](#integrated-results) for the decision.
Scope covers a benchmark-only scan for short, property-only plans,
Native and Wasm, with fresh dictionary bindings and persistent groups.

## Workload

[Ordered SHA-256 manifest](poi-z14.sha256), 129 uncompressed tiles,
30,028,585 bytes. Sort by filename as listed, with 65 tiles in the
145xx region and 64 in the 88xx region. Keep the filters compiled
throughout each traversal. Evaluate display and filter zoom 14. Exclude
decoding and JS transfer. This is a filter benchmark on cached fixtures.

## First pass

The same plan was eligible on three Americana groups. POI had 216,176
features across 128 tiles with 4,322 ordered hits. Native landuse
(4 rules on class) and landcover (2 on subclass) both regressed in the
initial unrestricted trial. Keep one-key groups as negative controls.
An early fallback after eight distinct inputs also skipped a repeat-heavy
64-value cycle. Recheck the policy on both targets before adopting it.

## Controls

The traversal benchmark selects visible, grouped slots from CompiledLayers.
It derives one or two property names and required string comparisons from
filter_inputs and filter_equality for groups of two to four unique slots.
The trial excludes inputs beyond feature properties and zoom. It rebuilds
a key map and 1024-entry direct-mapped decision cache for each dictionary,
retaining the last valid tag and using zero for absent keys. An equality
miss rules out a predicate. Only an exact equality hit can accept it directly.

- Base uses the existing persistent FilterGroup.
- Raw uses the trial whenever the dictionary fits. Unsupported cases
  use the baseline. A mixed dictionary abandons the trial entirely.
- Sampled also falls back below 32 features, after eight distinct
  initial pairs or more than 24 misses in the first 32.
- All traverses tiles in manifest order and visible filter groups in style
  order, substituting only the POI group. It includes tiles without POI.
  Per-group averages use tiles containing that source layer.

Outputs are checked against ordered scalar hits before timing. A separate
4096-row check covers duplicate names, missing and null, invalid indices,
collisions, a change of dictionary and filter zoom 13/14. Synthetic timing
controls cycle through 4 to 4096 unknown class strings with missing subclass.
They probe reuse and fallback overhead for misses, not dense matches.

## Reproduction

Use the [Americana snapshot](https://github.com/MIERUNE/ml-style-vm/blob/833b0280710a728a5d7ed1e4e47be3052ca1dd3f/docs/render/integration/renderer.md) and uncompressed files named as in the manifest. On macOS arm64 with Rust 1.100.1 and Node 26.13.0:

```bash
manifest="$PWD/docs/measurements/poi-z14.sha256"
(cd "$TILES" && shasum -a 256 -c "$manifest") || exit 1
tiles=()
while read -r digest file; do tiles+=("$TILES/$file"); done < "$manifest"
for i in 1 2 3; do
    cargo bench --offline --locked --bench traversal -- "$STYLES/americana.json" "${tiles[@]}"
    node benches/traversal.ts "$STYLES/americana.json" "${tiles[@]}"
done
```

Node builds the SIMD Wasm variant. Each process rotates the three modes,
discards 15 warmups and reports median microseconds per tile over 33 passes
of the whole input. All passes reuse decoded data.

## Americana, three processes per target

Time columns are medians across processes in μs/tile. Reduction is the
median of the three within-process raw reductions, followed by the range.
Independent medians need not divide to the reported percentages.

| Target | Group | Base | Raw | Sampled | Raw reduction (range) |
|---|---|---:|---:|---:|---:|
| Native | poi | 56.499 | 42.888 | 43.603 | 23.0% (22.5–24.1%) |
| Native | all | 100.683 | 86.096 | 86.476 | 12.7% (7.0–15.9%) |
| Wasm SIMD | poi | 65.441 | 42.317 | 43.064 | 36.1% (35.3–63.0%) |
| Wasm SIMD | all | 115.883 | 93.327 | 93.101 | 19.5% (18.7–22.2%) |

Native misses both provisional targets from the two-tile experiment.
Wasm clears both on these fixtures, with a noisy first baseline for POI
(127.241 μs versus 60.093 and 65.441). All-group times are independently
measured. The sampled mode fell back on seven POI tiles. Sampling missed
the 64-value cycle after eight initial distinct pairs, taking 106.542 μs
native versus 13.750 for raw. Even all-distinct miss-heavy inputs favored
raw here. Cardinality alone is a weak basis for choosing this path.

## Scope of an implementation

[All process medians](poi-traversal.csv) include two artificial styles
on exactly the same 216,176 POIs. For reproduction substitute
`benches/support/poi-controls.json` (equality) or
`benches/support/poi-dense.json` (dense) for Americana in both commands.

| Style and group | Hits | Native base → raw μs | Wasm base → raw μs |
|---|---:|---:|---:|
| Americana landuse | 7632 | 0.652 → 1.217 | 0.695 → 1.430 |
| Americana landcover | 5516 | 0.985 → 3.791 | 0.970 → 1.601 |
| Equality POI | 12926 | 41.767 → 26.366 | 55.674 → 22.302 |
| Dense POI | 436920 | 39.383 → 35.761 | 45.683 → 36.658 |

The equality control has three exact string predicates across two keys.
The dense control replaces two predicates with presence checks. Median
reductions fell from 37.2% to 9.2% native and from 60.4% to 19.8% Wasm.
Predicate type changed as well as hit density, so this comparison does
not isolate output cost. Gains on equality alone show that an interpreted
split expression is unnecessary for a win.

Keep one-key dispatch unchanged. The integration experiment below attaches a
two-key plan to Matcher::new and route it before dispatch_tags. It includes
the costs of stable result slots, eligibility checks, worker setup and
mixed-input fallback. This trial returns compact per-rule lists and
checks them against real slots, but does not build a full Matches or pay
for Group::visible on the trial path. No production path changed.

## Integration check

The [experimental patch](poi-integrated.patch) targets the matcher at
`01e6564`. In a disposable checkout of that revision, run
`git apply docs/measurements/poi-integrated.patch` and repeat the
[traversal commands](#reproduction). The patch adds a thread-local mode
switch and a field to `Matcher` for this `std`-only experiment. The
standalone benchmark runs without the patch.

The patched comparison sends all three timed variants through
FilterGroup::evaluate_many. A two-key plan builds at Matcher construction,
deduplicates identical result slots, binds filter zoom and writes full
Matches including empty hidden slots. Unsupported groups and dictionaries
use existing code. Base disables the extra scan in the same binary.
The initial compilation and the memory cost of keeping both plans are
outside the steady-state timing.

### Integrated results

Use rows labeled integrated in the CSV. Same corpus, process count
and reporting method. These are the more representative numbers for
API decisions. Compare modes within each binary. Different baseline
times between builds prevent attributing a precise cost to slot mapping.

| Target | Group | Base μs | Raw μs | Sampled μs | Raw reduction (range) |
|---|---|---:|---:|---:|---:|
| Native | poi | 48.232 | 40.437 | 40.948 | 16.3% (16.1–16.5%) |
| Native | all | 89.031 | 80.866 | 80.716 | 9.2% (9.0–10.1%) |
| Wasm SIMD | poi | 61.053 | 41.298 | 42.082 | 32.9% (32.4–33.3%) |
| Wasm SIMD | all | 109.963 | 90.359 | 91.008 | 17.8% (17.7–18.0%) |

Both integrated modes checked every eligible visible slot against the
baseline, which was checked against scalar evaluation. The 47 native
tests passed on the patched revision, including `poi_slots`, a test added by
the patch for zoom overrides, hidden and duplicated slots, and a mid-batch
dictionary change.

```sh
cargo test --offline --locked --test matcher --test matcher_properties \
    --test filter_many --test filter_plan --test poi_slots
```

### Recommendation

The [2026-12-22 renderer follow-up](vm-profile/README.md#two-key-scan-and-renderer)
tested the borrowed-input version. It confirms the decision below for
the Americana pan and zoom path.

Keep the general default unchanged. Wasm clears both provisional targets
in the warm traversal, native clears neither. Test mixed renderer batches
and worker memory before deciding whether to enable a two-key path.
The 1024-entry table uses 8192 bytes of element storage per active scan
on these builds. It is temporary. The trial still builds the ordinary
matcher and retains extra expression references.

One standalone pass on the [Liberty snapshot](https://github.com/MIERUNE/ml-style-vm/blob/833b0280710a728a5d7ed1e4e47be3052ca1dd3f/docs/render/integration/renderer.md) found only waterway eligible (104 tiles, 915 features, 915 hits). Sampling fell back on 102 tiles. Liberty's transportation group remains outside this path.
