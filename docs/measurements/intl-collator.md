---
type: Measurement
title: "Built-in and ICU4X collation"
status: stable
---

# Built-in and ICU4X collation

## Built-in canonical decomposition

On 2026-12-25 we compared `125e6b3` with [streaming canonical decomposition](../../src/intl/nfd.rs) on macOS arm64 using Rust 1.100.1, Node 26.13.0 and default features. The baseline's `str::nfd()` iterator linked the compatibility decomposition table into both SIMD Wasm binaries below. Calling `unicode_normalization::char::decompose_canonical` directly retained the canonical table and dropped the compatibility table. Both builds use `unicode-normalization` 0.1.26.

| Wasm executable | Raw bytes before → after | gzip bytes before → after | gzip bytes saved |
| --- | ---: | ---: | ---: |
| `styles` benchmark including harness | 1,760,145 → 1,701,857 | 621,056 → 595,112 | 25,944 |
| [ml2drender at a3915bd](https://github.com/MIERUNE/ml2drender/tree/a3915bd) | 4,997,911 → 4,935,849 | 1,841,622 → 1,813,166 | 28,456 |

The first scalar is returned directly. Up to three remaining scalars and runs of up to eight non-starters fit inline. Longer runs use reusable overflow storage. Only accent-sensitive comparisons need canonical ordering. The other paths discard marks or check for the presence of a ring or diaeresis. The [allocation tests](../../tests/allocations.rs) cover the inline boundaries.

### Comparison time

Times are nanoseconds per call to `Collator::compare` in Wasm. The [example](intl-collator.rs) compares case-insensitively. The [runner](intl-collator.mjs) alternates the two modules over 24 rounds of 10,000 calls, discards five warmups and reports the median of six process medians. The starting module alternates between processes. Percentages are medians of paired changes. These numbers describe individual comparisons. They do not predict a frame time improvement.

| Case | Accents | Before | After | Change |
| --- | --- | ---: | ---: | ---: |
| ASCII control | Ignore | 15.7 | 15.4 | −1.3% |
| Café, precomposed and decomposed | Ignore | 259.1 | 166.5 | −35.8% |
| Café, precomposed and decomposed | Compare | 553.1 | 389.1 | −29.6% |
| German umlaut | Ignore | 591.7 | 393.3 | −33.3% |
| Swedish ring | Compare | 773.9 | 551.7 | −28.7% |
| Japanese place names | Ignore | 464.0 | 342.3 | −26.6% |
| Hangul syllables and Jamo | Compare | 775.2 | 624.4 | −19.4% |
| Reordered combining marks | Compare | 459.4 | 372.6 | −19.1% |

### Reproduction

Run the following from the revision containing this record. The two temporary source trees use the same measurement example. Compression uses `gzip -n -4` throughout.

```sh
set -e
dir=$(mktemp -d)
export RUSTFLAGS="-C target-feature=+simd128"
for rev in 125e6b3 HEAD; do
    mkdir "$dir/$rev"
    git archive "$rev" | tar -x -C "$dir/$rev"
    cp docs/measurements/intl-collator.rs "$dir/$rev/examples/measure_collator.rs"
    (
        cd "$dir/$rev"
        cargo build --locked --release --target wasm32-unknown-unknown \
            --example measure_collator --bench styles
        find target -name 'styles-*.wasm' -exec gzip -n -4 -c {} \; | wc -c
        cp target/wasm32-unknown-unknown/release/examples/measure_collator.wasm "$dir/$rev.wasm"
    )
done
node docs/measurements/intl-collator.mjs "$dir/125e6b3.wasm" "$dir/HEAD.wasm"
cargo test --locked --release --lib intl::nfd -- --include-ignored
```

The exhaustive test compares the ordered and mark-filtered paths with `str::nfd()` for every Unicode scalar and each ordered pair of non-starters between Å and 한. With the pinned dependency this covers 1,112,064 scalars and 1,004,004 pairs.

For the linked sizes, use a disposable checkout of ml2drender at `a3915bd`. Build `ml2drender-wasm` with its `wasm` profile and SIMD flags, passing `--config "patch.crates-io.ml-style-vm.path='$dir/$rev'"` to Cargo for each tree. Compress `target/wasm32-unknown-unknown/wasm/ml2drender_wasm.wasm` with the same settings. The local path override updates the renderer lockfile.

## Optional ICU4X collation

Compressed sizes of the release `styles` benchmark for wasm32 on macOS arm64 with Rust 1.100. These numbers describe this executable only.

| Configuration | gzip bytes |
| --- | ---: |
| f2bb844, default | 602,044 |
| Candidate, default | 602,045 |
| Candidate, intl-collator | 1,049,824 |

Use a fresh target directory in each checkout. Repeat the candidate build with `--features intl-collator`.

```sh
dir=$(mktemp -d)
RUSTFLAGS="-C target-feature=-simd128" cargo +1.100 build --release --locked \
    --target wasm32-unknown-unknown --target-dir "$dir" --bench styles
find "$dir" -name 'styles-*.wasm' -exec gzip -n -4 -c {} \; | wc -c
```

The expected equalities in `tests/fixed_collator.rs` were checked against Node 26.13.0 (ICU 78.3). To regenerate the comparison for each input triple, run the following with Node and compare with `cargo test --features intl-collator --test fixed_collator`.

```js
for (const [tag, a, b] of [
    ['ja-JP','は','ば'], ['ja-JP','は','ハ'], ['tr-TR','I','i'],
    ['tr-TR','I','ı'], ['fr-FR','é','E'], ['fr-CA','I','i']
]) {
    console.log(new Intl.Collator(tag).resolvedOptions().locale,
        ['base','accent','case','variant'].map(sensitivity =>
            new Intl.Collator(tag, {usage:'search', sensitivity}).compare(a, b) === 0));
}
```
