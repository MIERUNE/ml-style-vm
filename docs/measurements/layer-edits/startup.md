---
type: Measurement
title: Startup cost of retaining editable layers
status: stable
---

# Startup cost of retaining editable layers

On 2026-12-24 we compared the 0.2 candidate VM at `f201ff7` with the same code plus borrowed serialization in `Definition::new`. Both versions check the depth of each whole declaration, compute its layout fingerprint and retain compact JSON for editing. The change writes the same nine fields in the same order without cloning the values into a temporary map. Both versions build layout groups eagerly. Neither public style uses layer references.

## First Wasm view

We used [ml2drender at ae84d28](https://github.com/MIERUNE/ml2drender/tree/ae84d28) and changed only the local VM dependency. Each time includes a fresh `MapRenderer.init` and a 512 × 512 `renderView` with a precompiled Wasm module and a local resource cache. It measures Node main-thread CPU time on macOS arm64 with Rust 1.100.1 and Node 26.13.0. Network latency, module compilation and subsequent views are outside the timing.

| Style | City | Zoom | Baseline ms | Borrowed ms | Change |
| --- | --- | ---: | ---: | ---: | ---: |
| Americana | Tokyo | 14.125 | 47.36 | 41.56 | −12.23% |
| Americana | Tokyo | 16.125 | 45.26 | 38.93 | −13.98% |
| Americana | Berlin | 14.125 | 42.77 | 36.62 | −14.36% |
| Americana | Berlin | 16.125 | 43.32 | 37.53 | −13.36% |
| Liberty | Tokyo | 14.125 | 12.71 | 12.42 | −2.35% |
| Liberty | Tokyo | 16.125 | 9.20 | 8.90 | −3.28% |
| Liberty | Berlin | 14.125 | 8.40 | 8.11 | −3.42% |
| Liberty | Berlin | 16.125 | 7.64 | 7.43 | −2.77% |

Each entry is the median of six process medians. We alternated the argument order across processes and the build order within each process. Each process discarded two warmups and measured ten rounds per case. Every case improved in all six processes. Changes in the time to hide the background alone were mixed, ranging from −2.59% to +4.21%.

The snapshot supplied 283 of 284 resources for both builds. The driver returned null for the missing response. All 1,152 pairs of RGBA buffers matched, including warmups, both on the first draw and after hiding the background. The renderer grew from 4,911,653 to 4,911,860 bytes raw and went from 1,740,642 to 1,740,630 bytes with `gzip -9 -n`.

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

Use separate disposable VM checkouts of `f201ff7`. Apply the changes to `Cargo.toml`, `Cargo.lock` and `src/style/edits.rs` from this performance change to the second checkout. Set `PROBES` to the absolute path of this directory and `SNAPSHOT` to a local directory containing `styles/americana.json`, `styles/liberty.json` and `cache/`. The styles match [the recorded checksums](../../../benches/styles.sha256). The cached responses are named by URL with each slash replaced by `%2F` and are not bundled with this record.

Build ml2drender twice with `ml2drender-style` in `crates/core/Cargo.toml` pointing to each VM checkout via a path dependency. Run `cargo build -p ml2drender-wasm --target wasm32-unknown-unknown --profile wasm` at each renderer root. Set `BASE` and `CHANGED` to the two `target/wasm32-unknown-unknown/wasm/ml2drender_wasm.wasm` paths and `RENDER` to the renderer checkout with its JS dependencies installed. The [first-view driver](first-view.mjs) checks both images on every round.

```sh
for pair in 1 2 3; do
  node "$PROBES/first-view.mjs" "$RENDER" "$SNAPSHOT" "$BASE" "$CHANGED"
  node "$PROBES/first-view.mjs" "$RENDER" "$SNAPSHOT" "$CHANGED" "$BASE"
done
```

For the allocation probe, copy [edit_probe.rs](edit_probe.rs) and [edit_probe.ts](edit_probe.ts) into each VM checkout and register the bench once. Run the last two commands in each checkout six times, alternating which checkout runs first.

```sh
cp "$PROBES/edit_probe.rs" "$PROBES/edit_probe.ts" benches/
printf '\n[[bench]]\nname = "edit_probe"\nharness = false\n' >> Cargo.toml
node benches/edit_probe.ts "$SNAPSHOT/styles/americana.json" "$SNAPSHOT/styles/liberty.json"
cargo bench --locked --bench edit_probe -- "$SNAPSHOT/styles/americana.json" "$SNAPSHOT/styles/liberty.json"
```

Each line gives the input length, metric index and median of 25 samples after five warmups. Indices 0 and 1 give initialization and the first zoom edit in milliseconds. Indices 2 and 3 give live bytes before and after that edit. Take the median across processes for each metric.
