---
type: Measurement
title: Dictionary pruning after filter dispatch on 12 OpenMapTiles tiles
status: stable
---

# Dictionary pruning after filter dispatch on 12 OpenMapTiles tiles

On 2026-12-23, we profiled the first native Matcher scan on revision `0f1f175` with Rust 1.100.1 on macOS arm64. Each row sums work across 12 z14 tiles. The source-layer rows are subsets of the Americana total. The tiles differ from the two in the [earlier profile](filter-profile.md).

| Workload | Rejected candidate slots / visited | Entirely rejected batches / successful batches | Instructions in those batches / VM instructions |
|---|---:|---:|---:|
| Americana | 73,955 / 188,325 | 2,996 / 16,587 | 17,426 / 202,506 |
| Americana transportation | 66,571 / 174,562 | 840 / 11,491 | 4,294 / 177,100 |
| Americana place | 6,660 / 6,660 | 1,665 / 1,665 | 11,655 / 11,655 |
| Americana poi | 487 / 5,354 | 487 / 2,677 | 1,461 / 8,031 |
| Liberty | 1,609 / 9,353 | 0 / 1,000 | 0 / 9,620 |

The probe visits the candidates selected by the existing dispatcher and preserves normal evaluation. It excludes host callbacks. At the exact filter zoom, a finite property constraint rules out a slot if it disallows null and the key is absent or none of its allowed values occur anywhere in the layer dictionary. Key absence alone accounted for 0 slots on Americana and 249 on Liberty. Searching the raw tag pairs for the same key and value ruled out no additional slots on either style. This result covers finite constraints only.

All rejected candidates belonged to successful fused batches. To attribute instructions we read the VM counter before and after each batch and count the difference only when every slot was ruled out. On Americana, 39.3% of candidate visits were impossible, but skipping whole batches would remove only 8.6% of recorded instructions. The share was 2.4% on transportation. These counts omit the cost of checking dictionaries, preparing inputs and writing results. They do not predict frame time or the savings from recompiling partly rejected batches. The harness verified ordered matches against scalar evaluation and a repeated scan. No rejected slot matched.

## Instruction mix

Summing `Equal`, `EqualAccept`, `InSet` and `InSetAccept` in the same `Profile.opcodes` rows for `transportation` gives 5,139 of 5,746 instructions (89.4%) on Liberty and 58,816 of 177,100 (33.2%) on Americana. These counts include comparisons on different inputs and paths. They do not measure how many comparisons can execute together or what fraction of time they take.

## Overzoom and shared filter groups

A separate host experiment on 2026-12-26 used ml-style-vm 0.2.0 and ml2drender `a31f747`. It checked constraints before a shared `FilterGroup` scan. The renderer records the replay and the experimental patch in `docs/measurements/glyph-waterfall.md` at `e84396b`. The candidate slots and fused batches above are internal to the matcher, so their counts cannot be compared directly with host layer and tile pairs.

An overzoomed child can inherit a parent dictionary containing values found only outside that child. Values also span keys within the source layer. When a finite constraint disallows missing values, absence of the key or of every allowed value can prove emptiness. Presence alone cannot prove a match. Use `Matches::features_for()` when the group has already run.

On 144 Tokyo z16 children of nine z14 tiles, the exact-zoom check ruled out 14,892 of 51,253 Americana layer and tile pairs but only 32 of 1,321 entire groups. None of 1,152 arrow pairs could be excluded, although the first arrow filter matched nothing on 100 children. A separate replay of the central 16 children with a zoom-independent check saved 36 group evaluations but only 69 of 26,413 input rows. Early painting stopped at the same layer in every pair.

Keep this distinction when evaluating a matcher change. Measure the work removed from surviving batches, the input rows avoided and the cost of testing the dictionary. The host experiment found no reason to add a new pruning API for this workload. Specializing partially rejected batches inside the VM remains unmeasured.

## Reproduction

Apply [the diagnostic patch](filter-dictionary.patch) to a separate checkout of `0f1f175`. Use the two style snapshots in `benches/styles.sha256`. Set `CACHE` to the directory of decoded OpenFreeMap planet response bodies for snapshot `20261220_080001_pt`, with URL separators encoded as `%2F`. The Berlin inputs cover x 8802–8803 and y 5374–5376. The Tokyo inputs cover x 14549–14550 and y 6451–6453.

```sh
set -e
for tile in "$CACHE"/*20261220_080001_pt%2F14%2F{8802,8803}%2F{5374,5375,5376}.pbf \
            "$CACHE"/*20261220_080001_pt%2F14%2F{14549,14550}%2F{6451,6452,6453}.pbf
do
    cargo bench --locked --profile dev --bench filters --features internal-filter-profile -- \
        --mvt 14 openmaptiles "$tile" "$STYLES/americana.json" "$STYLES/liberty.json"
done
```

Sum the `Profile` rows per style and source layer. The three numerators are `absent_key + absent_value`, `dead_batches` and `dead_instructions`. The denominators are `candidates`, `batches` and `instructions`. The extra count from scanning pairs is `absent_pair_only`. Use the patch for counts only, as it repeats constraint analysis on each visit.
