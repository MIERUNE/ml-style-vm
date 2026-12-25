---
type: Measurement
title: Startup cost of retaining editable layers
status: stable
---

# Startup cost of retaining editable layers

On 2026-12-24 we compared the 0.2 candidate VM at `f201ff7` with the same code plus borrowed serialization in `Definition::new`. Both versions check the depth of each whole declaration, compute its layout fingerprint and retain compact JSON for editing. The change writes the same nine fields in the same order without cloning the values into a temporary map. Both versions build layout groups eagerly. Neither public style uses layer references.

## First Wasm view

In [ml2drender’s first-view comparison](https://github.com/MIERUNE/ml2drender/blob/main/docs/measurements/integration/vm-replays/README.md#first-wasm-view), initial views improved by 12–14% on Americana and 2–3% on Liberty. All 1,152 RGBA pairs matched.

## VM initialization

The separate allocator probe times JSON decoding and `Style::parse_lenient_with_editor` together. It counts requested live bytes above the pre-parse baseline and excludes the input buffer, allocator overhead and unused Wasm pages. The probe adds overhead, so these timings cannot be subtracted directly from the frame measurements.

| Target and style | Baseline ms | Borrowed ms | Live bytes after parsing, both builds | First zoom edit µs, baseline → borrowed |
| --- | ---: | ---: | ---: | ---: |
| Wasm Americana | 18.719 | 14.908 | 2,864,767 | 21.95 → 18.75 |
| Wasm Liberty | 0.885 | 0.729 | 266,498 | 4.70 → 4.40 |
| Native Americana | 16.738 | 13.302 | 3,993,507 | 11.85 → 10.95 |
| Native Liberty | 0.700 | 0.563 | 409,674 | 2.95 → 2.50 |

Live bytes also matched after the first zoom edit. Earlier experiments retaining all parsed JSON until the first edit increased retained memory substantially. The compact representation avoids that trade-off.

## What deferring work cost

Earlier experiments on `0f1f175` explored three ways to postpone editor setup. These measurements predate the 0.2 comparison above. The [0.2 editor](../../../src/style/edits.rs) serializes individual declarations by reference and builds the layout group index at load time.

- **Keep the parsed JSON.** Deferring serialization and indexing until the first edit brought Americana startup to 13.11 ms on Wasm, but kept 16,275,132 requested bytes live and made the first zoom edit take 10.73 ms. In the same experiment, immediate serialization by reference took 19.06 ms, retained 2,864,767 bytes and handled the edit in 0.037 ms.
- **Keep one compact buffer.** The editor serialized editable fields into one shared string and recorded each layer's end offset and layout fingerprint. The first nonempty edit split the string into per-layer definitions and indexed the groups. For Americana this saved 39,244 live bytes after parsing but raised the native first-edit peak by 1,145,508 bytes while both representations were live.
- **Defer only the group index.** A third variant kept per-layer strings and borrowed inherited fields directly from parent layers. Against immediate borrowed serialization, Wasm startup changed from 15.661 to 15.694 ms on Americana and from 0.753 to 0.743 ms on Liberty. The first zoom edit went from 25.6 to 42.2 µs and from 5.0 to 8.5 µs respectively. Neither style exercised inheritance. A synthetic style with 352 `ref` children improved from 1.371 to 1.038 ms, so that result cannot be attributed to deferred indexing alone.

### Native heap with one compact buffer

The following comparison uses the original `0f1f175` editor as the baseline. The deferred variant also borrowed fields during serialization. Values are requested live bytes above the pre-parse baseline. The clone column measures only the extra editor, which was dropped before editing. Removing an absent state declaration triggered the first nonempty batch without changing the style.

| Style | Build | Parse peak | After parse | Clone | First edit peak | After edit |
| --- | --- | ---: | ---: | ---: | ---: | ---: |
| Americana, 384 layers | Original | 25,700,418 | 3,993,507 | 41,424 | 3,994,491 | 3,993,507 |
| Americana | One buffer | 25,661,110 | 3,954,263 | 12,232 | 5,139,999 | 3,993,507 |
| Liberty, 111 layers | Original | 1,071,582 | 409,674 | 10,781 | 410,658 | 409,674 |
| Liberty | One buffer | 1,061,366 | 399,522 | 2,997 | 454,330 | 409,674 |

## Reproduction

Use separate disposable VM checkouts of `f201ff7`. Apply the changes to `Cargo.toml`, `Cargo.lock` and `src/style/edits.rs` from `5d89139` to the second checkout. Set `PROBES` to the absolute path of this directory and `SNAPSHOT` to a directory containing `styles/americana.json` and `styles/liberty.json` matching [the recorded checksums](../../../benches/styles.sha256).

For the allocation probe, copy [edit_probe.rs](edit_probe.rs) and [edit_probe.ts](edit_probe.ts) into each VM checkout and register the bench once. Run the last two commands in each checkout six times, alternating which checkout runs first.

```sh
cp "$PROBES/edit_probe.rs" "$PROBES/edit_probe.ts" benches/
printf '\n[[bench]]\nname = "edit_probe"\nharness = false\n' >> Cargo.toml
node benches/edit_probe.ts "$SNAPSHOT/styles/americana.json" "$SNAPSHOT/styles/liberty.json"
cargo bench --locked --bench edit_probe -- "$SNAPSHOT/styles/americana.json" "$SNAPSHOT/styles/liberty.json"
```

Each line gives the input length, metric index and median of 25 samples after five warmups. Indices 0 and 1 give initialization and the first zoom edit in milliseconds. Indices 2 and 3 give live bytes before and after that edit. Take the median across processes for each metric.

### Reconstructing the earlier experiments

The commands above measure the released serialization change. The earlier prototypes require local changes to `0f1f175`. Use the same style snapshots and change the probe's `set_zoom_range` call to `set_layer_zoom_range` for this older API.

- For the original Wasm comparison, rotate the parsed, borrowed and baseline builds over six fresh processes on macOS arm64 with Rust 1.100.1, Node 24.22.1 and SIMD enabled. In the borrowed build serialize the nine stored fields directly in `STORED_FIELDS` order. In the parsed build retain the editable JSON without extensions until the first edit.
- For group indexing, alternate the borrowed and deferred builds over 12 pairs of fresh Node processes, using the same warmup and sample counts. In the deferred build read inherited fields directly from the parent and build the fingerprint-to-members index on the first nonempty batch. The synthetic input had 32 line layers, each with 11 direct `ref` children that set different line widths.

For the native peak comparison, track the maximum live allocation count in bytes during parsing and reset the peak to the current live bytes before applying the first edit. Keep both the parsed style and the editor alive, clone and drop the editor once, then remove a state declaration whose key is absent. Exclude the input string and allocator overhead. This measures the transient cost of splitting the compact buffer separately from the memory retained after editing.
