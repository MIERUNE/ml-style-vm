---
type: Measurement
title: "Property and special form lookup"
status: stable
---

# Property and special form lookup

Local experiment on 2026-12-19, macOS arm64, Rust 1.100.1, a8d4472.
The isolated property modules include both directions of lookup. The
special form modules only test membership in the 40-element SPECIAL_FORMS
list. They exclude compound operator dispatch and evaluation.

| Set and implementation | Native object bytes | WASM bytes | gzip bytes | Fixture order ns/lookup | Repeated list ns/lookup |
| --- | ---: | ---: | ---: | ---: | ---: |
| Paint, length and match | 9557 | 8134 | 2760 | 5.25 | 2.26 |
| Paint, perfect hash | 3543 | 2992 | 1375 | 4.42 | 3.45 |
| Layout, length and match | 5594 | 4753 | 1987 | 2.27 | 1.91 |
| Layout, perfect hash | 2204 | 1927 | 1065 | 3.83 | 3.74 |
| Special forms, slice contains | 1069 | 826 | 513 | 15.23 | 13.40 |
| Special forms, perfect hash | 1221 | 1049 | 690 | 3.80 | 4.51 |
| Special forms, matches! | 1426 | 1239 | 697 | 1.79 | 1.60 |

These figures measure isolated wrappers. Linked code can share strings
and dispatch logic. Full style compilation was outside this experiment.

## Reproduction

Follow the compiler flags and timing method in [CSS names](css-names.md).
Use the generated names in src/keys.rs in discriminant order. Replace
each from_name return with the corresponding u8 index or 255 on a miss.
Export reverse lookup as a checked index into the same static slice of
names. For special forms return 0 on hits and 255 on misses.

Use the CSS hash and displacement generation with different input bytes.
For properties sample indices 0, n/2, n-2, n-1 using integer division.
For special forms use 0, n/2, n-1, 0. Check each set's name length bounds
before sampling. Use 32 displacement buckets and mask the low hash byte
to 127 for paint and 63 for layout and special forms. Check each candidate
against the complete input string. Compare all hits, every single-byte
replacement with a question mark and all fixture inputs with the baseline.

For fixture order, sort the 1,865 style.json paths under MapLibre Style
Spec test/integration/render/tests at f8fea9fe. Preserve document order
and collect the keys of each layer's paint and layout objects separately,
including repeats. This gives 4,986 paint and 6,956 layout lookups.
For special forms use the first item of each array expression in
tests/expressions.json when it is a string (583 inputs). Repeat each
sequence for approximately one million lookups per pass and take the
median of nine native passes with black-box inputs and results.

## Linked benchmark after adoption

Measured with Rust 1.100.1 on 2026-12-19. The baseline is d057673,
including the CSS color lookup. The revised build combines the generated
Paint and Layout hashes with a matches! expression for special forms.
The linked styles benchmark includes the harness. Its gzip savings are
much smaller than the sum of the isolated wrapper savings.

| Target feature | Baseline bytes | Revised bytes | Saved | Baseline gzip | Revised gzip | Saved gzip |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| -simd128 | 1,724,789 | 1,712,981 | 11,808 | 602,748 | 602,531 | 217 |
| +simd128 | 1,704,329 | 1,692,314 | 12,015 | 596,907 | 596,815 | 92 |

Run the following at both revisions with the wasm32-unknown-unknown
target installed. Use the executable path Cargo reports because it
contains a build-specific hash.

```sh
for mode in -simd128 +simd128; do
    dir=$(mktemp -d)
    RUSTFLAGS="-C target-feature=$mode" cargo +1.100 build --release --locked \
        --bench styles --target wasm32-unknown-unknown --target-dir "$dir" \
        --message-format=json > "$dir/build.json"
    file=$(python3 -c 'import json,sys; print(next(e["executable"] for e in map(json.loads,sys.stdin) if e.get("executable") and e["target"]["name"]=="styles"))' < "$dir/build.json")
    wc -c < "$file"
    gzip -n -4 -c "$file" | wc -c
done
```
