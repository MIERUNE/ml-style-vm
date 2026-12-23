---
type: Measurement
title: Dictionary-coded filter groups across tiles
status: stable
---

# Dictionary-coded filter groups across tiles

The [benchmark](../../benches/columnar.rs) compares three paths in one executable. Each keeps separate FilterGroup instances. The baseline uses the previous matcher, exact grouping preserves scalar values, and predicate grouping also merges values that every use of that property treats identically. It checks ordered results against the baseline for every tile and participating layer before timing.

The input consists of 12 public OpenFreeMap tiles from Tokyo and Berlin at z14 and the Americana and Liberty snapshots in [the style manifest](../../benches/styles.sha256). Display zoom selects layers at z14 or z16. Filters always evaluate at tile zoom 14. These are repeated scans of decoded inputs with both styles compiled ahead of time. The benchmark excludes clipping, rendering, initial planning and first visits.

## Method

Run on macOS arm64 with Rust 1.100.1, Node 26.13 and Wasm SIMD enabled. Each process rotates the order of the three paths over 48 traversals and discards the first 15. The reported total sums the per-source-layer medians divided by 12. A missing source layer contributes no work. The table uses the median of three process totals in µs per tile.

## Results

| Engine | Style | Display zoom | Baseline | Exact grouping | Predicate grouping | Change from baseline |
|---|---|---:|---:|---:|---:|---:|
| Wasm SIMD | Americana | 14 | 181.97 | 128.06 | 128.28 | −29.5% |
| Wasm SIMD | Americana | 16 | 181.78 | 127.99 | 129.03 | −29.0% |
| Wasm SIMD | Liberty | 14 | 77.02 | 60.05 | 59.76 | −22.4% |
| Wasm SIMD | Liberty | 16 | 450.52 | 434.91 | 118.64 | −73.7% |
| Native | Americana | 14 | 192.24 | 99.26 | 95.34 | −50.4% |
| Native | Americana | 16 | 195.91 | 100.86 | 101.07 | −48.4% |
| Native | Liberty | 14 | 59.65 | 47.09 | 47.11 | −21.0% |
| Native | Liberty | 16 | 341.54 | 324.05 | 78.70 | −77.0% |

Most of the Americana improvement comes from grouping by exact input values. Liberty at z16 benefits from combining ranks between comparison boundaries. Its POI scan took 401.11, 403.06 and 87.13 µs respectively on Wasm. For Liberty at z14, POI reads just one property and keeps the previous implementation. Its baseline and predicate times were 36.61 and 36.56 µs on Wasm, 26.15 and 26.25 µs on native.

## Space and correctness

The allocation test for 10,000 nonmatching tagged features requested 27 bytes in three allocations on the final implementation. The prototype requested 20,029 bytes. The final path appends matches immediately without a per-feature ID array. It retains at most 4,096 groups per matcher, up to 8,192 distinct value codes and separate limits on string and output storage. It discards partial output before retrying on a change of dictionary or an unsupported value. Regression tests cover late fallback, numeric boundaries, changes in filter zoom and 1,500 generated styles each evaluated over two dictionaries.

The release SIMD `tiles` benchmark grew from 1,693,268 to 1,738,645 bytes raw and from 610,435 to 622,774 bytes with gzip level 4 relative to `0f1f175`. This is a 12,339-byte compressed increase. The initial four-width prototype measured 623,451 bytes compressed. The two-width implementation retains the fast path for groups of up to four inputs. The benchmark size depends on compiler inlining and the exported entry points. This measurement does not predict the change in a linked renderer.

## Reproduction

Set STYLES to the directory containing the two JSON snapshots and CACHE to the decoded MVT response bodies for planet snapshot `20261220_080001_pt`, with URL separators encoded as `%2F`.

```bash
tiles=("$CACHE"/*20261220_080001_pt%2F14%2F{14549,14550}%2F{6451,6452,6453}.pbf
       "$CACHE"/*20261220_080001_pt%2F14%2F{8802,8803}%2F{5374,5375,5376}.pbf)
test "${#tiles[@]}" -eq 12
inputs=("$STYLES/americana.json" "$STYLES/liberty.json" "${tiles[@]}")
for i in 1 2 3; do
    node benches/columnar.ts "${inputs[@]}"
    cargo bench --locked --bench columnar --features internal-testing -- "${inputs[@]}"
done
cargo test --locked --features internal-testing --test allocations -- --nocapture
cargo test --locked --features internal-testing,archive,internal-verify-vm
```

For the size comparison use the following build on the baseline and on the changed branch. Take the executable path for the tiles target from Cargo's JSON records and compress its bytes with Python `gzip.compress(data, 4)`.

```sh
ML_STYLE_BENCH_SAMPLE=1 RUSTFLAGS='-C target-feature=+simd128' cargo build --release --locked --target wasm32-unknown-unknown --bench tiles --message-format=json
```
