---
type: Measurement
title: Wasm size and editor startup
status: stable
---

# Wasm size and editor startup

Measured on 2026-12-29 on macOS arm64 with Rust 1.100.1 and Node 26.13.0. The baseline was `91c4ee9` and the candidate was `bd03cdb`. Both builds used SIMD128, the same features and speed optimization. The change avoids sorting temporary vectors when building maps, shares JSON hashing, keeps diagnostic construction out of line on Wasm and serializes inherited layer fields directly from their source declarations.

## Linked size

All sizes are bytes after removing custom sections. The last column uses macOS `gzip -cn9`. Each row measures a complete module. Link-time optimization and the host's choice of entry points affect the savings.

| Module | Before | After | gzip before | gzip after | gzip delta |
| --- | ---: | ---: | ---: | ---: | ---: |
| VM styles benchmark | 1,502,833 | 1,465,685 | 534,113 | 522,640 | −11,473 |
| Validation and editor probe | 1,303,282 | 1,241,354 | 473,731 | 452,114 | −21,617 |
| ml2drender at `89af569` | 5,088,329 | 5,031,940 | 1,867,845 | 1,847,555 | −20,290 |

In the renderer, switching four map constructions to direct insertion saved 7,144 compressed bytes. Keeping validation diagnostics out of line saved another 3,966 bytes. Using the VM's existing JSON hash for legacy stop labels and zoom bounds saved a further 4,484 bytes while preserving the original equality checks. The last 4,696 bytes came from the remaining changes together. These differences depend on the order of the builds in this series.

## Startup

The [Rust probe](init_probe.rs) parses JSON bytes and either validates the style or calls `Style::parse_lenient_with_editor`. The [Node driver](init-probe.mjs) copies input once, warms up for ten pairs and takes 51 paired thread CPU samples of three calls each. The table gives the median of six process medians with module order reversed in three processes. Negative values mean less CPU time. Small differences varied across processes.

| Input | Validation | Editor initialization |
| --- | ---: | ---: |
| Bright v9, 99 layers including 27 references | −1.8% | −2.8% |
| 256 lines and 256 references | −5.0% | −13.4% |
| 512 layers reading global state | 0.0% | −0.5% |

Direct insertion into a tree for reference lookup slowed the reference-heavy case. The final lookup uses the VM's hash map, allocated only for styles with references. It resolves the last definition for duplicate IDs and leaves declaration order to the layer list. Ordered maps are still used for state readers and source-layer ID mappings.

## Reproduction

Use fresh directories for both VM revisions. In each directory copy the same probe into `examples/init_probe.rs` and build the two modules.

```sh
RUSTFLAGS='-C target-feature=+simd128' cargo build --locked --release --target wasm32-unknown-unknown --bench styles --example init_probe
```

Find `styles-*.wasm` and `examples/init_probe.wasm` under `target/wasm32-unknown-unknown/release`. Strip all custom sections before measuring file length and gzip size. Pass the two probe files to the driver and repeat with their order reversed.

```sh
node docs/measurements/layer-edits/init-probe.mjs "$BRIGHT_V9_JSON" "$BASE_PROBE" "$HEAD_PROBE"
```

For the renderer comparison, use the same renderer checkout and set `VM` to each VM directory in turn. Both builds used a local Cargo patch, so the baseline can differ slightly from a registry build. The renderer's wasm profile uses fat LTO and one codegen unit.

```sh
RUSTFLAGS='-C target-feature=+simd128' cargo rustc -p ml2drender-wasm --target wasm32-unknown-unknown --profile wasm --config "patch.crates-io.ml-style-vm.path='$VM'" -- -C link-arg=--compress-relocations -C link-arg=--keep-section=name
```

## Renderer checks

Both orders of the paired benchmark reported identical RGBA for all ten selected cases. Bright z14–17 over 340 XYZ tiles took 0.0% and 0.3% less CPU time in the two runs (nine pairs each). The 20-tile test that creates a new renderer per tile changed by +0.4% and −0.1%. For single views, one of the 31-pair runs showed a 7.9% slowdown on Bright z14. Four more processes with 51 pairs each and alternating module order gave −1.5% to +1.6% for that view and −1.4% to +1.1% for 10,000 GeoJSON labels. All percentages use the baseline as denominator. The machine ran other workloads, so these measurements cannot rule out a small regression.

Run from the renderer directory with its public render fixtures available. Swap the two module arguments to reverse the comparison, and take the reciprocal of the resulting ratio.

```sh
node scripts/bench.ts "base=.:$BASE" "head=.:$HEAD" --paired --thread-cpu --retry-samples 0 --report-only --samples 31 --filter '^bright z14$|^bright z14, cold start|^bright z15$|^bright z16.5 bearing 17°$|^GeoJSON 10k labels$|^GeoJSON lines, 8 layers$|^GeoJSON 1024 icons$|340 XYZ|20 XYZ'
node scripts/bench.ts "base=.:$BASE" "head=.:$HEAD" --paired --thread-cpu --retry-samples 0 --report-only --samples 51 --filter '^bright z14$|^GeoJSON 10k labels$|^GeoJSON 1024 icons$'
node scripts/bench.ts "base=.:$BASE" "head=.:$HEAD" --paired --thread-cpu --retry-samples 0 --report-only --samples 31 --tiles 64 --pixels
```

The 64-tile comparisons also reported identical pixels for Bright z18 and the repeated GeoJSON line grid. The line grid took 1.0–1.5% longer in three 31-pair runs. Repeating just that grid with `--samples 51 --filter 'GeoJSON lines'` gave +0.6% and −1.4%. This is the least conclusive case for a one-percent performance budget.
