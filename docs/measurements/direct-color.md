---
type: Measurement
title: "Scalar color evaluation"
status: stable
---

# Scalar color evaluation

Measured on macOS arm64 with Rust 1.100.1, based on 3ac914f (#64).
The [#64 benchmark](https://github.com/MIERUNE/ml-style-vm/pull/64)
compared the owned result path with b40c420. Native RGB interpolation
went from 56.42 to 72.66 ns on that runner. The table below compares two
ways of obtaining a Color on the same build of the new API.

| Color space | evaluate and copy (ns) | evaluate_color (ns) | Paired change | Faster pairs |
| --- | ---: | ---: | ---: | ---: |
| RGB | 36.23 | 17.44 | −52.1% | 20/20 |
| Lab | 72.61 | 42.26 | −42.0% | 20/20 |
| HCL | 84.43 | 54.15 | −36.0% | 20/20 |
| OKLab | 110.32 | 75.34 | −31.7% | 19/20 |
| OKLCH | 88.78 | 55.56 | −37.4% | 20/20 |

Both loops evaluate a zoom input and consume a Color. The owned loop drops
the Value after copying the color. The direct loop returns it by value.
Each timing covers 128 sweeps of 1,024 positions. The driver warms both
paths, then alternates execution order for 20 pairs. Report the two
medians and the median of the per-pair ratios minus one. This measures
single colors on native hardware. It does not estimate whole-frame speed.

## Reproduction

Run from the repository root. Commit `f195b98` adds the direct color API
and [driver](direct-color.rs) to `3ac914f`. Build that revision in a
temporary directory so an existing example cannot affect the run.

```sh
(
    set -eu
    work=$(mktemp -d)
    git archive f195b98 | tar -xf - -C "$work"
    cd "$work"
    cp docs/measurements/direct-color.rs examples/direct-color.rs
    export CARGO_TARGET_DIR="$work/target"
    cargo run --locked --release --example direct-color
    cargo test --locked --test allocations scalar_color_ramps -- --nocapture
    cargo test --locked --all-features --test color_ramp
)
```

The allocation test uses the counting allocator with the default features.
For both zoom and a numeric MVT attribute, 1,024 direct calls requested
zero allocations. A separate probe using the driver's RGB stops and
`try_evaluate` on 3ac914f made 1,022 allocations totaling 89,936 bytes.
To repeat it, prepare the positions outside the allocator's measured
closure, set the zoom for each position, then black-box and drop the
returned Value. Both endpoints share literals. For known numeric inputs,
`color_ramp().samples()` already avoids these allocations.

## Existing call sites

For a local smoke check, build the unchanged evaluate, feature_ops and
color benches separately at `3ac914f` and `f195b98`. Use release
builds in separate target directories with `ML_STYLE_BENCH_SAMPLE=1`.
Run each executable with `--bench`, alternating checkout order for 12
pairs. Exclude compile timings. The median of the 78 per-case median
changes was −0.15%. The full test suite ran concurrently for part of
this check. This figure cannot establish performance neutrality on CI.
