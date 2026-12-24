---
type: Measurement
title: "Optional ICU4X collation"
status: stable
---

# Optional ICU4X collation

Compressed sizes of the release `styles` benchmark for wasm32 on macOS
arm64 with Rust 1.100. These numbers describe this executable only.

| Configuration | gzip bytes |
| --- | ---: |
| f2bb844, default | 602,044 |
| Candidate, default | 602,045 |
| Candidate, intl-collator | 1,049,824 |

Use a fresh target directory in each checkout. Repeat the candidate build
with `--features intl-collator`.

```sh
dir=$(mktemp -d)
RUSTFLAGS="-C target-feature=-simd128" cargo +1.100 build --release --locked \
    --target wasm32-unknown-unknown --target-dir "$dir" --bench styles
find "$dir" -name 'styles-*.wasm' -exec gzip -n -4 -c {} \; | wc -c
```

The expected equalities in `tests/fixed_collator.rs` were checked against
Node 26.13.0 (ICU 78.3). To regenerate the comparison for each input triple,
run the following with Node and compare with
`cargo test --features intl-collator --test fixed_collator`.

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
