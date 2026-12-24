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
