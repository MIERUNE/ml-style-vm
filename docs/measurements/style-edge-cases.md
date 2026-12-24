---
type: Measurement
title: "Style Spec 27.6.0 edge cases"
status: stable
---

# Style Spec 27.6.0 edge cases

Local release builds of the styles benchmark on macOS arm64, Rust 1.100,
compared with 28649f1. The candidate includes the changes to camera angles,
CSS whitespace, label and number formatting, and spatial predicates.
These are compressed benchmark executable sizes. They do not measure
rendering speed or the size of a downstream renderer.

| Target feature | Base bytes | Candidate bytes | Change |
| --- | ---: | ---: | ---: |
| -simd128 | 602529 | 602044 | −485 |
| +simd128 | 596810 | 596553 | −257 |

Run in each checkout with a fresh target directory for each mode.
The Node runner in `scripts/bench.ts` also records both modes.

```sh
for mode in -simd128 +simd128; do
    dir=$(mktemp -d)
    RUSTFLAGS="-C target-feature=$mode" cargo +1.100 build --release --locked \
        --target wasm32-unknown-unknown --target-dir "$dir" --bench styles
    find "$dir" -name 'styles-*.wasm' -exec gzip -n -4 -c {} \; | wc -c
done
```
